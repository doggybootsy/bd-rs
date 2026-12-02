//! The rust-analyzer view of a `.svelte` file: a Rust file holding every
//! piece of the author's Rust *verbatim* (scripts, `{expressions}`,
//! handlers, `{#each}`/`{#if let}` bindings, component props) in the right
//! scopes, plus a map from its offsets back to the `.svelte`. The VS Code
//! extension forwards completion/hover/definition there and maps results
//! back. It's included under `#[cfg(rust_analyzer)]` only: rustc never
//! compiles it.
//!
//! Runes are identities here (`bd_ui::ide`): `$state(0)` is `0`, so state
//! reads as the value an author thinks it is.

use crate::Error;
use crate::parse::{AttrValue, Element, Node, Part, Src, parse};
use crate::script::replace_runes;

/// The shadow file and its map: (svelte offset, shadow offset, length), all
/// in UTF-16 code units (what editors count).
pub struct Shadow {
	pub code: String,
	pub map: Vec<(usize, usize, usize)>,
	/// this component's props for editors: (name, type, required)
	pub props: Vec<(String, String, bool)>,
	/// takes undeclared attributes (`..rest`)
	pub rest: bool,
}

struct W<'a> {
	file: &'a str,
	out: String,
	/// byte offsets: (svelte, shadow, len)
	segs: Vec<(usize, usize, usize)>,
}

impl W<'_> {
	fn raw(&mut self, s: &str) {
		self.out.push_str(s);
	}

	/// Copy `src` verbatim (runes renamed to same-length helpers).
	fn src(&mut self, src: &Src) {
		self.segs.push((src.at, self.out.len(), src.code.len()));
		self.out.push_str(&replace_runes(&src.code));
	}

	/// Copy part of the file at `at..at+len`.
	fn span(&mut self, at: usize, len: usize) {
		let s = &self.file[at..at + len];
		self.segs.push((at, self.out.len(), len));
		self.out.push_str(s);
	}
}

pub fn shadow(file: &str) -> Result<Shadow, Error> {
	shadow_for(file, "", "")
}

/// The shadow of component `name` (file stem) at `label` (its path, for
/// go-to-definition markers). With a name, it also declares the component's
/// live props builder (`Name::__ide_props()`), which other components'
/// shadows use: a prop change shows up everywhere as it's typed, no build.
pub fn shadow_for(file: &str, name: &str, label: &str) -> Result<Shadow, Error> {
	let f = parse(file)?;
	let mut w = W {
		file,
		out: String::new(),
		segs: vec![],
	};
	w.raw("// rust-analyzer's view of a .svelte file (bd_ui_build). Generated: don't edit.\n");
	w.raw(
		"#[allow(unused_imports)]\nuse super::*;\n#[allow(unused_imports)]\nuse ::bd_ui::prelude::*;\n#[allow(unused_imports)]\nuse ::bd_ui::ide::*;\n\n",
	);
	if let Some(m) = &f.module {
		w.src(m);
		w.raw("\n\n");
	}
	w.raw("#[allow(unused, non_snake_case, unreachable_code, clippy::all)]\nfn __bd_component() {\n");
	if let Some(inst) = &f.instance {
		// `let Props { a, b = 1, ..rest } = $props();` isn't Rust: blank it
		// (same length, so offsets hold) and declare the names before
		let mut code = inst.code.clone();
		if let Some((start, end, fields)) = crate::script::find_props_destructure(&code) {
			// the names stay mapped to where they're written (rename, hover)
			let mut names = vec![];
			let mut rest = None;
			for (off, f) in fields {
				let t = f.trim();
				if let Some(r) = t.strip_prefix("..") {
					let r_lead = r.len() - r.trim_start().len();
					rest = Some((inst.at + off + 2 + r_lead, r.trim().len()));
				} else if !t.is_empty() {
					let name = t.split('=').next().unwrap_or(t).trim_end();
					names.push((inst.at + off, name.len()));
				}
			}
			w.raw("let Props { ");
			for (at, len) in names {
				w.span(at, len);
				w.raw(", ");
			}
			w.raw(".. } = _props();\n");
			if let Some((at, len)) = rest {
				w.raw("let ");
				w.span(at, len);
				w.raw(": ::bd_ui::props::Rest = _props();\n");
			}
			let blank: String = code[start..end].chars().map(|c| if c == '\n' { '\n' } else { ' ' }).collect();
			code.replace_range(start..end, &blank);
		}
		w.src(&Src { code, at: inst.at });
		// end whatever is being typed: `a` then the markup's first `{ … }` would
		// otherwise read as the struct literal `a { … }` (completion would offer
		// paths, not locals)
		w.raw("\n;\n");
	}
	nodes(&mut w, &f.nodes);
	w.raw("}\n");
	let script = crate::script::process(file, label, f.instance.as_ref()).ok();
	if !name.is_empty() {
		ide_props(&mut w, name, label, script.as_ref());
	}
	let mut sh = to_utf16(file, w);
	sh.rest = script.as_ref().is_some_and(|sc| sc.rest.is_some());
	sh.props = script.map(|sc| sc.prop_list()).unwrap_or_default();
	Ok(sh)
}

