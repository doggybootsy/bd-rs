//! Syntax colours for multi-line inputs (`<input multiline lang="css">`).

use bd_css::values::Rgba;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok {
	Comment,
	Selector,
	AtRule,
	Property,
	Value,
	Number,
	Str,
	Punct,
}

impl Tok {
	/// Colours tuned for dark surfaces (the inspector).
	pub fn color(self) -> Rgba {
		let hex = |h: u32| Rgba {
			r: ((h >> 16) & 0xff) as f32 / 255.0,
			g: ((h >> 8) & 0xff) as f32 / 255.0,
			b: (h & 0xff) as f32 / 255.0,
			a: 1.0,
		};
		match self {
			Tok::Comment => hex(0x6a9955),
			Tok::Selector => hex(0xd7ba7d),
			Tok::AtRule => hex(0xc586c0),
			Tok::Property => hex(0x9cdcfe),
			Tok::Value => hex(0xce9178),
			Tok::Number => hex(0xb5cea8),
			Tok::Str => hex(0xce9178),
			Tok::Punct => hex(0xa8acb0),
		}
	}
}

/// Byte ranges of `css` with their token kind (gaps are whitespace).
/// A small state machine, not a parser: selectors outside blocks, then
/// `property: value;` inside, comments and strings anywhere.
pub fn css(css: &str) -> Vec<(usize, usize, Tok)> {
	let b = css.as_bytes();
	let mut out = vec![];
	let mut i = 0;
	let mut depth = 0usize;
	// inside a block: before the `:` of a declaration (property) or after it (value)
	let mut in_value = false;
	// `@media … {` keeps its own block a rule list
	let mut rule_blocks: Vec<bool> = vec![];
	while i < b.len() {
		let c = b[i];
		if c.is_ascii_whitespace() {
			i += 1;
			continue;
		}
		if c == b'/' && b.get(i + 1) == Some(&b'*') {
			let end = css[i + 2..].find("*/").map(|p| i + 2 + p + 2).unwrap_or(b.len());
			out.push((i, end, Tok::Comment));
			i = end;
			continue;
		}
		if c == b'"' || c == b'\'' {
			let mut j = i + 1;
			while j < b.len() && b[j] != c && b[j] != b'\n' {
				j += if b[j] == b'\\' { 2 } else { 1 };
			}
			let end = (j + 1).min(b.len());
			out.push((i, end, Tok::Str));
			i = end;
			continue;
		}
		let declarations = depth > 0 && !rule_blocks.last().copied().unwrap_or(false);
		match c {
			b'{' => {
				// a block of rules for at-rules (`@media`), of declarations otherwise
				let at = out.iter().rev().take_while(|t| t.2 != Tok::Punct).any(|t| t.2 == Tok::AtRule);
				rule_blocks.push(at);
				depth += 1;
				in_value = false;
				out.push((i, i + 1, Tok::Punct));
				i += 1;
			}
			b'}' => {
				rule_blocks.pop();
				depth = depth.saturating_sub(1);
				in_value = false;
				out.push((i, i + 1, Tok::Punct));
				i += 1;
			}
			b';' => {
				in_value = false;
				out.push((i, i + 1, Tok::Punct));
				i += 1;
			}
			b':' if declarations && !in_value => {
				in_value = true;
				out.push((i, i + 1, Tok::Punct));
				i += 1;
			}
			_ => {
				// a run up to the next delimiter for this state
				let stop: &[u8] = if declarations {
					if in_value { b";}\"'" } else { b":;{}" }
				} else {
					b"{};\"'"
				};
				let mut j = i;
				while j < b.len() && !stop.contains(&b[j]) && !(b[j] == b'/' && b.get(j + 1) == Some(&b'*')) && (b[j] != b'\n' || !declarations) {
					j += 1;
				}
				// trailing whitespace is not part of the token
				let mut e = j;
				while e > i && b[e - 1].is_ascii_whitespace() {
					e -= 1;
				}
				let tok = if !declarations {
					if c == b'@' { Tok::AtRule } else { Tok::Selector }
				} else if in_value {
					if c.is_ascii_digit() || c == b'-' || c == b'.' || c == b'#' {
						Tok::Number
					} else {
						Tok::Value
					}
				} else {
					Tok::Property
				};
				if e > i {
					out.push((i, e, tok));
				}
				i = j.max(i + 1);
			}
		}
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;

	fn kinds(s: &str) -> Vec<(&str, Tok)> {
		css(s).into_iter().map(|(a, b, t)| (&s[a..b], t)).collect()
	}

	#[test]
	fn rules_declarations_comments() {
		let k = kinds("/* hi */\n.row > svg {\n  color: red;\n  opacity: 0.5;\n}\n@media (x) { a { b: c } }");
		assert_eq!(k[0], ("/* hi */", Tok::Comment));
		assert_eq!(k[1], (".row > svg", Tok::Selector));
		assert!(k.contains(&("color", Tok::Property)));
		assert!(k.contains(&("red", Tok::Value)));
		assert!(k.contains(&("0.5", Tok::Number)));
		assert!(k.contains(&("@media (x)", Tok::AtRule)));
		assert!(k.contains(&("a", Tok::Selector)), "{k:?}");
		assert!(k.contains(&("b", Tok::Property)));
	}
}
