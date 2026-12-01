//! Parsed component → Rust module (docs/ui-framework.md §10).
//!
//! - Markup becomes an `El` description built by the component's render
//!   closure; `{#if}`/`{#each}` become `El::block`s that re-run on their own.
//! - Every closure the markup creates (handlers, blocks, snippets) is `move`
//!   and starts by cloning the markup locals and plain script locals it may
//!   use, so it's `'static` (state handles are `Copy`).
//! - Props get a typed builder: required props are tracked in its type, so a
//!   missing one is a compile error at `build()`.

use crate::Error;
use crate::parse::{Attr, AttrValue, Element, File, Node, Part, Src};
use crate::script::{Script, parse_rs, pat_idents};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::visit_mut::VisitMut;
use syn::{Expr, Type};

pub struct Ctx<'a> {
    pub file: &'a str,
    /// the file's path as shown in errors (in `__at!` markers)
    pub label: &'a str,
    pub script: &'a Script,
    /// scope class for scoped `<style>` (on every element of this component)
    pub scope: Option<String>,
}

/// Markup names in scope (each items, `{@const}`, `{#if let}` bindings).
#[derive(Clone, Default)]
struct Scope(Vec<String>);

impl Ctx<'_> {
    /// A markup expression, rewritten, inside a position marker.
    fn expr(&self, src: &Src, scope: &Scope) -> Result<Expr, Error> {
        let e = self.expr_raw(src, scope)?;
        Ok(self.mark(src.at, e))
    }

    /// Rewritten, without a marker (to look at its shape first).
    fn expr_raw(&self, src: &Src, scope: &Scope) -> Result<Expr, Error> {
        let mut e: Expr = parse_rs(self.file, src, "", "")?;
        self.script.rewriter(&scope.0).visit_expr_mut(&mut e);
        Ok(e)
    }

    /// `::bd_ui::__at!("File.svelte", line, col, e)`: `bd build` maps rustc
    /// errors inside it back to this position.
    fn mark(&self, at: usize, e: Expr) -> Expr {
        mark(self.file, self.label, at, e)
    }

    /// Clones taken at the start of a markup closure.
    fn clones(&self, scope: &Scope) -> TokenStream {
        let mut names: Vec<&String> = scope.0.iter().chain(self.script.locals.iter()).collect();
        names.sort();
        names.dedup();
        let names = names.into_iter().filter(|n| n.as_str() != "_").map(|n| format_ident!("{}", n));
        quote!(#(#[allow(clippy::redundant_clone)] let #names = #names.clone();)*)
    }

    /// A closure from markup: made `move`, rewritten, wrapped with clones.
    fn closure(&self, src: &Src, scope: &Scope) -> Result<TokenStream, Error> {
        let mut e = self.expr_raw(src, scope)?;
        let clones = self.clones(scope);
        Ok(match &mut e {
            Expr::Closure(c) => {
                c.capture = Some(Default::default());
                let e = self.mark(src.at, e);
                quote!({ #clones #e })
            }
            _ => {
                let e = self.mark(src.at, e);
                quote!({ #clones let __h = #e; move |__e: &::bd_ui::Event| __h(__e) })
            }
        })
    }

    /// What `bind:x={…}` binds to: a `$state`/`$bindable` name, or any
    /// expression that evaluates to a `State` handle (`session.filter`).
    fn bind_handle(&self, src: &Src, scope: &Scope) -> Result<Expr, Error> {
        let name = src.code.trim();
        if !scope.0.iter().any(|s| s == name)
            && let Some(h) = self.script.handle(name)
        {
            return Ok(h);
        }
        if self.script.vars.contains_key(name) {
            return Err(Error::at(self.file, src.at, format!("bind: needs a `$state`/`$bindable` variable or a `State` handle; `{name}` is neither")));
        }
        let e = self.expr_raw(src, scope)?;
        Ok(self.mark(src.at, e))
    }

    /// The component's root: one element, or a fragment.
    pub fn root(&self, nodes: &[Node]) -> Result<TokenStream, Error> {
        let scope = Scope::default();
        let nodes = significant(nodes);
        if let [n] = nodes.as_slice()
            && let Node::Element(_) = n
        {
            // (undeclared attributes aren't applied anywhere: a component
            // takes them only with `..rest`, and places them with `{...rest}`)
            return self.node(n, &scope);
        }
        let list = self.list(nodes, &scope)?;
        Ok(quote!(::bd_ui::El::fragment(#list)))
    }

    /// `{#snippet name(params)}body{/snippet}` → a `Snippet` value.
    fn snippet(&self, params: &Src, body: &[Node], scope: &Scope) -> Result<TokenStream, Error> {
        let clos: syn::ExprClosure = parse_rs(self.file, params, "|", "| ()").map_err(|mut e| {
            e.message = format!("snippet parameters: {}", e.message);
            e
        })?;
        let inputs: Vec<syn::Pat> = clos.inputs.into_iter().collect();
        let mut inner = scope.clone();
        for i in &inputs {
            pat_idents(i, &mut inner.0);
        }
        let arg = match inputs.as_slice() {
            [] => quote!(_: ()),
            [one] => quote!(#one),
            many => {
                let typed: Option<Vec<(&syn::Pat, &syn::Type)>> = many.iter().map(|p| if let syn::Pat::Type(t) = p { Some((&*t.pat, &*t.ty)) } else { None }).collect();
                match typed {
                    Some(t) => {
                        let (pats, tys): (Vec<_>, Vec<_>) = t.into_iter().unzip();
                        quote!((#(#pats),*): (#(#tys),*))
                    }
                    None => quote!((#(#many),*)),
                }
            }
        };
        let clones = self.clones(scope);
        let frag = self.fragment(body, &inner)?;
        Ok(quote!(::bd_ui::Snippet::new({ #clones move |#arg| #frag })))
    }

    /// `Vec<El>` for a run of sibling nodes (text runs merged, `{@const}`
    /// visible to later siblings).
    fn list(&self, nodes: Vec<&Node>, scope: &Scope) -> Result<TokenStream, Error> {
        let mut scope = scope.clone();
        let mut stmts = vec![];
        // snippets are visible to all their siblings (declared first)
        let snippet_names: Vec<String> = nodes.iter().filter_map(|n| if let Node::Snippet { name, .. } = n { Some(name.clone()) } else { None }).collect();
        for n in &nodes {
            if let Node::Snippet { name, params, body } = n {
                // a snippet may render its siblings, but not itself
                let mut sc = scope.clone();
                sc.0.extend(snippet_names.iter().filter(|s| *s != name).cloned());
                let v = self.snippet(params, body, &sc)?;
                let id = format_ident!("{}", name);
                stmts.push(quote!(let #id = #v;));
            }
        }
        scope.0.extend(snippet_names);
        let nodes: Vec<&Node> = nodes.into_iter().filter(|n| !matches!(n, Node::Snippet { .. })).collect();
        let mut i = 0;
        while i < nodes.len() {
            // a run of text and `{expr}`
            let mut fmt = String::new();
            let mut args = vec![];
            let start = i;
            while i < nodes.len() && matches!(nodes[i], Node::Text(_) | Node::Expr(_)) {
                match nodes[i] {
                    Node::Text(t) => fmt.push_str(&escape_fmt(t)),
                    Node::Expr(e) => {
                        fmt.push_str("{}");
                        args.push(self.expr(e, &scope)?);
                    }
                    _ => unreachable!(),
                }
                i += 1;
            }
            if i > start {
                let fmt = collapse_ws(&fmt, start == 0, i == nodes.len());
                if !fmt.is_empty() {
                    let t = if args.is_empty() { quote!(#fmt) } else { quote!(::std::format!(#fmt, #(#args),*)) };
                    stmts.push(quote!(__c.push(::bd_ui::El::text(#t));));
                }
                continue;
            }
            match nodes[i] {
                Node::Const(src) => {
                    let local: syn::Local = match parse_rs::<syn::Stmt>(self.file, src, "let ", ";")? {
                        syn::Stmt::Local(l) => l,
                        _ => return Err(Error::at(self.file, src.at, "expected `{@const name = value}`")),
                    };
                    let mut local = local;
                    if let Some(init) = &mut local.init {
                        self.script.rewriter(&scope.0).visit_expr_mut(&mut init.expr);
                    }
                    let mut names = vec![];
                    pat_idents(&local.pat, &mut names);
                    scope.0.extend(names);
                    stmts.push(quote!(#local));
                }
                n => {
                    let el = self.node(n, &scope)?;
                    stmts.push(quote!(__c.push(#el);));
                }
            }
            i += 1;
        }
        Ok(quote!({
            #[allow(unused_mut)]
            let mut __c: ::std::vec::Vec<::bd_ui::El> = ::std::vec::Vec::new();
            #(#stmts)*
            __c
        }))
    }

    fn node(&self, n: &Node, scope: &Scope) -> Result<TokenStream, Error> {
        match n {
            Node::Element(e) if e.name.starts_with(|c: char| c.is_ascii_uppercase()) => self.component(e, scope),
            Node::Element(e) => self.element(e, scope),
            Node::Text(_) | Node::Expr(_) | Node::Const(_) | Node::Snippet { .. } => {
                let list = self.list(vec![n], scope)?;
                Ok(quote!(::bd_ui::El::fragment(#list)))
            }
            Node::Key { expr, body } => {
                let clones = self.clones(scope);
                let k = self.expr(expr, scope)?;
                let list = self.list(significant(body), scope)?;
                Ok(quote!(::bd_ui::El::block({ #clones move || ::bd_ui::El::fragment(#list).key(::bd_ui::props::key_of(&(#k))) })))
            }
            Node::Await { future, pending, then, catch } => {
                let fut = self.expr(future, scope)?;
                let clones = self.clones(scope);
                let pending = if significant(pending).is_empty() {
                    quote!(::std::option::Option::None)
                } else {
                    let f = self.fragment(pending, scope)?;
                    quote!(::std::option::Option::Some(::bd_ui::Snippet::new({ #clones move |_: ()| #f })))
                };
                let branch = |b: &Option<(Src, Vec<Node>)>| -> Result<(TokenStream, TokenStream), Error> {
                    Ok(match b {
                        Some((pat, body)) => {
                            let pat: syn::Pat = if pat.code.trim().is_empty() {
                                syn::parse_quote!(_)
                            } else {
                                syn::parse::Parser::parse_str(syn::Pat::parse_single, &pat.code).map_err(|e| Error::at(self.file, pat.at, e.to_string()))?
                            };
                            let mut inner = scope.clone();
                            pat_idents(&pat, &mut inner.0);
                            (quote!(#pat), self.fragment(body, &inner)?)
                        }
                        None => (quote!(_), quote!(::bd_ui::El::fragment(::std::vec::Vec::new()))),
                    })
                };
                let then_tokens = match catch {
                    None => {
                        let (p, b) = branch(then)?;
                        quote!(::std::option::Option::Some(::bd_ui::Snippet::new({ #clones move |#p| #b })))
                    }
                    Some(_) => {
                        let (p, b) = branch(then)?;
                        let (ep, eb) = branch(catch)?;
                        quote!(::std::option::Option::Some(::bd_ui::Snippet::new({ #clones move |__r| match __r {
                            ::std::result::Result::Ok(#p) => #b,
                            ::std::result::Result::Err(#ep) => #eb,
                        } })))
                    }
                };
                Ok(quote!(::bd_ui::El::component::<::bd_ui::Await<_>>(::bd_ui::AwaitProps {
                    future: ::bd_ui::FutureOnce::new(#fut),
                    pending: #pending,
                    then: #then_tokens,
                })))
            }
            Node::Render(src) => {
                let call: syn::ExprCall = parse_rs(self.file, src, "", "")?;
                let mut func = (*call.func).clone();
                self.script.rewriter(&scope.0).visit_expr_mut(&mut func);
                let mut args: Vec<Expr> = call.args.into_iter().collect();
                for a in &mut args {
                    self.script.rewriter(&scope.0).visit_expr_mut(a);
                }
                Ok(match args.len() {
                    0 => quote!((#func).render()),
                    1 => {
                        let a = &args[0];
                        quote!((#func).render_with(::std::clone::Clone::clone(&(#a))))
                    }
                    _ => quote!((#func).render_with((#(::std::clone::Clone::clone(&(#args))),*))),
                })
            }
            Node::If { branches, otherwise } => {
                let clones = self.clones(scope);
                let mut out = TokenStream::new();
                for (k, (cond, body)) in branches.iter().enumerate() {
                    let kw = if k == 0 { quote!(if) } else { quote!(else if) };
                    let c = cond.code.trim_start();
                    if let Some(rest) = c.strip_prefix("let ").or_else(|| c.strip_prefix("let\t")).or_else(|| c.strip_prefix("let\n")) {
                        let (pat_s, expr_s) = split_let(rest).ok_or_else(|| Error::at(self.file, cond.at, "expected `{#if let PATTERN = value}`"))?;
                        let lead = cond.code.len() - c.len() + 4;
                        let pat: syn::Pat = syn::parse::Parser::parse_str(syn::Pat::parse_multi_with_leading_vert, pat_s).map_err(|e| Error::at(self.file, cond.at + lead, e.to_string()))?;
                        let ex = self.expr(&Src { code: expr_s.into(), at: cond.at + lead + pat_s.len() + 1 }, scope)?;
                        let mut inner = scope.clone();
                        let mut bound = vec![];
                        pat_idents(&pat, &mut bound);
                        inner.0.extend(bound.iter().cloned());
                        let body = self.fragment(body, &inner)?;
                        // matched by reference, then owned (like `{#each}` items), so
                        // a name means the same value everywhere inside
                        let owned = bound.iter().filter(|n| n.as_str() != "_").map(|n| format_ident!("{}", n));
                        out.extend(quote!(#kw let #pat = &(#ex) {
                            #(#[allow(clippy::clone_on_copy)] let #owned = #owned.clone();)*
                            #body
                        }));
                    } else {
                        let ex = self.expr(cond, scope)?;
                        let body = self.fragment(body, scope)?;
                        out.extend(quote!(#kw #ex { #body }));
                    }
                }
                let other = match otherwise {
                    Some(b) => self.fragment(b, scope)?,
                    None => quote!(::bd_ui::El::fragment(::std::vec::Vec::new())),
                };
                Ok(quote!(::bd_ui::El::block({ #clones move || { #out else { #other } } })))
            }
            Node::Each { iter, pattern, index, key, body, otherwise } => {
                let clones = self.clones(scope);
                let it = self.expr_raw(iter, scope)?;
                let by_value = matches!(it, Expr::Range(_) | Expr::MethodCall(_) | Expr::Call(_) | Expr::Macro(_) | Expr::Array(_));
                let it = self.mark(iter.at, it);
                let source = if by_value { quote!(::std::iter::IntoIterator::into_iter(#it)) } else { quote!(::std::iter::IntoIterator::into_iter(&(#it))) };
                let pat: syn::Pat = syn::parse::Parser::parse_str(syn::Pat::parse_multi_with_leading_vert, &pattern.code).map_err(|e| Error::at(self.file, pattern.at, e.to_string()))?;
                let mut inner = scope.clone();
                pat_idents(&pat, &mut inner.0);
                let idx = match index {
                    Some(i) => {
                        inner.0.push(i.clone());
                        format_ident!("{}", i)
                    }
                    None => format_ident!("_"),
                };
                let row = self.fragment_or_single(body, &inner)?;
                let row = match key {
                    Some(k) => {
                        let k = self.expr(k, &inner)?;
                        quote!(#row.key(#k))
                    }
                    None => row,
                };
                let other = match otherwise {
                    Some(b) => self.fragment(b, scope)?,
                    None => quote!(::bd_ui::El::fragment(::std::vec::Vec::new())),
                };
                Ok(quote!(::bd_ui::El::block({ #clones move || {
                    let __rows: ::std::vec::Vec<::bd_ui::El> = #source
                        .enumerate()
                        .map(|(#idx, __item)| {
                            #[allow(clippy::clone_on_copy)]
                            let #pat = __item.clone();
                            #row
                        })
                        .collect();
                    if __rows.is_empty() { #other } else { ::bd_ui::El::fragment(__rows) }
                } })))
            }
        }
    }

    fn fragment(&self, nodes: &[Node], scope: &Scope) -> Result<TokenStream, Error> {
        let list = self.list(significant(nodes), scope)?;
        Ok(quote!(::bd_ui::El::fragment(#list)))
    }

    /// One element/component as is (so a key lands on it), else a fragment.
    fn fragment_or_single(&self, nodes: &[Node], scope: &Scope) -> Result<TokenStream, Error> {
        let sig = significant(nodes);
        if let [n] = sig.as_slice()
            && matches!(n, Node::Element(_))
        {
            return self.node(n, scope);
        }
        self.fragment(nodes, scope)
    }

    /// An attribute's value as a `String` expression.
    fn string_value(&self, v: &AttrValue, scope: &Scope) -> Result<TokenStream, Error> {
        Ok(match v {
            AttrValue::None => quote!(""),
            AttrValue::Static(s) => quote!(#s),
            AttrValue::Expr(e) => {
                let e = self.expr(e, scope)?;
                quote!(::std::format!("{}", #e))
            }
            AttrValue::Interp(parts) => {
                let mut fmt = String::new();
                let mut args = vec![];
                for p in parts {
                    match p {
                        Part::Str(s) => fmt.push_str(&escape_fmt(s)),
                        Part::Expr(e) => {
                            fmt.push_str("{}");
                            args.push(self.expr(e, scope)?);
                        }
                    }
                }
                quote!(::std::format!(#fmt, #(#args),*))
            }
        })
    }

    fn element(&self, e: &Element, scope: &Scope) -> Result<TokenStream, Error> {
        let src_attr = |name: &str| e.attrs.iter().find(|a| a.name == "src").map(|a| self.string_value(&a.value, scope)).transpose().map(|v| v.ok_or_else(|| Error::at(self.file, e.at, format!("<{name}> needs a `src`"))));
        let mut out = match e.name.as_str() {
            "div" => quote!(::bd_ui::tags::div()),
            "text" => quote!(::bd_ui::El::new(::bd_ui::ElementKind::Text)),
            "input" => quote!(::bd_ui::tags::input()),
            "svg" => {
                let s = src_attr("svg")??;
                quote!(::bd_ui::tags::svg(#s))
            }
            "img" => {
                let s = src_attr("img")??;
                quote!(::bd_ui::tags::image(#s))
            }
            other => {
                return Err(Error::at(self.file, e.at, format!("unknown element <{other}>: elements are div, text, input, img, svg; components start with a capital letter")));
            }
        };
        if let Some(s) = &self.scope {
            out.extend(quote!(.class(#s)));
        }
        for a in &e.attrs {
            out.extend(self.element_attr(e, a, scope)?);
        }
        let kids = significant(&e.children);
        if !kids.is_empty() {
            let list = self.list(kids, scope)?;
            out.extend(quote!(.children(#list)));
        }
        Ok(out)
    }

    fn element_attr(&self, e: &Element, a: &Attr, scope: &Scope) -> Result<TokenStream, Error> {
        let n = a.name.as_str();
        if n == "..." {
            let AttrValue::Expr(src) = &a.value else { unreachable!() };
            let r = self.expr(src, scope)?;
            return Ok(quote!(.spread(&(#r))));
        }
        if n == "src" && matches!(e.name.as_str(), "svg" | "img") {
            return Ok(TokenStream::new());
        }
        if let Some(ev) = n.strip_prefix("on") {
            let kind = match ev {
                "click" => quote!(Click),
                "mousedown" => quote!(MouseDown),
                "mouseup" => quote!(MouseUp),
                "mousemove" => quote!(MouseMove),
                "mouseenter" => quote!(MouseEnter),
                "mouseleave" => quote!(MouseLeave),
                "keydown" => quote!(KeyDown),
                "keyup" => quote!(KeyUp),
                "focus" => quote!(Focus),
                "blur" => quote!(Blur),
                "wheel" => quote!(Wheel),
                "input" => quote!(Input),
                "change" => quote!(Change),
                _ => return Err(Error::at(self.file, a.at, format!("unknown event `{n}`"))),
            };
            let AttrValue::Expr(src) = &a.value else { return Err(Error::at(self.file, a.at, format!("`{n}` needs a handler: {n}={{|e| …}}"))) };
            let h = self.closure(src, scope)?;
            return Ok(quote!(.on(::bd_ui::EventKind::#kind, #h)));
        }
        if let Some(what) = n.strip_prefix("bind:") {
            let AttrValue::Expr(src) = &a.value else { return Err(Error::at(self.file, a.at, "bind: needs a state variable: bind:value={name}")) };
            let id = self.bind_handle(src, scope)?;
            return match what {
                "value" => Ok(quote!(.bind_value(#id))),
                "this" => Ok(quote!(.bind_this(#id))),
                _ => Err(Error::at(self.file, a.at, format!("unknown binding `bind:{what}`"))),
            };
        }
        if let Some(cls) = n.strip_prefix("class:") {
            let cond = match &a.value {
                AttrValue::Expr(src) => {
                    let c = self.expr(src, scope)?;
                    quote!(#c)
                }
                AttrValue::None => {
                    let c = self.expr(&Src { code: cls.into(), at: a.at + 6 }, scope)?;
                    quote!(#c)
                }
                _ => return Err(Error::at(self.file, a.at, "class:name needs a condition: class:name={cond}")),
            };
            return Ok(quote!(.class_if(#cls, #cond)));
        }
        if let Some(prop) = n.strip_prefix("style:") {
            let v = self.string_value(&a.value, scope)?;
            return Ok(quote!(.style(::std::format!("{}: {}", #prop, #v))));
        }
        let v = self.string_value(&a.value, scope)?;
        Ok(match n {
            "class" => quote!(.class(#v)),
            "id" => quote!(.id(#v)),
            "style" => quote!(.style(#v)),
            _ => quote!(.attr(#n, #v)),
        })
    }

    fn component(&self, e: &Element, scope: &Scope) -> Result<TokenStream, Error> {
        let path: syn::Path = syn::parse_str(&e.name).map_err(|x| Error::at(self.file, e.at, x.to_string()))?;
        let mut calls = TokenStream::new();
        for a in &e.attrs {
            let n = a.name.as_str();
            if n == "..." {
                let AttrValue::Expr(src) = &a.value else { unreachable!() };
                let r = self.expr(src, scope)?;
                calls.extend(quote!(.spread((#r).clone())));
                continue;
            }
            if let Some(what) = n.strip_prefix("bind:") {
                let AttrValue::Expr(src) = &a.value else { return Err(Error::at(self.file, a.at, "bind: needs a state variable: bind:value={name}")) };
                let h = self.bind_handle(src, scope)?;
                let setter = format_ident!("{}", what);
                calls.extend(quote!(.#setter(#h)));
                continue;
            }
            if let Some(cls) = n.strip_prefix("class:") {
                let cond = match &a.value {
                    AttrValue::Expr(src) => self.expr(src, scope)?,
                    AttrValue::None => self.expr(&Src { code: cls.into(), at: a.at + 6 }, scope)?,
                    _ => return Err(Error::at(self.file, a.at, "class:name needs a condition: class:name={cond}")),
                };
                calls.extend(quote!(.class_if(#cls, #cond)));
                continue;
            }
            if let Some(prop) = n.strip_prefix("style:") {
                let v = self.string_value(&a.value, scope)?;
                calls.extend(quote!(.style(::std::format!("{}: {}", #prop, #v))));
                continue;
            }
            if n.contains(':') {
                return Err(Error::at(self.file, a.at, format!("`{n}` isn't supported on components")));
            }
            if n.contains('-') {
                // `aria-label`, `data-x`: not a Rust name, always an attribute
                let v = self.string_value(&a.value, scope)?;
                calls.extend(quote!(.attr(#n, #v)));
                continue;
            }
            if matches!(n, "class" | "style" | "id") {
                let v = self.string_value(&a.value, scope)?;
                let setter = rust_ident(n);
                calls.extend(quote!(.#setter(#v)));
                continue;
            }
            let setter = rust_ident(n);
            let v = match &a.value {
                AttrValue::None => quote!(true),
                AttrValue::Static(s) => quote!(#s),
                AttrValue::Interp(_) => self.string_value(&a.value, scope)?,
                AttrValue::Expr(src) => {
                    let ex = self.expr_raw(src, scope)?;
                    match ex {
                        Expr::Closure(_) => {
                            let c = self.closure(src, scope)?;
                            quote!(::bd_ui::Callback::new(#c))
                        }
                        Expr::Lit(_) => quote!(#ex),
                        Expr::Unary(ref u) if matches!(&*u.expr, Expr::Lit(_)) => quote!(#ex),
                        _ => {
                            let ex = self.mark(src.at, ex);
                            quote!((#ex).clone())
                        }
                    }
                }
            };
            calls.extend(quote!(.#setter(#v)));
        }
        // `{#snippet x()}` directly inside a component's tags is its prop `x`
        for k in &e.children {
            if let Node::Snippet { name, params, body } = k {
                let v = self.snippet(params, body, scope)?;
                let setter = format_ident!("{}", name);
                calls.extend(quote!(.#setter(#v)));
            }
        }
        let kids: Vec<&Node> = significant(&e.children).into_iter().filter(|n| !matches!(n, Node::Snippet { .. })).collect();
        if !kids.is_empty() {
            let clones = self.clones(scope);
            let list = self.list(kids, scope)?;
            calls.extend(quote!(.children(::bd_ui::Snippet::new({ #clones move |_: ()| ::bd_ui::El::fragment(#list) }))));
        }
        let built: Expr = syn::parse_quote!(::bd_ui::El::component::<#path>(#path::props() #calls .build()));
        let built = mark_tag(self.file, self.label, e.at, built);
        Ok(quote!(#built))
    }
}

/// Drop whitespace-only text (indentation between tags).
fn significant(nodes: &[Node]) -> Vec<&Node> {
    nodes.iter().filter(|n| !matches!(n, Node::Text(t) if t.trim().is_empty())).collect()
}

fn escape_fmt(s: &str) -> String {
    s.replace('{', "{{").replace('}', "}}")
}

/// HTML-like whitespace: runs collapse to one space; trimmed at the edges of
/// an element's content.
fn collapse_ws(s: &str, first: bool, last: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut ws = false;
    for c in s.chars() {
        if c.is_whitespace() {
            ws = true;
        } else {
            if ws && (!out.is_empty() || !first) {
                out.push(' ');
            }
            ws = false;
            out.push(c);
        }
    }
    if ws && !last && !out.is_empty() {
        out.push(' ');
    }
    out
}

/// `PATTERN = expr` → (pattern, expr) at the first top-level `=` that isn't
/// part of `==`, `=>`, `<=`, `>=`, `!=`.
pub(crate) fn split_let(s: &str) -> Option<(&str, &str)> {
    let b = s.as_bytes();
    let mut d = 0;
    for i in 0..b.len() {
        match b[i] {
            b'(' | b'[' | b'{' => d += 1,
            b')' | b']' | b'}' => d -= 1,
            b'=' if d == 0 => {
                let prev = if i > 0 { b[i - 1] } else { b' ' };
                let next = b.get(i + 1).copied().unwrap_or(b' ');
                if !matches!(prev, b'=' | b'<' | b'>' | b'!') && !matches!(next, b'=' | b'>') {
                    return Some((s[..i].trim(), s[i + 1..].trim()));
                }
            }
            _ => {}
        }
    }
    None
}

// ------------------------------------------------------------------ component

pub struct Component<'a> {
    pub name: &'a str,
    /// the file as shown in errors
    pub label: &'a str,
    pub path: &'a str,
    pub css: Option<String>,
}

/// The module for one component.
pub fn component(file_text: &str, f: &File, sc: &Script, c: &Component<'_>, scope_class: Option<String>) -> Result<TokenStream, Error> {
    let name = format_ident!("{}", c.name);
    let c_label = c.label;
    let module_items: Vec<syn::Item> = match &f.module {
        Some(m) => parse_rs::<syn::File>(file_text, m, "", "")?.items,
        None => vec![],
    };
    let hoisted = &sc.items;
    let ctx = Ctx { file: file_text, label: c.label, script: sc, scope: scope_class };
    let root = ctx.root(&f.nodes)?;
    let body = &sc.body;

    // props
    let mut props = sc.props.clone().unwrap_or_else(|| syn::parse_quote!(pub struct Props {}));
    let has_derive = props.attrs.iter().any(|a| a.path().is_ident("derive"));
    if !has_derive {
        props.attrs.push(syn::parse_quote!(#[derive(Clone, PartialEq)]));
    }
    // `$bindable` props hold the parent's state handle, if it bound one
    let mut bindable_inner: Vec<(String, Type)> = vec![];
    if let syn::Fields::Named(named) = &mut props.fields {
        for f in named.named.iter_mut() {
            let n = f.ident.as_ref().map(|i| i.to_string()).unwrap_or_default();
            if sc.bindables.contains(&n) {
                let t = f.ty.clone();
                bindable_inner.push((n, t.clone()));
                f.ty = syn::parse_quote!(::std::option::Option<::bd_ui::State<#t>>);
            }
        }
    }
    let fields: Vec<(syn::Ident, Type)> = props.fields.iter().filter_map(|f| Some((f.ident.clone()?, f.ty.clone()))).collect();
    // undeclared attributes (`..rest`, or applied to the root element)
    if let syn::Fields::Named(named) = &mut props.fields {
        named.named.push(syn::parse_quote!(pub __rest: ::bd_ui::props::Rest));
    }
    let default_of = |n: &syn::Ident| sc.prop_defaults.iter().find(|(p, _)| n == p).and_then(|(_, d)| d.clone());
    let required: Vec<usize> = fields.iter().enumerate().filter(|(_, (n, t))| default_of(n).is_none() && option_inner(t).is_none()).map(|(i, _)| i).collect();
    let gens: Vec<syn::Ident> = (0..required.len()).map(|i| format_ident!("R{}", i)).collect();
    // one "missing" marker type per required prop, named after it, so the
    // error for a missing prop says which: `PropsBuilder<name_is_missing>`
    let missing_ty: Vec<syn::Ident> = required.iter().map(|&i| format_ident!("{}_is_missing", fields[i].0)).collect();
    let missing = missing_ty.iter().map(|m| quote!(#m));
    let all_set = required.iter().map(|_| quote!(::bd_ui::props::Set));
    let store: Vec<syn::Ident> = fields.iter().map(|(n, _)| format_ident!("__{}", n)).collect();
    let store_ty = fields.iter().map(|(_, t)| t);
    let builder_gen = if gens.is_empty() { quote!() } else { quote!(<#(#gens),*>) };
    let phantom = if gens.is_empty() { quote!(()) } else { quote!((#(#gens,)*)) };

    // `bd-svelte: file:line:col` doc lines: editors follow go-to-definition from
    // generated code back to the `.svelte` (the component, each prop's field)
    let positions = sc.prop_positions();
    let field_doc = |n: &syn::Ident| {
        let (l, c) = positions.iter().find(|(p, _, _)| n == p).map(|(_, l, c)| (*l, *c)).unwrap_or((1, 1));
        let d = format!(" bd-svelte: {}:{l}:{c}", c_label);
        quote!(#[doc = #d])
    };
    let mut setters = TokenStream::new();
    for (fi, (fname, fty)) in fields.iter().enumerate() {
        // argument type: callbacks and snippets take the concrete type (so a
        // closure's parameter types are inferred); others any `IntoProp`
        let inner = option_inner(fty);
        let concrete = |t: &Type| last_ident(t).is_some_and(|i| i == "Callback" || i == "Snippet");
        let bindable = bindable_inner.iter().find(|(n, _)| fname == n).map(|(_, t)| t);
        let (arg_ty, conv) = match inner {
            _ if bindable.is_some() => {
                let t = bindable.unwrap();
                (quote!(::bd_ui::State<#t>), quote!(::std::option::Option::Some(v)))
            }
            Some(t) if concrete(t) => (quote!(#t), quote!(::std::option::Option::Some(v))),
            _ if concrete(fty) => (quote!(#fty), quote!(v)),
            _ => (quote!(impl ::bd_ui::IntoProp<#fty>), quote!(::bd_ui::IntoProp::into_prop(v))),
        };
        let s = &store[fi];
        let doc = field_doc(fname);
        if let Some(ri) = required.iter().position(|&r| r == fi) {
            // only on a builder where this one is Missing; returns it Set
            let impl_gens: Vec<&syn::Ident> = gens.iter().enumerate().filter(|(g, _)| *g != ri).map(|(_, g)| g).collect();
            let mt = &missing_ty[ri];
            let from: Vec<TokenStream> = gens.iter().enumerate().map(|(g, id)| if g == ri { quote!(#mt) } else { quote!(#id) }).collect();
            let to: Vec<TokenStream> = gens.iter().enumerate().map(|(g, id)| if g == ri { quote!(::bd_ui::props::Set) } else { quote!(#id) }).collect();
            let moves = store.iter().enumerate().map(|(k, st)| if k == fi { quote!(#st: ::std::option::Option::Some(#conv)) } else { quote!(#st: self.#st) });
            setters.extend(quote! {
                impl<#(#impl_gens),*> PropsBuilder<#(#from),*> {
                    #doc
                    pub fn #fname(self, v: #arg_ty) -> PropsBuilder<#(#to),*> {
                        PropsBuilder { #(#moves,)* __rest: self.__rest, _m: ::std::marker::PhantomData }
                    }
                }
            });
        } else {
            setters.extend(quote! {
                impl #builder_gen PropsBuilder #builder_gen {
                    #doc
                    pub fn #fname(mut self, v: #arg_ty) -> Self {
                        self.#s = ::std::option::Option::Some(#conv);
                        self
                    }
                }
            });
        }
    }
    let build_fields = fields.iter().enumerate().map(|(fi, (fname, _))| {
        let s = &store[fi];
        if required.contains(&fi) {
            quote!(#fname: self.#s.unwrap())
        } else if let Some(d) = default_of(fname) {
            quote!(#fname: self.#s.unwrap_or_else(|| #d))
        } else {
            quote!(#fname: self.#s.unwrap_or(::std::option::Option::None))
        }
    });
    // DOM events on the component that aren't declared props go to its rest
    const EVENTS: &[(&str, &str)] = &[
        ("onclick", "Click"), ("onmousedown", "MouseDown"), ("onmouseup", "MouseUp"), ("onmousemove", "MouseMove"), ("onmouseenter", "MouseEnter"), ("onmouseleave", "MouseLeave"), ("onkeydown", "KeyDown"), ("onkeyup", "KeyUp"),
        ("onfocus", "Focus"), ("onblur", "Blur"), ("onwheel", "Wheel"), ("oninput", "Input"), ("onchange", "Change"),
    ];
    let declared: Vec<String> = fields.iter().map(|(n, _)| n.to_string()).collect();
    let event_setters = EVENTS.iter().filter(|(n, _)| !declared.iter().any(|d| d == n)).map(|(n, k)| {
        let n = format_ident!("{}", n);
        let k = format_ident!("{}", k);
        quote! {
            pub fn #n(mut self, v: ::bd_ui::Callback<::bd_ui::Event>) -> Self {
                self.__rest.on(::bd_ui::EventKind::#k, v);
                self
            }
        }
    });
    // common HTML attributes that aren't declared props go to its rest too
    const ATTRS: &[&str] = &["placeholder", "title", "tabindex", "disabled", "role", "name", "type", "href", "alt", "autofocus", "readonly", "hidden", "value", "checked", "label"];
    let attr_setters = ATTRS.iter().filter(|n| !declared.iter().any(|d| d == *n)).map(|n| {
        let id = rust_ident(n);
        quote! {
            pub fn #id(mut self, v: impl ::std::fmt::Display) -> Self {
                self.__rest.attr(#n, v.to_string());
                self
            }
        }
    });
    // undeclared attributes only for a component that takes them (`..rest`),
    // like Svelte: anything else on its tag is an error
    let rest_setters = if sc.rest.is_some() {
        quote! {
        /// Attributes that aren't declared props (see `bd_ui::props::Rest`).
        impl #builder_gen PropsBuilder #builder_gen {
            pub fn class(mut self, v: impl ::std::convert::Into<::std::string::String>) -> Self {
                self.__rest.class(v);
                self
            }
            pub fn class_if(mut self, c: &str, cond: bool) -> Self {
                if cond {
                    self.__rest.class(c);
                }
                self
            }
            pub fn id(mut self, v: impl ::std::convert::Into<::std::string::String>) -> Self {
                self.__rest.id = ::std::option::Option::Some(v.into());
                self
            }
            pub fn style(mut self, v: impl ::std::convert::Into<::std::string::String>) -> Self {
                self.__rest.style(v);
                self
            }
            pub fn attr(mut self, k: impl ::std::convert::Into<::std::string::String>, v: impl ::std::convert::Into<::std::string::String>) -> Self {
                self.__rest.attr(k, v);
                self
            }
            /// `{...rest}` forwarded from a parent component
            pub fn spread(mut self, r: ::bd_ui::props::Rest) -> Self {
                self.__rest.extend(r);
                self
            }
            #(#event_setters)*
            #(#attr_setters)*
        }
        }
    } else {
        quote!()
    };
    let path = c.path;
    let css = c.css.clone().unwrap_or_default();
    let struct_doc = format!(" bd-svelte: {}:1:1", c.label);

    Ok(quote! {
        #[allow(unused_imports)]
        use ::bd_ui::prelude::*;
        #(#module_items)*
        #(#hoisted)*

        #props

        #[doc = #struct_doc]
        pub struct #name {
            __render: ::std::boxed::Box<dyn Fn() -> ::bd_ui::El>,
        }

        impl #name {
            /// Typed props builder (`build()` needs every required prop).
            pub fn props() -> PropsBuilder<#(#missing),*> {
                PropsBuilder { #(#store: ::std::option::Option::None,)* __rest: ::std::default::Default::default(), _m: ::std::marker::PhantomData }
            }
        }

        #(
            #[allow(non_camel_case_types)]
            #[doc(hidden)]
            pub struct #missing_ty;
        )*

        pub struct PropsBuilder #builder_gen {
            #(#store: ::std::option::Option<#store_ty>,)*
            __rest: ::bd_ui::props::Rest,
            _m: ::std::marker::PhantomData<#phantom>,
        }

        #setters

        #rest_setters

        impl ::bd_ui::props::Complete for PropsBuilder<#(#all_set),*> {}

        impl #builder_gen PropsBuilder #builder_gen {
            pub fn build(self) -> Props where Self: ::bd_ui::props::Complete {
                Props { #(#build_fields,)* __rest: self.__rest }
            }
        }

        impl ::bd_ui::Component for #name {
            type Props = Props;
            const PATH: &'static str = #path;
            const CSS: &'static str = #css;
            fn create(__props: ::bd_ui::State<Props>) -> Self {
                #(#body)*
                let __render = move || -> ::bd_ui::El { #root };
                #name { __render: ::std::boxed::Box::new(__render) }
            }
            fn render(&self) -> ::bd_ui::El {
                (self.__render)()
            }
        }
    })
}

/// A Rust identifier for an attribute name (`type` → `r#type`).
fn rust_ident(n: &str) -> syn::Ident {
    match syn::parse_str::<syn::Ident>(n) {
        Ok(i) => i,
        Err(_) => syn::Ident::new_raw(n, proc_macro2::Span::call_site()),
    }
}

/// Wrap `e` in a position marker for byte `at` of `file`.
pub fn mark(file: &str, label: &str, at: usize, e: Expr) -> Expr {
    let pos = Error::at(file, at, "");
    let (l, c) = (proc_macro2::Literal::usize_unsuffixed(pos.line), proc_macro2::Literal::usize_unsuffixed(pos.col));
    syn::parse_quote!(::bd_ui::__at!(#label, #l, #c, #e))
}

/// Like [`mark`], for code the compiler generated for a tag.
pub fn mark_tag(file: &str, label: &str, at: usize, e: Expr) -> Expr {
    let pos = Error::at(file, at, "");
    let (l, c) = (proc_macro2::Literal::usize_unsuffixed(pos.line), proc_macro2::Literal::usize_unsuffixed(pos.col));
    syn::parse_quote!(::bd_ui::__at!(#label, #l, #c, @tag, #e))
}

fn last_ident(t: &Type) -> Option<String> {
    match t {
        Type::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()),
        _ => None,
    }
}

/// `Option<T>` → `T`.
fn option_inner(t: &Type) -> Option<&Type> {
    let Type::Path(p) = t else { return None };
    let seg = p.path.segments.last()?;
    if seg.ident != "Option" {
        return None;
    }
    let syn::PathArguments::AngleBracketed(a) = &seg.arguments else { return None };
    match a.args.first()? {
        syn::GenericArgument::Type(t) => Some(t),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace() {
        assert_eq!(collapse_ws("\n  Hello  ", true, false), "Hello ");
        assert_eq!(collapse_ws("  !\n", false, true), " !");
        assert_eq!(collapse_ws("a \n b", true, true), "a b");
    }

    #[test]
    fn let_split() {
        assert_eq!(split_let("Some(x) = a.get(b == c)"), Some(("Some(x)", "a.get(b == c)")));
    }
}
