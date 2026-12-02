//! Formatting `.svelte` files (`bd fmt`): the Rust in `<script lang="rust">`
//! goes through rustfmt (the repo's `rustfmt.toml`: tabs); markup and
//! `<style>` keep their structure and are re-indented with tabs.
//!
//! Script bodies aren't plain Rust: runes (`$state(…)`) and the props
//! destructuring (`let Props { a, b = 1 } = $props();`) are swapped for
//! placeholders rustfmt accepts, then put back.

/// Format a `.svelte` file. `rustfmt` formats a Rust source file (returns
/// `None` if it can't, e.g. a syntax error: that script is then only
/// re-indented).
pub fn format_svelte(text: &str, rustfmt: &dyn Fn(&str) -> Option<String>) -> String {
	let unit = indent_unit(text);
	let mut out = String::with_capacity(text.len());
	let mut rest = text;
	loop {
		let next = ["<script", "<style"].iter().filter_map(|t| rest.find(t).map(|i| (i, *t))).min();
		let Some((i, tag)) = next else {
			out.push_str(&retab(rest, unit));
			break;
		};
		out.push_str(&retab(&rest[..i], unit));
		let close = if tag == "<script" { "</script>" } else { "</style>" };
		let Some(open_end) = rest[i..].find('>').map(|e| i + e + 1) else {
			out.push_str(&rest[i..]);
			break;
		};
		let Some(body_end) = rest[open_end..].find(close).map(|e| open_end + e) else {
			out.push_str(&rest[i..]);
			break;
		};
		let open = &rest[i..open_end];
		let body = &rest[open_end..body_end];
		out.push_str(open);
		let formatted = if tag == "<script" && open.contains("lang=\"rust\"") {
			let module = open
				.split_whitespace()
				.any(|a| a == "module" || a == "module>" || a.starts_with("module="));
			format_script(body, module, rustfmt).unwrap_or_else(|| retab(body, unit))
		} else {
			retab(body, unit)
		};
		out.push_str(&formatted);
		out.push_str(close);
		rest = &rest[body_end + close.len()..];
	}
	out
}

/// The file's indentation step in spaces (smallest leading-space run), or 4.
pub fn indent_unit(text: &str) -> usize {
	text.lines()
		.filter(|l| !l.trim().is_empty())
		.map(|l| l.len() - l.trim_start_matches(' ').len())
		.filter(|&n| n > 0)
		.min()
		.unwrap_or(4)
}

/// Leading spaces → tabs (`unit` spaces per tab; a remainder stays as spaces
/// for alignment).
pub fn retab(s: &str, unit: usize) -> String {
	let unit = unit.max(1);
	s.split_inclusive('\n')
		.map(|line| {
			let tabs = line.len() - line.trim_start_matches('\t').len();
			let after_tabs = &line[tabs..];
			let spaces = after_tabs.len() - after_tabs.trim_start_matches(' ').len();
			let body = &after_tabs[spaces..];
			if body.trim().is_empty() {
				// blank line: no trailing whitespace
				return if line.ends_with('\n') { "\n".to_string() } else { String::new() };
			}
			format!("{}{}{}", "\t".repeat(tabs + spaces / unit), " ".repeat(spaces % unit), body)
		})
		.collect()
}

const RUNE_SWAPS: &[(&str, &str)] = &[
	("$state.raw(", "__bd_rune_state_raw("),
	("$derived.by(", "__bd_rune_derived_by("),
	("$effect.pre(", "__bd_rune_effect_pre("),
	("$state(", "__bd_rune_state("),
	("$derived(", "__bd_rune_derived("),
	("$effect(", "__bd_rune_effect("),
	("$props(", "__bd_rune_props("),
	("$bindable(", "__bd_rune_bindable("),
];

/// rustfmt a script body; `None` if rustfmt refuses it.
fn format_script(body: &str, module: bool, rustfmt: &dyn Fn(&str) -> Option<String>) -> Option<String> {
	let mut code = body.to_string();
	for (from, to) in RUNE_SWAPS {
		code = code.replace(from, to);
	}
	// `let Props { a, b = 1 } = $props();` → a placeholder statement
	let mut props = None;
	if let Some((start, end)) = find_props_statement(&code) {
		props = Some(code[start..end].to_string());
		code.replace_range(start..end, "__bd_props!();");
	}
	let formatted = if module {
		rustfmt(&code)?
	} else {
		// statements: format as the body of a function, then unwrap it
		let wrapped = format!("fn __bd_script() {{\n{code}\n}}\n");
		let f = rustfmt(&wrapped)?;
		let inner = f.strip_prefix("fn __bd_script() {")?.trim_end().strip_suffix('}')?;
		inner
			.trim_matches('\n')
			.lines()
			.map(|l| l.strip_prefix('\t').unwrap_or(l))
			.collect::<Vec<_>>()
			.join("\n")
	};
	let mut s = formatted.trim_matches('\n').trim_end().to_string();
	if let Some(p) = props {
		s = s.replace("__bd_props!();", &tidy_props(&p));
	}
	for (from, to) in RUNE_SWAPS {
		s = s.replace(to, from);
	}
	// inside the tag: one tab in, blank lines around
	let indented: Vec<String> = s.lines().map(|l| if l.is_empty() { String::new() } else { format!("\t{l}") }).collect();
	Some(format!("\n{}\n", indented.join("\n")))
}