/// `impl super::Name { fn __ide_props() }`: a builder with one setter per
/// current prop (typed as the real one), plus the attributes every component
/// takes. Lives in this component's shadow, so it follows its `struct Props`
/// as it's edited.
fn ide_props(w: &mut W, name: &str, label: &str, sc: Option<&crate::script::Script>) {
	w.raw("\n#[allow(dead_code, unused, non_camel_case_types, clippy::all)]\npub struct __BdIdeProps;\n");
	w.raw("#[allow(dead_code, unused, clippy::all)]\nimpl __BdIdeProps {\n");
	let mut declared = vec![];
	if let Some(sc) = sc {
		let positions = sc.prop_positions();
		for (prop, ty, _) in sc.prop_list() {
			let (l, c) = positions.iter().find(|(p, _, _)| *p == prop).map(|(_, l, c)| (*l, *c)).unwrap_or((1, 1));
			let inner = ty.strip_prefix("Option<").and_then(|t| t.strip_suffix('>'));
			let concrete = |t: &str| t.starts_with("Callback") || t.starts_with("Snippet");
			let arg = if sc.bindables.contains(&prop) {
				format!("::bd_ui::State<{ty}>")
			} else if concrete(&ty) {
				ty.clone()
			} else if let Some(t) = inner.filter(|t| concrete(t)) {
				t.to_owned()
			} else {
				format!("impl ::bd_ui::IntoProp<{ty}>")
			};
			w.raw(&format!(
				"\t/// bd-svelte: {label}:{l}:{c}\n\tpub fn {}(self, v: {arg}) -> Self {{ self }}\n",
				raw_ident(&prop)
			));
			declared.push(prop);
		}
	}
	// undeclared attributes: only with `..rest` (as in the compiled builder)
	if sc.is_none_or(|sc| sc.rest.is_none()) {
		w.raw("}\n");
		w.raw(&format!("#[allow(dead_code, unused, clippy::all)]\nimpl super::{name} {{\n\t/// bd-svelte: {label}:1:1\n\tpub fn __ide_props() -> __BdIdeProps {{ __BdIdeProps }}\n}}\n"));
		return;
	}
	for (n, sig) in [
		("class", "v: impl ::std::convert::Into<::std::string::String>"),
		("id", "v: impl ::std::convert::Into<::std::string::String>"),
		("style", "v: impl ::std::convert::Into<::std::string::String>"),
		("class_if", "c: &str, cond: bool"),
		(
			"attr",
			"k: impl ::std::convert::Into<::std::string::String>, v: impl ::std::convert::Into<::std::string::String>",
		),
		("spread", "r: ::bd_ui::props::Rest"),
	] {
		if !declared.iter().any(|d| d == n) {
			w.raw(&format!("\tpub fn {n}(self, {sig}) -> Self {{ self }}\n"));
		}
	}
	for ev in [
		"onclick",
		"onmousedown",
		"onmouseup",
		"onmousemove",
		"onmouseenter",
		"onmouseleave",
		"onkeydown",
		"onkeyup",
		"onfocus",
		"onblur",
		"onwheel",
		"oninput",
		"onchange",
	] {
		if !declared.iter().any(|d| d == ev) {
			w.raw(&format!("\tpub fn {ev}(self, v: ::bd_ui::Callback<::bd_ui::Event>) -> Self {{ self }}\n"));
		}
	}
	for a in [
		"placeholder",
		"title",
		"tabindex",
		"disabled",
		"role",
		"name",
		"type",
		"href",
		"alt",
		"autofocus",
		"readonly",
		"hidden",
		"value",
		"checked",
		"label",
	] {
		if !declared.iter().any(|d| d == a) {
			w.raw(&format!(
				"\tpub fn {}(self, v: impl ::std::fmt::Display) -> Self {{ self }}\n",
				raw_ident(a)
			));
		}
	}
	w.raw("}\n");
	w.raw(&format!("#[allow(dead_code, unused, clippy::all)]\nimpl super::{name} {{\n\t/// bd-svelte: {label}:1:1\n\tpub fn __ide_props() -> __BdIdeProps {{ __BdIdeProps }}\n}}\n"));
}

