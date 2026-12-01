//! Scoped `<style>`: every compound selector gets the component's scope
//! class (`.s-1a2b3c`), which the compiler also puts on each element of the
//! component's markup. `:global(…)` leaves its selector alone.

use crate::parse::split_top;

/// Rewrite `css` so its rules only match this component's elements.
pub fn scope(css: &str, class: &str) -> String {
    let mut out = String::with_capacity(css.len() + 64);
    let b = css.as_bytes();
    let mut i = 0;
    let mut start = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = css[i + 2..].find("*/").map(|e| i + 2 + e + 2).unwrap_or(b.len());
                i = end;
                continue;
            }
            b'{' => {
                let prelude = &css[start..i];
                let close = block_end(css, i);
                let body = &css[i + 1..close];
                let p = prelude.trim();
                if p.starts_with("@media") || p.starts_with("@supports") || p.starts_with("@layer") || p.starts_with("@container") {
                    out.push_str(prelude);
                    out.push('{');
                    out.push_str(&scope(body, class));
                    out.push('}');
                } else if p.starts_with('@') {
                    out.push_str(&css[start..=close.min(b.len() - 1)]);
                } else {
                    let lead = &prelude[..prelude.len() - prelude.trim_start().len()];
                    out.push_str(lead);
                    out.push_str(&scope_selector_list(p, class));
                    out.push_str(" {");
                    out.push_str(body);
                    out.push('}');
                }
                i = close + 1;
                start = i;
                continue;
            }
            b';' if css[start..i].trim_start().starts_with('@') => {
                // `@import …;` / `@layer a, b;`
                out.push_str(&css[start..=i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push_str(&css[start..]);
    out
}

/// Index of the `}` closing the block opened at `open`.
fn block_end(css: &str, open: usize) -> usize {
    let b = css.as_bytes();
    let mut d = 0;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            b'{' => d += 1,
            b'}' => {
                d -= 1;
                if d == 0 {
                    return i;
                }
            }
            b'"' | b'\'' => {
                let q = b[i];
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    b.len().saturating_sub(1)
}

fn scope_selector_list(list: &str, class: &str) -> String {
    split_top(list, ',').into_iter().map(|(_, s)| scope_selector(s.trim(), class)).collect::<Vec<_>>().join(", ")
}

/// `a > b:hover c::before` → each compound gets `.class` (before any
/// pseudo-element); `:global(x)` → `x`.
fn scope_selector(sel: &str, class: &str) -> String {
    let mut out = String::new();
    let mut compound = String::new();
    let b = sel.as_bytes();
    let mut i = 0;
    let flush = |compound: &mut String, out: &mut String| {
        if compound.is_empty() {
            return;
        }
        out.push_str(&scope_compound(compound, class));
        compound.clear();
    };
    let mut depth = 0;
    while i < b.len() {
        let c = b[i] as char;
        match c {
            '(' | '[' => {
                depth += 1;
                compound.push(c);
            }
            ')' | ']' => {
                depth -= 1;
                compound.push(c);
            }
            ' ' | '\t' | '\n' | '>' | '+' | '~' if depth == 0 => {
                flush(&mut compound, &mut out);
                // collapse the combinator and its spaces
                let mut j = i;
                let mut comb = None;
                while j < b.len() && matches!(b[j], b' ' | b'\t' | b'\n' | b'>' | b'+' | b'~') {
                    if b[j] != b' ' && b[j] != b'\t' && b[j] != b'\n' {
                        comb = Some(b[j] as char);
                    }
                    j += 1;
                }
                if j < b.len() {
                    match comb {
                        Some(k) => {
                            out.push(' ');
                            out.push(k);
                            out.push(' ');
                        }
                        None => out.push(' '),
                    }
                }
                i = j;
                continue;
            }
            _ => compound.push(c),
        }
        i += 1;
    }
    flush(&mut compound, &mut out);
    out
}

fn scope_compound(c: &str, class: &str) -> String {
    if let Some(inner) = c.strip_prefix(":global(").and_then(|r| r.strip_suffix(')')) {
        return inner.to_string();
    }
    if c == "*" {
        return format!(".{class}");
    }
    match c.find("::") {
        Some(p) => format!("{}.{class}{}", &c[..p], &c[p..]),
        None => format!("{c}.{class}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoping() {
        let css = "/* c */ .a, div > .b:hover { color: red; }\n@media (width < 600px) { .c .d::before { x: y; } }\n:global(.theme) .e { z: 1; }";
        let s = scope(css, "s-1");
        assert!(s.contains(".a.s-1, div.s-1 > .b:hover.s-1 { color: red; }"), "{s}");
        assert!(s.contains("@media (width < 600px) { .c.s-1 .d.s-1::before { x: y; } }"), "{s}");
        assert!(s.contains(".theme .e.s-1 { z: 1; }"), "{s}");
    }
}
