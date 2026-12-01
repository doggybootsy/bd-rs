//! `<script lang="rust">`: runes and props → plain Rust against bd_ui.
//!
//! - `$state(v)` → `State::new(v)`, `$derived(e)` → `Derived::new(move || e)`,
//!   `$derived.by(f)`, `$effect(f)` → `effect_with(f)`.
//! - `let Props { a, b = 1 } = $props();` declares which props exist and
//!   their defaults (the types come from `struct Props`).
//! - Every mention of a state/derived variable `x` becomes `(*x.access())`
//!   and every prop `p` becomes `(*__props.access()).p`, so reads track and
//!   writes (`x += 1`, `x.push(…)`) notify (see `bd_ui::State::access`).

use crate::Error;
use crate::parse::{Src, split_top};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use std::collections::{HashMap, HashSet};
use syn::visit_mut::VisitMut;
use syn::{Expr, Ident, Pat, Stmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Var {
    State,
    Derived,
    Prop,
    /// `x = $bindable(default)`: the parent's state (via `bind:x`) or our own
    Bindable,
    /// `..rest`: undeclared attributes (`bd_ui::props::Rest`)
    Rest,
}

#[derive(Default)]
pub struct Script {
    /// `struct Props { … }` (fields made `pub`)
    pub props: Option<syn::ItemStruct>,
    /// prop name → default expression (`None`: required, unless `Option<_>`)
    pub prop_defaults: Vec<(String, Option<Expr>)>,
    /// items hoisted to module level (`use`, `fn`, types)
    pub items: Vec<syn::Item>,
    /// the instance body (runs once per instance), rewritten
    pub body: Vec<TokenStream>,
    /// names in scope for the markup
    pub vars: HashMap<String, Var>,
    /// plain locals (cloned into each closure the markup creates)
    pub locals: Vec<String>,
    /// `$bindable` props (their field type becomes `Option<State<T>>`)
    pub bindables: Vec<String>,
    /// the `..rest` name, if taken
    pub rest: Option<String>,
    /// for position markers: the file, its label, the parsed text, its offset
    file: String,
    label: String,
    parsed: String,
    base: usize,
}

/// Same-length rune spellings, so byte offsets stay valid for errors.
const RUNES: &[(&str, &str)] = &[
    ("$state.raw(", "_state_raw("),
    ("$derived.by(", "_derived_by("),
    ("$effect.pre(", "_effect_pre("),
    ("$state(", "_state("),
    ("$derived(", "_derived("),
    ("$effect(", "_effect("),
    ("$props(", "_props("),
    ("$bindable(", "_bindable("),
];

pub fn replace_runes(s: &str) -> String {
    let mut out = s.to_string();
    for (from, to) in RUNES {
        out = out.replace(from, to);
    }
    out
}

/// Parse Rust from `src` (with `prefix`/`suffix` wrapped around it), mapping
/// syn's errors back to file positions.
pub fn parse_rs<T: syn::parse::Parse>(file: &str, src: &Src, prefix: &str, suffix: &str) -> Result<T, Error> {
    let code = format!("{prefix}{}{suffix}", replace_runes(&src.code));
    syn::parse_str::<T>(&code).map_err(|e| {
        let lc = e.span().start();
        // offset of (line, column) inside `code`, then minus the prefix
        let mut off = 0usize;
        for (n, line) in code.split_inclusive('\n').enumerate() {
            if n + 1 == lc.line {
                off += line.char_indices().nth(lc.column).map(|(b, _)| b).unwrap_or(line.len());
                break;
            }
            off += line.len();
        }
        let at = src.at + off.saturating_sub(prefix.len()).min(src.code.len());
        Error::at(file, at, e.to_string())
    })
}

pub fn process(file: &str, label: &str, src: Option<&Src>) -> Result<Script, Error> {
    let mut sc = Script { file: file.to_string(), label: label.to_string(), ..Default::default() };
    let Some(src) = src else { return Ok(sc) };
    let mut code = src.code.clone();
    // `let Props { … } = $props();` isn't Rust (defaults): take it out first
    if let Some((start, end, fields)) = find_props_destructure(&code) {
        for (off, f) in fields {
            let f = f.trim();
            if f.is_empty() {
                continue;
            }
            if let Some(r) = f.strip_prefix("..") {
                let r = r.trim();
                if !r.chars().all(|c| c.is_alphanumeric() || c == '_') || r.is_empty() {
                    return Err(Error::at(file, src.at + start + off, "expected `..name`"));
                }
                sc.rest = Some(r.to_string());
                sc.vars.insert(r.to_string(), Var::Rest);
                continue;
            }
            let (name, default) = match f.split_once('=') {
                Some((n, d)) => {
                    let d = d.trim();
                    let d_at = src.at + start + off + f.find('=').unwrap() + 1 + (f[f.find('=').unwrap() + 1..].len() - f[f.find('=').unwrap() + 1..].trim_start().len());
                    if let Some(inner) = d.strip_prefix("$bindable(").and_then(|r| r.strip_suffix(')')) {
                        // the child's own fallback state, created once per instance
                        let name = n.trim().to_string();
                        let mut e = if inner.trim().is_empty() {
                            syn::parse_quote!(::std::default::Default::default())
                        } else {
                            parse_rs::<Expr>(file, &Src { code: inner.to_string(), at: d_at + 10 }, "", "")?
                        };
                        sc.rewriter(&[]).visit_expr_mut(&mut e);
                        let own = format_ident!("__bind_{}", name);
                        sc.body.push(quote!(let #own = ::bd_ui::State::new(#e);));
                        sc.bindables.push(name.clone());
                        sc.prop_defaults.push((name.clone(), None));
                        sc.vars.insert(name, Var::Bindable);
                        continue;
                    }
                    let e = parse_rs::<Expr>(file, &Src { code: d.to_string(), at: d_at }, "", "")?;
                    (n.trim().to_string(), Some(e))
                }
                None => (f.to_string(), None),
            };
            sc.prop_defaults.push((name.clone(), default));
            sc.vars.insert(name, Var::Prop);
        }
        // blank it out, keeping offsets
        let blank: String = code[start..end].chars().map(|c| if c == '\n' { '\n' } else { ' ' }).collect();
        code.replace_range(start..end, &blank);
    }
    sc.parsed = format!("{{{}}}", replace_runes(&code));
    sc.base = src.at;
    let block: syn::Block = parse_rs(file, &Src { code, at: src.at }, "{", "}")?;
    for stmt in block.stmts {
        match stmt {
            Stmt::Item(syn::Item::Struct(mut s)) if s.ident == "Props" => {
                s.vis = syn::parse_quote!(pub);
                for f in s.fields.iter_mut() {
                    f.vis = syn::parse_quote!(pub);
                }
                sc.props = Some(s);
            }
            Stmt::Item(item) => sc.items.push(item),
            Stmt::Local(local) => sc.local(local)?,
            Stmt::Expr(e, semi) => {
                let mut e = e;
                let span = syn::spanned::Spanned::span(&e);
                if let Some(arg) = rune_call(&e, "_effect").or_else(|| rune_call(&e, "_effect_pre")) {
                    let f = sc.rewrite_closure(arg.clone());
                    let f = sc.mark(syn::spanned::Spanned::span(arg), f);
                    let clones = sc.clones();
                    sc.body.push(quote!(::bd_ui::effect_with({ #clones #f });));
                } else {
                    sc.rewriter(&[]).visit_expr_mut(&mut e);
                    let e = sc.mark(span, e);
                    sc.body.push(quote!(#e #semi));
                }
            }
            Stmt::Macro(m) => {
                let mut e = Expr::Macro(syn::ExprMacro { attrs: m.attrs, mac: m.mac });
                sc.rewriter(&[]).visit_expr_mut(&mut e);
                sc.body.push(quote!(#e;));
            }
        }
    }
    if let Some(p) = &sc.props {
        let declared: HashSet<String> = p.fields.iter().filter_map(|f| f.ident.as_ref().map(|i| i.to_string())).collect();
        for (n, _) in &sc.prop_defaults {
            if !declared.contains(n) {
                return Err(Error::at(file, src.at, format!("prop `{n}` is destructured from $props() but not declared in `struct Props`")));
            }
        }
    } else if !sc.prop_defaults.is_empty() {
        return Err(Error::at(file, src.at, "$props() needs a `struct Props { … }`"));
    }
    Ok(sc)
}

/// `f(arg)` where `f` is the (renamed) rune → `arg`.
fn rune_call<'a>(e: &'a Expr, name: &str) -> Option<&'a Expr> {
    if let Expr::Call(c) = e
        && let Expr::Path(p) = &*c.func
        && p.path.is_ident(name)
        && c.args.len() == 1
    {
        return c.args.first();
    }
    None
}

impl Script {
    fn local(&mut self, local: syn::Local) -> Result<(), Error> {
        let (name, ty) = match &local.pat {
            Pat::Ident(p) => (p.ident.clone(), None),
            Pat::Type(t) => match &*t.pat {
                Pat::Ident(p) => (p.ident.clone(), Some((*t.ty).clone())),
                _ => (format_ident!("_"), None),
            },
            _ => (format_ident!("_"), None),
        };
        let init = local.init.as_ref().map(|i| (*i.expr).clone());
        if let Some(init) = &init {
            if let Some(v) = rune_call(init, "_state").or_else(|| rune_call(init, "_state_raw")) {
                let span = syn::spanned::Spanned::span(v);
                let mut v = v.clone();
                self.rewriter(&[]).visit_expr_mut(&mut v);
                let v = self.mark(span, v);
                let t = ty.map(|t| quote!(::<#t>));
                self.body.push(quote!(let #name = ::bd_ui::State #t ::new(#v);));
                self.vars.insert(name.to_string(), Var::State);
                return Ok(());
            }
            if let Some(v) = rune_call(init, "_derived") {
                let span = syn::spanned::Spanned::span(v);
                let mut v = v.clone();
                self.rewriter(&[]).visit_expr_mut(&mut v);
                let v = self.mark(span, v);
                let t = ty.map(|t| quote!(::<#t>));
                let clones = self.clones();
                self.body.push(quote!(let #name = ::bd_ui::Derived #t ::new({ #clones move || #v });));
                self.vars.insert(name.to_string(), Var::Derived);
                return Ok(());
            }
            if let Some(f) = rune_call(init, "_derived_by") {
                let span = syn::spanned::Spanned::span(f);
                let f = self.rewrite_closure(f.clone());
                let f = self.mark(span, f);
                let t = ty.map(|t| quote!(::<#t>));
                let clones = self.clones();
                self.body.push(quote!(let #name = ::bd_ui::Derived #t ::new({ #clones #f });));
                self.vars.insert(name.to_string(), Var::Derived);
                return Ok(());
            }
        }
        // a plain local: rewrite its initializer; closures capture by move
        let mut local = local;
        if let Some(i) = &mut local.init {
            let span = syn::spanned::Spanned::span(&*i.expr);
            let mut e = (*i.expr).clone();
            let is_closure = matches!(e, Expr::Closure(_));
            if let Expr::Closure(c) = &mut e {
                c.capture = Some(Default::default());
            }
            self.rewriter(&[]).visit_expr_mut(&mut e);
            let e = self.mark(span, e);
            // a `move` closure takes clones of the locals, so they stay usable
            *i.expr = if is_closure {
                let clones = self.clones();
                syn::parse_quote!({ #clones #e })
            } else {
                e
            };
        }
        let mut bound = vec![];
        pat_idents(&local.pat, &mut bound);
        for b in bound {
            self.vars.remove(&b);
            self.locals.push(b);
        }
        self.body.push(quote!(#local));
        Ok(())
    }

    /// Wrap `e` in a position marker for `span` (a span in `parsed`).
    fn mark(&self, span: proc_macro2::Span, e: Expr) -> Expr {
        crate::codegen::mark(&self.file, &self.label, self.offset(span), e)
    }

    /// Byte offset in the `.svelte` file of a span in the parsed script.
    pub fn offset(&self, span: proc_macro2::Span) -> usize {
        let lc = span.start();
        let mut off = 0usize;
        for (n, line) in self.parsed.split_inclusive('\n').enumerate() {
            if n + 1 == lc.line {
                off += line.char_indices().nth(lc.column).map(|(b, _)| b).unwrap_or(line.len());
                break;
            }
            off += line.len();
        }
        // minus the `{` the script was wrapped in
        self.base + off.saturating_sub(1)
    }

    /// (line, col) in the `.svelte` file of each `struct Props` field.
    pub fn prop_positions(&self) -> Vec<(String, usize, usize)> {
        let Some(p) = &self.props else { return vec![] };
        p.fields
            .iter()
            .filter_map(|f| {
                let id = f.ident.as_ref()?;
                let e = Error::at(&self.file, self.offset(id.span()), "");
                Some((id.to_string(), e.line, e.col))
            })
            .collect()
    }

    /// The component's props for editors: (name, type, required).
    pub fn prop_list(&self) -> Vec<(String, String, bool)> {
        let Some(p) = &self.props else { return vec![] };
        p.fields
            .iter()
            .filter_map(|f| {
                let name = f.ident.as_ref()?.to_string();
                let ty = &f.ty;
                let ty_s = quote!(#ty).to_string().replace(" < ", "<").replace(" >", ">").replace("< ", "<").replace(" ,", ",").replace(" :: ", "::");
                let defaulted = self.prop_defaults.iter().any(|(n, d)| *n == name && d.is_some()) || self.bindables.contains(&name);
                let optional = ty_s.starts_with("Option<");
                Some((name, ty_s, !defaulted && !optional))
            })
            .collect()
    }

    /// Clones of the plain locals so far, taken before a `move` closure
    /// (state handles are `Copy` and need none).
    fn clones(&self) -> TokenStream {
        let mut names: Vec<&String> = self.locals.iter().filter(|n| n.as_str() != "_").collect();
        names.sort();
        names.dedup();
        let names = names.into_iter().map(|n| format_ident!("{}", n));
        quote!(#(#[allow(clippy::redundant_clone)] let #names = #names.clone();)*)
    }

    /// A closure argument of a rune: rewritten and made `move`.
    fn rewrite_closure(&self, mut f: Expr) -> Expr {
        if let Expr::Closure(c) = &mut f {
            c.capture = Some(Default::default());
        }
        self.rewriter(&[]).visit_expr_mut(&mut f);
        f
    }

    /// The state handle behind a name, for `bind:` (`$state` or `$bindable`).
    pub fn handle(&self, name: &str) -> Option<Expr> {
        let kind = self.vars.get(name)?;
        let id = format_ident!("{}", name);
        match kind {
            Var::State => Some(syn::parse_quote!(#id)),
            Var::Bindable => {
                let own = format_ident!("__bind_{}", name);
                Some(syn::parse_quote!(::bd_ui::props::bound((*__props.access()).#id, #own)))
            }
            _ => None,
        }
    }

    /// A rewriter for code in this component, with `shadow` names (markup
    /// locals) hiding state/props of the same name.
    pub fn rewriter(&self, shadow: &[String]) -> Rewriter<'_> {
        Rewriter { vars: &self.vars, shadow: vec![shadow.iter().cloned().collect()] }
    }
}

/// Names bound by a pattern.
pub fn pat_idents(p: &Pat, out: &mut Vec<String>) {
    match p {
        Pat::Ident(i) => {
            out.push(i.ident.to_string());
            if let Some((_, s)) = &i.subpat {
                pat_idents(s, out);
            }
        }
        Pat::Tuple(t) => t.elems.iter().for_each(|e| pat_idents(e, out)),
        Pat::TupleStruct(t) => t.elems.iter().for_each(|e| pat_idents(e, out)),
        Pat::Struct(s) => s.fields.iter().for_each(|f| pat_idents(&f.pat, out)),
        Pat::Slice(s) => s.elems.iter().for_each(|e| pat_idents(e, out)),
        Pat::Reference(r) => pat_idents(&r.pat, out),
        Pat::Type(t) => pat_idents(&t.pat, out),
        Pat::Or(o) => o.cases.iter().for_each(|c| pat_idents(c, out)),
        Pat::Paren(p) => pat_idents(&p.pat, out),
        _ => {}
    }
}

pub struct Rewriter<'a> {
    vars: &'a HashMap<String, Var>,
    shadow: Vec<HashSet<String>>,
}

impl Rewriter<'_> {
    fn lookup(&self, name: &str) -> Option<Var> {
        if self.shadow.iter().any(|s| s.contains(name)) {
            return None;
        }
        self.vars.get(name).copied()
    }

    fn replacement(&self, ident: &Ident) -> Option<Expr> {
        Some(match self.lookup(&ident.to_string())? {
            Var::State | Var::Derived => syn::parse_quote!((*#ident.access())),
            Var::Prop => syn::parse_quote!((*__props.access()).#ident),
            Var::Bindable => {
                let own = format_ident!("__bind_{}", ident);
                syn::parse_quote!((*::bd_ui::props::bound((*__props.access()).#ident, #own).access()))
            }
            Var::Rest => syn::parse_quote!((*__props.access()).__rest),
        })
    }

    /// `"a {x} {y:?}"` → (`"a {__bd_x} {__bd_y:?}"`, [x, y]) for names that
    /// are state/props here.
    fn capture_names(&self, fmt: &str) -> (String, Vec<String>) {
        let mut out = String::with_capacity(fmt.len());
        let mut names: Vec<String> = vec![];
        let mut rest = fmt;
        while let Some(i) = rest.find('{') {
            out.push_str(&rest[..i]);
            let tail = &rest[i..];
            if let Some(after) = tail.strip_prefix("{{") {
                out.push_str("{{");
                rest = after;
                continue;
            }
            let end = tail.find('}').unwrap_or(tail.len() - 1);
            let inner = &tail[1..end];
            let (name, spec) = match inner.find(':') {
                Some(c) => (&inner[..c], &inner[c..]),
                None => (inner, ""),
            };
            let ident = name.trim();
            let is_name = !ident.is_empty() && ident.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') && ident.chars().all(|c| c.is_alphanumeric() || c == '_');
            if is_name && self.lookup(ident).is_some() {
                out.push_str(&format!("{{__bd_{ident}{spec}}}"));
                if !names.iter().any(|n| n == ident) {
                    names.push(ident.to_string());
                }
            } else {
                out.push_str(&tail[..=end]);
            }
            rest = &tail[end + 1..];
        }
        out.push_str(rest);
        (out, names)
    }

    fn with_shadow(&mut self, names: Vec<String>, f: impl FnOnce(&mut Self)) {
        self.shadow.push(names.into_iter().collect());
        f(self);
        self.shadow.pop();
    }
}

/// The variable at the base of a place (`x`, `x.a.b`, `x[i]`, `(x)`).
fn base_ident(e: &Expr) -> Option<String> {
    match e {
        Expr::Path(p) if p.qself.is_none() => p.path.get_ident().map(|i| i.to_string()),
        Expr::Field(f) => base_ident(&f.base),
        Expr::Index(i) => base_ident(&i.expr),
        Expr::Paren(p) => base_ident(&p.expr),
        _ => None,
    }
}

fn is_compound_assign(op: &syn::BinOp) -> bool {
    use syn::BinOp::*;
    matches!(op, AddAssign(_) | SubAssign(_) | MulAssign(_) | DivAssign(_) | RemAssign(_) | BitXorAssign(_) | BitAndAssign(_) | BitOrAssign(_) | ShlAssign(_) | ShrAssign(_))
}

/// Common macros whose arguments are expressions (`format!`, `vec!`, …).
const EXPR_MACROS: &[&str] = &["format", "vec", "println", "eprintln", "print", "eprint", "write", "writeln", "assert", "assert_eq", "assert_ne", "debug_assert", "panic", "dbg", "matches"];

impl VisitMut for Rewriter<'_> {
    fn visit_expr_mut(&mut self, e: &mut Expr) {
        if let Expr::Path(p) = e
            && p.qself.is_none()
            && let Some(id) = p.path.get_ident()
            && let Some(r) = self.replacement(id)
        {
            *e = r;
            return;
        }
        // Writes to state whose value side also reads state: evaluate the
        // value first, so its read guard is gone before the write borrows
        // (`n = n + 1`, `flag = !flag`, `items.push(items.len())`).
        let write_target = |this: &Self, target: &Expr| base_ident(target).and_then(|i| this.lookup(&i)).is_some_and(|v| matches!(v, Var::State | Var::Bindable));
        match e {
            Expr::Assign(a) if write_target(self, &a.left) => {
                self.visit_expr_mut(&mut a.right);
                self.visit_expr_mut(&mut a.left);
                let (l, r) = (&a.left, &a.right);
                *e = syn::parse_quote!({ let __v = #r; #l = __v; });
                return;
            }
            Expr::Binary(b) if is_compound_assign(&b.op) && write_target(self, &b.left) => {
                self.visit_expr_mut(&mut b.right);
                self.visit_expr_mut(&mut b.left);
                let (l, op, r) = (&b.left, &b.op, &b.right);
                *e = syn::parse_quote!({ let __v = #r; #l #op __v; });
                return;
            }
            Expr::MethodCall(m) if !m.args.is_empty() && write_target(self, &m.receiver) => {
                for a in m.args.iter_mut() {
                    self.visit_expr_mut(a);
                }
                self.visit_expr_mut(&mut m.receiver);
                let names: Vec<Ident> = (0..m.args.len()).map(|i| format_ident!("__a{}", i)).collect();
                let args: Vec<Expr> = m.args.iter().cloned().collect();
                let (recv, method, turbofish) = (&m.receiver, &m.method, &m.turbofish);
                *e = syn::parse_quote!({ #(let #names = #args;)* #recv.#method #turbofish(#(#names),*) });
                return;
            }
            _ => {}
        }
        match e {
            Expr::Closure(c) => {
                let mut names = vec![];
                for i in &c.inputs {
                    pat_idents(i, &mut names);
                }
                self.with_shadow(names, |s| s.visit_expr_mut(&mut c.body));
            }
            Expr::ForLoop(f) => {
                self.visit_expr_mut(&mut f.expr);
                let mut names = vec![];
                pat_idents(&f.pat, &mut names);
                self.with_shadow(names, |s| s.visit_block_mut(&mut f.body));
            }
            Expr::Match(m) => {
                self.visit_expr_mut(&mut m.expr);
                for arm in &mut m.arms {
                    let mut names = vec![];
                    pat_idents(&arm.pat, &mut names);
                    self.with_shadow(names, |s| {
                        if let Some((_, g)) = &mut arm.guard {
                            s.visit_expr_mut(g);
                        }
                        s.visit_expr_mut(&mut arm.body);
                    });
                }
            }
            Expr::If(i) if matches!(&*i.cond, Expr::Let(_)) => {
                let Expr::Let(l) = &mut *i.cond else { unreachable!() };
                self.visit_expr_mut(&mut l.expr);
                let mut names = vec![];
                pat_idents(&l.pat, &mut names);
                self.with_shadow(names, |s| s.visit_block_mut(&mut i.then_branch));
                if let Some((_, el)) = &mut i.else_branch {
                    self.visit_expr_mut(el);
                }
            }
            Expr::Macro(m) => self.visit_macro_mut(&mut m.mac),
            _ => syn::visit_mut::visit_expr_mut(self, e),
        }
    }

    fn visit_block_mut(&mut self, b: &mut syn::Block) {
        self.shadow.push(HashSet::new());
        for stmt in &mut b.stmts {
            match stmt {
                Stmt::Local(l) => {
                    if let Some(i) = &mut l.init {
                        self.visit_expr_mut(&mut i.expr);
                        if let Some((_, d)) = &mut i.diverge {
                            self.visit_expr_mut(d);
                        }
                    }
                    let mut names = vec![];
                    pat_idents(&l.pat, &mut names);
                    self.shadow.last_mut().unwrap().extend(names);
                }
                other => self.visit_stmt_mut(other),
            }
        }
        self.shadow.pop();
    }

    fn visit_macro_mut(&mut self, m: &mut syn::Macro) {
        let name = m.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
        if !EXPR_MACROS.contains(&name.as_str()) {
            return;
        }
        let parser = syn::punctuated::Punctuated::<Expr, syn::Token![,]>::parse_terminated;
        if let Ok(mut args) = syn::parse::Parser::parse2(parser, m.tokens.clone()) {
            for a in args.iter_mut() {
                self.visit_expr_mut(a);
            }
            // implicit captures (`"{count}"`) of state/props → named arguments
            let fmt_at = args.iter().take(2).position(|a| matches!(a, Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(_), .. })));
            if let Some(k) = fmt_at
                && let Some(Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(ls), .. })) = args.iter_mut().nth(k)
            {
                let (fmt, names) = self.capture_names(&ls.value());
                if !names.is_empty() {
                    *ls = syn::LitStr::new(&fmt, ls.span());
                    for n in names {
                        let id = format_ident!("{}", n);
                        let arg = format_ident!("__bd_{}", n);
                        let r = self.replacement(&id).unwrap();
                        args.push(syn::parse_quote!(#arg = #r));
                    }
                }
            }
            m.tokens = quote!(#args);
        }
    }

    fn visit_field_value_mut(&mut self, f: &mut syn::FieldValue) {
        // `Foo { x }` with `x` a state/prop: expand the shorthand
        if f.colon_token.is_none()
            && let syn::Member::Named(id) = &f.member
            && let Some(r) = self.replacement(id)
        {
            f.colon_token = Some(Default::default());
            f.expr = r;
            return;
        }
        syn::visit_mut::visit_field_value_mut(self, f);
    }
}

/// Fields of the destructuring `let Props { … } = $props();` in `code`:
/// (start, end, [(offset, field text)]) with offsets relative to `code`.
#[allow(clippy::type_complexity)]
pub(crate) fn find_props_destructure(code: &str) -> Option<(usize, usize, Vec<(usize, String)>)> {
    let mut search = 0;
    while let Some(rel) = code[search..].find("let") {
        let start = search + rel;
        search = start + 3;
        let after = code[start + 3..].trim_start();
        if !after.starts_with("Props") {
            continue;
        }
        let brace = start + code[start..].find('{')?;
        let close = crate::parse::match_brace(code, brace)?;
        let tail = code[close + 1..].trim_start();
        if !tail.starts_with('=') {
            continue;
        }
        let t2 = tail[1..].trim_start();
        if !t2.starts_with("$props()") {
            continue;
        }
        let semi = close + 1 + code[close + 1..].find(';')?;
        let inner = &code[brace + 1..close];
        let fields = split_top(inner, ',').into_iter().map(|(o, f)| (brace + 1 + o + (f.len() - f.trim_start().len()), f.to_string())).collect();
        return Some((start, semi + 1, fields));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(s: &str) -> Src {
        Src { code: s.into(), at: 0 }
    }

    fn rw(sc: &Script, e: &str) -> String {
        let mut e: Expr = syn::parse_str(e).unwrap();
        sc.rewriter(&[]).visit_expr_mut(&mut e);
        quote!(#e).to_string()
    }

    #[test]
    fn runes_and_props() {
        let s = "struct Props { nodes: Vec<u32>, depth: u32, label: Option<String> }
            let Props { nodes, depth = 0, label } = $props();
            let mut filter = $state(String::new());
            let shown = $derived(nodes.iter().filter(|n| **n > depth).count());
            let select = |id: u32| filter = id.to_string();
            $effect(|| println!(\"{}\", filter));";
        let sc = process(s, "T.svelte", Some(&src(s))).unwrap();
        assert_eq!(sc.vars.get("filter"), Some(&Var::State));
        assert_eq!(sc.vars.get("shown"), Some(&Var::Derived));
        assert_eq!(sc.vars.get("nodes"), Some(&Var::Prop));
        assert_eq!(sc.prop_defaults.iter().map(|(n, d)| (n.as_str(), d.is_some())).collect::<Vec<_>>(), [("nodes", false), ("depth", true), ("label", false)]);
        assert_eq!(sc.locals, ["select"]);
        let body = sc.body.iter().map(|t| t.to_string()).collect::<Vec<_>>().join("\n");
        assert!(body.contains("let filter = :: bd_ui :: State :: new (:: bd_ui :: __at ! (\"T.svelte\" , 3 , 37 , String :: new ()))"), "{body}");
        assert!(body.contains("__at ! (\"T.svelte\" , 4 , 34 , (* __props . access ()) . nodes . iter ()"), "{body}");
        assert!(body.contains("move | id : u32 | { let __v = id . to_string () ; (* filter . access ()) = __v ; }"), "{body}");
        assert!(body.contains("println ! (\"{}\" , (* filter . access ()))"), "{body}");
    }

    #[test]
    fn bindable_rest_and_format_captures() {
        let s = "struct Props { value: String, n: u32 } let Props { value = $bindable(String::from(\"x\")), n, ..rest } = $props(); let mut c = $state(1);";
        let sc = process(s, "T.svelte", Some(&src(s))).unwrap();
        assert_eq!(sc.vars.get("value"), Some(&Var::Bindable));
        assert_eq!(sc.rest.as_deref(), Some("rest"));
        assert_eq!(rw(&sc, "value.push('!')"), "{ let __a0 = '!' ; (* :: bd_ui :: props :: bound ((* __props . access ()) . value , __bind_value) . access ()) . push (__a0) }");
        assert_eq!(rw(&sc, "format!(\"{c} of {n:>3} {{x}} {other}\")"), "format ! (\"{__bd_c} of {__bd_n:>3} {{x}} {other}\" , __bd_c = (* c . access ()) , __bd_n = (* __props . access ()) . n)");
    }

    #[test]
    fn shadowing() {
        let s = "let mut n = $state(0); let mut items = $state(vec![1]);";
        let sc = process(s, "T.svelte", Some(&src(s))).unwrap();
        assert_eq!(rw(&sc, "n += 1"), "{ let __v = 1 ; (* n . access ()) += __v ; }");
        assert_eq!(rw(&sc, "n = n + 1"), "{ let __v = (* n . access ()) + 1 ; (* n . access ()) = __v ; }");
        assert_eq!(rw(&sc, "items.push(items.len())"), "{ let __a0 = (* items . access ()) . len () ; (* items . access ()) . push (__a0) }");
        assert_eq!(rw(&sc, "items.len()"), "(* items . access ()) . len ()");
        assert_eq!(rw(&sc, "|n| n + 1"), "| n | n + 1");
        assert_eq!(rw(&sc, "{ let n = 5; n }"), "{ let n = 5 ; n }");
        assert_eq!(rw(&sc, "match x { Some(n) => n, None => n }"), "match x { Some (n) => n , None => (* n . access ()) }");
        assert_eq!(rw(&sc, "Foo { n }"), "Foo { n : (* n . access ()) }");
        assert_eq!(rw(&sc, "x.n"), "x . n");
    }
}
