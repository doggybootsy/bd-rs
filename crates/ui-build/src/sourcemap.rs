//! Map a position in the generated `bd_ui.rs` back to its `.svelte` source,
//! through the `::bd_ui::__at!("File.svelte", line, col, expr)` markers the
//! compiler wraps around user code. Used by `bd build` for rustc errors.

/// A `.svelte` position (1-based line and column).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub file: String,
    pub line: usize,
    pub col: usize,
}

struct Marker {
    /// byte range of the whole `__at!(…)` invocation
    start: usize,
    end: usize,
    /// byte offset where the wrapped expression starts
    expr: usize,
    /// `@tag`: generated code, so no column offsets inside it
    tag: bool,
    loc: Location,
}

fn markers(text: &str) -> Vec<Marker> {
    let mut out = vec![];
    let mut from = 0;
    while let Some(rel) = text[from..].find("__at!(") {
        let start = from + rel;
        from = start + 6;
        if let Some(m) = marker_at(text, start) {
            out.push(m);
        }
    }
    out
}

fn marker_at(text: &str, start: usize) -> Option<Marker> {
    let b = text.as_bytes();
    let open = start + 5;
    let mut i = open + 1;
    let skip_ws = |i: &mut usize| {
        while *i < b.len() && b[*i].is_ascii_whitespace() {
            *i += 1;
        }
    };
    skip_ws(&mut i);
    // "file"
    if b.get(i) != Some(&b'"') {
        return None;
    }
    let mut file = String::new();
    i += 1;
    while i < b.len() && b[i] != b'"' {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 1;
        }
        file.push(b[i] as char);
        i += 1;
    }
    i += 1;
    let mut nums = [0usize; 2];
    for n in nums.iter_mut() {
        skip_ws(&mut i);
        if b.get(i) != Some(&b',') {
            return None;
        }
        i += 1;
        skip_ws(&mut i);
        let s = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        *n = text[s..i].parse().ok()?;
    }
    skip_ws(&mut i);
    if b.get(i) != Some(&b',') {
        return None;
    }
    i += 1;
    skip_ws(&mut i);
    let tag = text[i..].starts_with("@tag") || text[i..].starts_with("@ tag");
    let expr = i;
    let end = close_paren(b, open)?;
    Some(Marker { start, end: end + 1, expr, tag, loc: Location { file, line: nums[0], col: nums[1] } })
}

/// Index of the `)` matching the `(` at `open` (strings and chars skipped).
fn close_paren(b: &[u8], open: usize) -> Option<usize> {
    let mut d = 0i32;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            b'(' | b'[' | b'{' => d += 1,
            b')' | b']' | b'}' => {
                d -= 1;
                if d == 0 {
                    return Some(i);
                }
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'\'' if b.get(i + 2) == Some(&b'\'') => i += 2,
            b'\'' if b.get(i + 1) == Some(&b'\\') => {
                while i + 1 < b.len() && b[i + 1] != b'\'' {
                    i += 1;
                }
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The `.svelte` position for byte `offset` of the generated file: the
/// innermost marker around it, plus the column offset when the error is on
/// the expression's first line.
pub fn locate(generated: &str, offset: usize) -> Option<Location> {
    let m = markers(generated).into_iter().filter(|m| m.start <= offset && offset < m.end).max_by_key(|m| m.start)?;
    let mut loc = m.loc.clone();
    if offset >= m.expr && !m.tag {
        let between = &generated[m.expr..offset];
        if !between.contains('\n') {
            loc.col += between.chars().count();
        }
    }
    Some(loc)
}

/// Line `n` (1-based) of a source file, for showing the context of an error.
pub fn source_line(path: &str, n: usize) -> Option<String> {
    std::fs::read_to_string(path).ok()?.lines().nth(n.checked_sub(1)?).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn innermost_marker_and_column() {
        let g = r#"fn f() { let a = ::bd_ui::__at!("ui/A.svelte", 3, 7, foo(::bd_ui::__at!("ui/A.svelte", 3, 11, x + "y"))); }"#;
        let at = g.find("+ \"y\"").unwrap();
        assert_eq!(locate(g, at), Some(Location { file: "ui/A.svelte".into(), line: 3, col: 13 }));
        let at = g.find("foo").unwrap();
        assert_eq!(locate(g, at), Some(Location { file: "ui/A.svelte".into(), line: 3, col: 7 }));
        assert_eq!(locate(g, 0), None);
    }

    #[test]
    fn tag_markers_keep_the_tag_position() {
        let g = r#"x(::bd_ui::__at!("A.svelte", 9, 3, @tag, ::bd_ui::El::component::<Missing>(Missing::props().build())))"#;
        let at = g.find("Missing>").unwrap();
        assert_eq!(locate(g, at), Some(Location { file: "A.svelte".into(), line: 9, col: 3 }));
    }

    #[test]
    fn markers_in_compiled_output() {
        let src = "<script lang=\"rust\">\n  let mut n = $state(0);\n</script>\n<div>\n  {n + 1}\n</div>";
        let (code, _) = crate::compile_component(src, "X", "x::X").unwrap();
        let pretty = prettyplease::unparse(&syn::parse_str(&code).unwrap());
        // the `{n + 1}` expression: line 5, column 4 (after `{`)
        let at = pretty.find("+ 1").unwrap();
        let loc = locate(&pretty, at).expect("inside a marker");
        assert_eq!((loc.file.as_str(), loc.line), ("X.svelte", 5));
        assert!(loc.col > 4, "{loc:?}");
        // the `$state(0)` initializer: line 2
        let sn = pretty.find("State::new(").unwrap();
        let at = sn + pretty[sn..].find(", 0)").unwrap() + 2;
        assert_eq!(locate(&pretty, at).map(|l| l.line), Some(2));
    }
}