fn nodes(w: &mut W, ns: &[Node]) {
	for n in ns {
		node(w, n);
	}
}

fn show(w: &mut W, src: &Src) {
	w.raw("__bd_show(&(");
	w.src(src);
	w.raw("));\n");
}

fn node(w: &mut W, n: &Node) {
	match n {
		Node::Text(_) => {}
		Node::Expr(e) => show(w, e),
		Node::Element(e) if e.name.starts_with(|c: char| c.is_ascii_uppercase()) => component(w, e),
		Node::Element(e) => {
			for a in &e.attrs {
				match &a.value {
					AttrValue::Expr(src) if a.name.starts_with("on") => {
						w.raw("__bd_on(");
						w.src(src);
						w.raw(");\n");
					}
					AttrValue::Expr(src) => show(w, src),
					AttrValue::Interp(parts) => interp(w, parts),
					// `class:active` reads the variable `active`
					AttrValue::None if a.name.starts_with("class:") => {
						w.raw("__bd_show(&(");
						w.span(a.at + 6, a.name.len() - 6);
						w.raw("));\n");
					}
					_ => {}
				}
			}
			w.raw("{\n");
			nodes(w, &e.children);
			w.raw("}\n");
		}
		Node::If { branches, otherwise } => {
			for (k, (cond, body)) in branches.iter().enumerate() {
				w.raw(if k == 0 { "if " } else { " else if " });
				// binding names with their offsets in the file
				let mut owned: Vec<(String, Option<usize>)> = vec![];
				let c = cond.code.trim_start();
				let lead = cond.code.len() - c.len();
				match c
					.strip_prefix("let ")
					.and_then(|rest| crate::codegen::split_let(rest).map(|(p, e)| (rest, p, e)))
				{
					Some((rest, pat, expr)) => {
						let rest_at = cond.at + lead + 4;
						let pat_at = rest_at + rest.find(pat).unwrap_or(0);
						let expr_at = rest_at + rest.rfind(expr).unwrap_or(0);
						w.raw("let ");
						w.span(pat_at, pat.len());
						w.raw(" = &(");
						w.span(expr_at, expr.len());
						w.raw(")");
						if let Ok(p) = syn::parse::Parser::parse_str(syn::Pat::parse_multi_with_leading_vert, pat) {
							let mut names = vec![];
							crate::script::pat_idents(&p, &mut names);
							owned = names
								.into_iter()
								.map(|n| (find_word(pat, &n).map(|i| pat_at + i), n))
								.map(|(at, n)| (n, at))
								.collect();
						}
					}
					None => {
						w.raw("(");
						w.src(cond);
						w.raw(")");
					}
				}
				w.raw(" {\n");
				// matched by reference, then owned (as in the compiled component)
				// (the owned name maps to the pattern's, so go-to-definition lands there)
				for (n, at) in owned.iter().filter(|(n, _)| n.as_str() != "_") {
					w.raw("let ");
					match at {
						Some(at) => w.span(*at, n.len()),
						None => w.raw(n),
					}
					w.raw(&format!(" = {n}.clone();\n"));
				}
				nodes(w, body);
				w.raw("}");
			}
			if let Some(o) = otherwise {
				w.raw(" else {\n");
				nodes(w, o);
				w.raw("}");
			}
			w.raw("\n");
		}
		Node::Each {
			iter,
			pattern,
			index,
			key,
			body,
			otherwise,
		} => {
			let by_value = syn::parse_str::<syn::Expr>(&replace_runes(&iter.code))
				.map(|e| {
					matches!(
						e,
						syn::Expr::Range(_) | syn::Expr::MethodCall(_) | syn::Expr::Call(_) | syn::Expr::Macro(_) | syn::Expr::Array(_)
					)
				})
				.unwrap_or(false);
			// items are owned clones, as in the compiled component
			w.raw("for (");
			w.raw(index.as_deref().unwrap_or("_"));
			w.raw(", __bd_item");
			w.raw(if by_value {
				") in ::std::iter::IntoIterator::into_iter("
			} else {
				") in ::std::iter::IntoIterator::into_iter(&("
			});
			w.src(iter);
			w.raw(if by_value { ").enumerate() {\nlet " } else { ")).enumerate() {\nlet " });
			w.src(pattern);
			w.raw(" = __bd_item.clone();\n");
			if let Some(k) = key {
				show(w, k);
			}
			nodes(w, body);
			w.raw("}\n");
			if let Some(o) = otherwise {
				w.raw("{\n");
				nodes(w, o);
				w.raw("}\n");
			}
		}
		Node::Const(src) => {
			w.raw("let ");
			w.src(src);
			w.raw(";\n");
		}
		Node::Render(src) => {
			// `x()` → `(x).render()`, `x(a)` → `(x).render_with(a)`, pieces mapped
			let code = &src.code;
			if let (Some(open), true) = (code.find('('), code.trim_end().ends_with(')')) {
				let close = code.trim_end().len() - 1;
				let func = &code[..open];
				let args = &code[open + 1..close];
				w.raw("let _ = (");
				w.span(src.at, func.trim_end().len());
				if args.trim().is_empty() {
					w.raw(").render();\n");
				} else {
					let many = crate::parse::split_top(args, ',').iter().filter(|(_, a)| !a.trim().is_empty()).count() > 1;
					w.raw(if many { ").render_with((" } else { ").render_with(" });
					w.span(src.at + open + 1, args.len());
					w.raw(if many { "));\n" } else { ");\n" });
				}
			}
		}
		Node::Snippet { name, params, body } => {
			// a real `Snippet`, so it can be passed as a prop
			w.raw(&format!("let {name} = ::bd_ui::Snippet::new(|"));
			if params.code.trim().is_empty() {
				w.raw("_: ()")
			} else {
				w.src(params)
			}
			w.raw("| {\n");
			nodes(w, body);
			w.raw("::bd_ui::El::fragment([])\n});\n");
		}
		Node::Key { expr, body } => {
			show(w, expr);
			w.raw("{\n");
			nodes(w, body);
			w.raw("}\n");
		}
		Node::Await {
			future,
			pending,
			then,
			catch,
		} => {
			w.raw("{\nlet __bd_future = ");
			w.src(future);
			w.raw(";\n");
			nodes(w, pending);
			if let Some((pat, body)) = then {
				w.raw("{\nlet ");
				if pat.code.trim().is_empty() {
					w.raw("_")
				} else {
					w.src(pat)
				}
				w.raw(if catch.is_some() {
					" = __bd_await(__bd_future).unwrap();\n"
				} else {
					" = __bd_await(__bd_future);\n"
				});
				nodes(w, body);
				w.raw("}\n");
			}
			if let Some((pat, body)) = catch {
				w.raw("{\nlet ");
				if pat.code.trim().is_empty() {
					w.raw("_")
				} else {
					w.src(pat)
				}
				w.raw(" = __bd_await_err(__bd_future);\n");
				nodes(w, body);
				w.raw("}\n");
			}
			w.raw("}\n");
		}
	}
}