/// The `let Props { … } = __bd_rune_props();` statement's byte range.
fn find_props_statement(code: &str) -> Option<(usize, usize)> {
	let mut from = 0;
	while let Some(rel) = code[from..].find("let") {
		let start = from + rel;
		from = start + 3;
		if !code[start + 3..].trim_start().starts_with("Props") {
			continue;
		}
		let brace = start + code[start..].find('{')?;
		let close = crate::parse::match_brace(code, brace)?;
		let tail = code[close + 1..].trim_start();
		if !tail.starts_with('=') || !tail[1..].trim_start().starts_with("__bd_rune_props(") {
			continue;
		}
		let semi = close + 1 + code[close + 1..].find(';')?;
		return Some((start, semi + 1));
	}
	None
}

/// `let Props {a,b = 1,  ..rest} = $props();` on one line with even spacing.
fn tidy_props(stmt: &str) -> String {
	let Some(open) = stmt.find('{') else { return stmt.to_string() };
	let Some(close) = crate::parse::match_brace(stmt, open) else {
		return stmt.to_string();
	};
	let fields: Vec<String> = crate::parse::split_top(&stmt[open + 1..close], ',')
		.into_iter()
		.map(|(_, f)| f.split_whitespace().collect::<Vec<_>>().join(" ").replace(" = ", "=").replace('=', " = "))
		.filter(|f| !f.is_empty())
		.collect();
	format!("let Props {{ {} }} = __bd_rune_props();", fields.join(", "))
}

#[cfg(test)]
mod tests {
	use super::*;

	/// rustfmt stand-in: indents each line by its brace depth, with tabs.
	fn fake_rustfmt(s: &str) -> Option<String> {
		syn::parse_file(s).ok()?;
		let mut depth: usize = 0;
		let mut out = String::new();
		for l in s.lines() {
			let t = l.trim();
			let closes = t.starts_with('}') as usize;
			if !t.is_empty() {
				out.push_str(&"\t".repeat(depth - closes.min(depth)));
				out.push_str(t);
			}
			out.push('\n');
			depth = (depth + t.matches('{').count()).saturating_sub(t.matches('}').count());
		}
		Some(out)
	}

	#[test]
	fn markup_and_style_become_tabs() {
		let src = "<div>\n  <text>hi</text>\n  {#if a}\n    <div />\n  {/if}\n</div>\n\n<style>\n  .a {\n    color: red;\n  }\n</style>\n";
		let out = format_svelte(src, &fake_rustfmt);
		assert_eq!(
			out,
			"<div>\n\t<text>hi</text>\n\t{#if a}\n\t\t<div />\n\t{/if}\n</div>\n\n<style>\n\t.a {\n\t\tcolor: red;\n\t}\n</style>\n"
		);
	}

	#[test]
	fn scripts_keep_runes_and_props() {
		let src = "<script lang=\"rust\">\n  struct Props { a: u32, b: u32 }\n  let Props {a,  b = 1} = $props();\n  let mut n = $state(a);\n  $effect(|| println!(\"{n}\"));\n</script>\n<div>{n}</div>\n";
		let out = format_svelte(src, &fake_rustfmt);
		assert!(out.contains("\tlet Props { a, b = 1 } = $props();\n"), "{out}");
		assert!(out.contains("\tlet mut n = $state(a);\n"), "{out}");
		assert!(out.contains("\t$effect(|| println!(\"{n}\"));\n"), "{out}");
		assert!(!out.contains("__bd"), "{out}");
		// and it still compiles
		crate::compile_component(&out, "X", "x::X").unwrap();
	}

	#[test]
	fn module_script_has_no_leading_blank_line() {
		let src = "<script lang=\"rust\" module>\n\n  use x::Y;\n</script>\n";
		assert_eq!(
			format_svelte(src, &fake_rustfmt),
			"<script lang=\"rust\" module>\n\tuse x::Y;\n</script>\n"
		);
	}

	#[test]
	fn unformattable_script_is_only_reindented() {
		let src = "<script lang=\"rust\">\n  let x = ;\n</script>\n";
		assert_eq!(format_svelte(src, &fake_rustfmt), "<script lang=\"rust\">\n\tlet x = ;\n</script>\n");
	}
}