fn interp(w: &mut W, parts: &[Part]) {
	for p in parts {
		if let Part::Expr(e) = p {
			show(w, e);
		}
	}
}

/// `<Row label={x} onpick={|_| …}>`: each prop through the real typed
/// builder, so prop names complete and closure parameters get their types.
fn component(w: &mut W, e: &Element) {
	// the tag name and each prop name are mapped, so hover and go-to-definition
	// work on them (the component's struct, the prop's setter)
	let name_at = e.at + 1;
	let name_len = e.name.len();
	let head = |w: &mut W| {
		w.raw("let _ = ");
		w.span(name_at, name_len);
		// the live builder from that component's own shadow (not the last build's)
		w.raw("::__ide_props()");
	};
	head(w);
	w.raw(";\n");
	for a in &e.attrs {
		let setter = &a.name;
		let plain = !setter.contains(':') && setter != "..." && !setter.contains('-');
		let setter_out = |w: &mut W| {
			w.raw(".");
			if raw_ident(setter) == *setter {
				w.span(a.at, setter.len())
			} else {
				w.raw(&raw_ident(setter))
			}
			w.raw("(");
		};
		match &a.value {
			AttrValue::Static(v) if plain => {
				head(w);
				setter_out(w);
				w.raw(&format!("{v:?});\n"));
			}
			AttrValue::None if plain => {
				head(w);
				setter_out(w);
				w.raw("true);\n");
			}
			AttrValue::Expr(src) if plain => {
				let is_closure = syn::parse_str::<syn::Expr>(&replace_runes(&src.code)).is_ok_and(|e| matches!(e, syn::Expr::Closure(_)));
				head(w);
				setter_out(w);
				if is_closure {
					w.raw("::bd_ui::Callback::new(");
					w.src(src);
					w.raw(")");
				} else {
					w.src(src);
				}
				w.raw(");\n");
			}
			AttrValue::Expr(src) => show(w, src),
			AttrValue::Interp(parts) => interp(w, parts),
			_ => {}
		}
	}
	// children are a snippet: their own scope
	w.raw("let _ = || {\n");
	nodes(w, &e.children);
	w.raw("};\n");
}

/// Offset of `word` as a whole identifier in `s`.
fn find_word(s: &str, word: &str) -> Option<usize> {
	let is_id = |c: char| c.is_alphanumeric() || c == '_';
	s.match_indices(word)
		.map(|(i, _)| i)
		.find(|&i| !s[..i].chars().next_back().is_some_and(is_id) && !s[i + word.len()..].chars().next().is_some_and(is_id))
}

fn raw_ident(n: &str) -> String {
	if syn::parse_str::<syn::Ident>(n).is_ok() {
		n.to_owned()
	} else {
		format!("r#{n}")
	}
}

/// Byte offsets → UTF-16 offsets (editors count UTF-16 code units).
fn to_utf16(file: &str, w: W) -> Shadow {
	fn table(s: &str) -> Vec<usize> {
		let mut t = vec![0usize; s.len() + 1];
		let mut u = 0;
		for (b, c) in s.char_indices() {
			for k in 0..c.len_utf8() {
				t[b + k] = u;
			}
			u += c.len_utf16();
		}
		t[s.len()] = u;
		t
	}
	let (ts, tc) = (table(file), table(&w.out));
	let map = w
		.segs
		.iter()
		.map(|&(s, c, len)| {
			let s16 = ts[s];
			(s16, tc[c], ts[(s + len).min(file.len())] - s16)
		})
		.collect();
	Shadow {
		code: w.out,
		map,
		props: vec![],
		rest: false,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn props_names_and_render_are_mapped() {
		let src = "<script lang=\"rust\">\n\tstruct Props { row: Snippet<u32>, n: u32 }\n\tlet Props { row, n = 2, ..rest } = $props();\n</script>\n{@render row(n + 1)}";
		let s = shadow(src).unwrap();
		assert!(s.code.contains("let Props { row, n, .. } = _props();"), "{}", s.code);
		assert!(s.code.contains("let rest: ::bd_ui::props::Rest = _props();"), "{}", s.code);
		assert!(s.code.contains("let _ = (row).render_with(n + 1);"), "{}", s.code);
		// `n` in the destructure maps back to where it's written
		let n_at = src.find("n = 2").unwrap();
		let mapped = s.map.iter().any(|&(a, _, len)| a == n_at && len == 1);
		assert!(mapped, "{:?}", s.map);
		syn::parse_file(&s.code).unwrap_or_else(|e| panic!("{e}\n{}", s.code));
	}

	#[test]
	fn verbatim_pieces_and_map() {
		let src = "<script lang=\"rust\">\n\tstruct Props { items: Vec<u32> }\n\tlet Props { items, n = 1 } = $props();\n\tlet mut count = $state(0);\n</script>\n<div onclick={|e| count += e.x as i32}>\n\t{#each items as item, i (item)}<text>{item + count}</text>{/each}\n\t{#if let Some(x) = items.first()}{x}{/if}\n</div>";
		let s = shadow(src).unwrap();
		// every mapped piece is the same text on both sides (runes renamed same-length)
		for &(a, b, len) in &s.map {
			let left: String = src.encode_utf16().skip(a).take(len).map(|u| u as u8 as char).collect();
			let right: String = s.code.encode_utf16().skip(b).take(len).map(|u| u as u8 as char).collect();
			if left.contains("$props(") {
				// the props destructure is blanked on purpose (declared above it)
				assert_eq!(left.len(), right.len());
				continue;
			}
			assert_eq!(left.replace("$state(", "_state("), right, "segment {a}->{b}");
		}
		for want in [
			"let Props { items, n, .. } = _props();",
			"let mut count = _state(0);",
			"__bd_on(|e| count += e.x as i32);",
			"for (i, __bd_item) in ::std::iter::IntoIterator::into_iter(&(items)).enumerate() {\nlet item = __bd_item.clone();",
			"if let Some(x) = &(items.first()) {\nlet x = x.clone();",
		] {
			assert!(s.code.contains(want), "missing {want:?} in\n{}", s.code);
		}
		// it's Rust
		syn::parse_file(&s.code).unwrap_or_else(|e| panic!("{e}\n{}", s.code));
	}

	#[test]
	fn directive_shorthand_and_if_let_bindings_map_to_the_file() {
		let src = "<script lang=\"rust\">\n\tstruct Props { active: bool, children: Option<Snippet> }\n\tlet Props { active, children } = $props();\n</script>\n<div class:active>{#if let Some(c) = children}{@render c()}{/if}</div>";
		let s = shadow(src).unwrap();
		// shadow text at each mapped segment is the file's text there
		let back = |file_at: usize| s.map.iter().filter(|(f, _, l)| *f <= file_at && file_at < f + l).count();
		let active = src.find("class:active").unwrap() + 6;
		assert_eq!(back(active), 1, "class:active's name is in the shadow\n{}", s.code);
		let c = src.find("Some(c)").unwrap() + 5;
		// the pattern and the owned re-binding both point at it
		assert_eq!(back(c), 2, "{}", s.code);
		syn::parse_file(&s.code).unwrap_or_else(|e| panic!("{e}\n{}", s.code));
	}
}
