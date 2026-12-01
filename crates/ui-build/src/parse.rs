//! `.svelte` file → sections (scripts, style) + markup tree.
//!
//! Markup is Svelte 5's: elements, `{expr}`, `{#if}`/`{:else if}`/`{:else}`,
//! `{#if let P = e}`, `{#each e as item, i (key)}…{:else}…{/each}`,
//! `{@const}`, `{@render}`, `<!-- comments -->`. Expressions are Rust: `{…}`
//! is matched with Rust's strings, chars and nested brackets in mind.

use crate::Error;

/// A piece of source with its byte offset in the file (for errors).
#[derive(Clone, Debug)]
pub struct Src {
    pub code: String,
    pub at: usize,
}

#[derive(Debug, Default)]
pub struct File {
    pub module: Option<Src>,
    pub instance: Option<Src>,
    /// script attributes (`generics="…"`, `visibility="…"`) of the module/instance scripts
    pub style: Option<Src>,
    pub nodes: Vec<Node>,
}

#[derive(Debug)]
pub enum Node {
    Element(Element),
    Text(String),
    Expr(Src),
    If { branches: Vec<(Src, Vec<Node>)>, otherwise: Option<Vec<Node>> },
    Each { iter: Src, pattern: Src, index: Option<String>, key: Option<Src>, body: Vec<Node>, otherwise: Option<Vec<Node>> },
    Const(Src),
    Render(Src),
    /// `{#snippet name(params)}…{/snippet}`
    Snippet { name: String, params: Src, body: Vec<Node> },
    /// `{#key expr}…{/key}`
    Key { expr: Src, body: Vec<Node> },
    /// `{#await f}pending{:then v}…{:catch e}…{/await}`
    Await { future: Src, pending: Vec<Node>, then: Option<(Src, Vec<Node>)>, catch: Option<(Src, Vec<Node>)> },
}

#[derive(Debug)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<Attr>,
    pub children: Vec<Node>,
    pub at: usize,
}

#[derive(Debug)]
pub struct Attr {
    pub name: String,
    pub value: AttrValue,
    pub at: usize,
}

#[derive(Debug)]
pub enum AttrValue {
    /// `disabled`
    None,
    /// `class="a b"`
    Static(String),
    /// `x={expr}` or `{x}`
    Expr(Src),
    /// `class="row {extra}"`
    Interp(Vec<Part>),
}

#[derive(Debug)]
pub enum Part {
    Str(String),
    Expr(Src),
}

/// Elements that never have children (`<input>` may be written without `/>`).
const VOID: &[&str] = &["input", "img"];

struct P<'a> {
    s: &'a str,
    i: usize,
}

pub fn parse(s: &str) -> Result<File, Error> {
    let mut p = P { s, i: 0 };
    let mut f = File::default();
    let mut nodes = vec![];
    loop {
        p.skip_ws_comments();
        if p.eof() {
            break;
        }
        if p.starts_with("<script") {
            let (attrs, body) = p.raw_element("script")?;
            if !attrs.contains("lang=\"rust\"") {
                return Err(p.err_at(body.at, "scripts must be `<script lang=\"rust\">`"));
            }
            let slot = if attrs.split_whitespace().any(|a| a == "module" || a.starts_with("module=")) { &mut f.module } else { &mut f.instance };
            if slot.is_some() {
                return Err(p.err_at(body.at, "duplicate <script>"));
            }
            *slot = Some(body);
        } else if p.starts_with("<style") {
            let (_, body) = p.raw_element("style")?;
            if f.style.is_some() {
                return Err(p.err_at(body.at, "duplicate <style>"));
            }
            f.style = Some(body);
        } else {
            let mut more = p.nodes(None)?;
            nodes.append(&mut more);
        }
    }
    f.nodes = nodes;
    Ok(f)
}

impl P<'_> {
    fn eof(&self) -> bool {
        self.i >= self.s.len()
    }
    fn rest(&self) -> &str {
        &self.s[self.i..]
    }
    fn starts_with(&self, t: &str) -> bool {
        self.rest().starts_with(t)
    }
    fn err_at(&self, at: usize, msg: impl Into<String>) -> Error {
        Error::at(self.s, at, msg)
    }
    fn err(&self, msg: impl Into<String>) -> Error {
        self.err_at(self.i, msg)
    }
    fn skip_ws(&mut self) {
        while let Some(c) = self.rest().chars().next() {
            if !c.is_whitespace() {
                break;
            }
            self.i += c.len_utf8();
        }
    }
    fn skip_ws_comments(&mut self) {
        loop {
            self.skip_ws();
            if self.starts_with("<!--") {
                match self.rest().find("-->") {
                    Some(e) => self.i += e + 3,
                    None => self.i = self.s.len(),
                }
            } else {
                return;
            }
        }
    }
    fn expect(&mut self, t: &str) -> Result<(), Error> {
        if self.starts_with(t) {
            self.i += t.len();
            Ok(())
        } else {
            Err(self.err(format!("expected `{t}`")))
        }
    }

    /// `<tag attrs>raw</tag>` → (attrs, raw body)
    fn raw_element(&mut self, tag: &str) -> Result<(String, Src), Error> {
        let start = self.i;
        let open_end = self.rest().find('>').ok_or_else(|| self.err(format!("unclosed <{tag}")))? + self.i;
        let attrs = self.s[start + 1 + tag.len()..open_end].to_string();
        let body_at = open_end + 1;
        let close = format!("</{tag}>");
        let end = self.s[body_at..].find(&close).ok_or_else(|| self.err_at(start, format!("missing {close}")))? + body_at;
        self.i = end + close.len();
        Ok((attrs, Src { code: self.s[body_at..end].to_string(), at: body_at }))
    }

    /// Nodes until `</close>` (consumed), a `{:…}`/`{/…}` block tag (not
    /// consumed), or the end / a top-level `<script>`/`<style>`.
    fn nodes(&mut self, close: Option<&str>) -> Result<Vec<Node>, Error> {
        let mut out = vec![];
        loop {
            if self.eof() {
                if let Some(c) = close {
                    return Err(self.err(format!("missing </{c}>")));
                }
                return Ok(out);
            }
            if self.starts_with("<!--") {
                self.skip_ws_comments();
                continue;
            }
            if self.starts_with("</") {
                let Some(c) = close else { return Err(self.err("unexpected closing tag")) };
                let at = self.i;
                self.i += 2;
                let name = self.name();
                self.skip_ws();
                self.expect(">")?;
                if name != c {
                    return Err(self.err_at(at, format!("expected </{c}>, found </{name}>")));
                }
                return Ok(out);
            }
            if close.is_none() && (self.starts_with("<script") || self.starts_with("<style")) {
                return Ok(out);
            }
            if self.starts_with("{:") || self.starts_with("{/") {
                return Ok(out);
            }
            if self.starts_with("<") {
                out.push(Node::Element(self.element()?));
            } else if self.starts_with("{") {
                out.push(self.mustache()?);
            } else {
                let start = self.i;
                while !self.eof() && !self.starts_with("<") && !self.starts_with("{") {
                    self.i += self.rest().chars().next().unwrap().len_utf8();
                }
                out.push(Node::Text(self.s[start..self.i].to_string()));
            }
        }
    }

    fn name(&mut self) -> String {
        let start = self.i;
        while let Some(c) = self.rest().chars().next() {
            if c.is_alphanumeric() || matches!(c, '_' | '-' | ':' | '.' | '|') {
                self.i += c.len_utf8();
            } else {
                break;
            }
        }
        self.s[start..self.i].to_string()
    }

    fn element(&mut self) -> Result<Element, Error> {
        let at = self.i;
        self.expect("<")?;
        let name = self.name();
        if name.is_empty() {
            return Err(self.err("expected a tag name"));
        }
        let mut attrs = vec![];
        loop {
            self.skip_ws();
            if self.starts_with("/>") {
                self.i += 2;
                return Ok(Element { name, attrs, children: vec![], at });
            }
            if self.starts_with(">") {
                self.i += 1;
                break;
            }
            if self.eof() {
                return Err(self.err_at(at, format!("unclosed <{name}")));
            }
            attrs.push(self.attr()?);
        }
        let children = if VOID.contains(&name.as_str()) { vec![] } else { self.nodes(Some(&name))? };
        Ok(Element { name, attrs, children, at })
    }

    fn attr(&mut self) -> Result<Attr, Error> {
        let at = self.i;
        if self.starts_with("{") {
            // `{name}` shorthand
            let e = self.braced()?;
            let n = e.code.trim().to_string();
            if let Some(r) = n.strip_prefix("...") {
                let off = e.code.find("...").unwrap() + 3;
                return Ok(Attr { name: "...".into(), value: AttrValue::Expr(Src { code: r.trim().to_string(), at: e.at + off }), at });
            }
            if !is_ident(&n) {
                return Err(self.err_at(at, "shorthand attributes must be a name: `{name}`"));
            }
            return Ok(Attr { name: n, value: AttrValue::Expr(e), at });
        }
        let name = self.name();
        if name.is_empty() {
            return Err(self.err("expected an attribute"));
        }
        self.skip_ws();
        if !self.starts_with("=") {
            return Ok(Attr { name, value: AttrValue::None, at });
        }
        self.i += 1;
        self.skip_ws();
        let value = if self.starts_with("{") {
            AttrValue::Expr(self.braced()?)
        } else if self.starts_with("\"") || self.starts_with("'") {
            let q = self.rest().chars().next().unwrap();
            self.i += 1;
            let mut parts = vec![];
            let mut lit = String::new();
            loop {
                if self.eof() {
                    return Err(self.err_at(at, "unclosed attribute value"));
                }
                let c = self.rest().chars().next().unwrap();
                if c == q {
                    self.i += 1;
                    break;
                }
                if c == '{' {
                    if !lit.is_empty() {
                        parts.push(Part::Str(std::mem::take(&mut lit)));
                    }
                    parts.push(Part::Expr(self.braced()?));
                } else {
                    lit.push(c);
                    self.i += c.len_utf8();
                }
            }
            if !lit.is_empty() {
                parts.push(Part::Str(lit));
            }
            match parts.as_slice() {
                [] => AttrValue::Static(String::new()),
                [Part::Str(s)] => AttrValue::Static(s.clone()),
                _ => AttrValue::Interp(parts),
            }
        } else {
            let start = self.i;
            while let Some(c) = self.rest().chars().next() {
                if c.is_whitespace() || c == '>' || self.starts_with("/>") {
                    break;
                }
                self.i += c.len_utf8();
            }
            AttrValue::Static(self.s[start..self.i].to_string())
        };
        Ok(Attr { name, value, at })
    }

    /// The next tag must be `{close}` (e.g. `/key`).
    fn close_tag(&mut self, open_at: usize, close: &str) -> Result<(), Error> {
        let tag_at = self.i;
        let tag = self.braced().map_err(|_| self.err_at(open_at, format!("missing {{{close}}}")))?;
        if tag.code.trim() != close {
            return Err(self.err_at(tag_at, format!("expected {{{close}}}, found `{{{}}}`", tag.code.trim())));
        }
        Ok(())
    }

    /// `{ … }` (Rust-aware) → the inside.
    fn braced(&mut self) -> Result<Src, Error> {
        let open = self.i;
        let end = match_brace(self.s, open).ok_or_else(|| self.err_at(open, "unclosed `{`"))?;
        self.i = end + 1;
        Ok(Src { code: self.s[open + 1..end].to_string(), at: open + 1 })
    }

    fn mustache(&mut self) -> Result<Node, Error> {
        let at = self.i;
        let inner = self.braced()?;
        let t = inner.code.trim_start();
        let lead = inner.code.len() - t.len();
        // the text after a block keyword, trimmed, with `at` on its first char
        let sub = |skip: usize| {
            let raw = &inner.code[lead + skip..];
            let ws = raw.len() - raw.trim_start().len();
            Src { code: raw.trim().to_string(), at: inner.at + lead + skip + ws }
        };
        if let Some(r) = t.strip_prefix("#if") {
            let _ = r;
            let mut branches = vec![(sub(3), self.nodes(None)?)];
            let mut otherwise = None;
            loop {
                let tag_at = self.i;
                let tag = self.braced().map_err(|_| self.err_at(at, "missing {/if}"))?;
                let tt = tag.code.trim();
                if tt == "/if" {
                    break;
                } else if let Some(c) = tt.strip_prefix(":else if") {
                    let off = tag.code.find(":else if").unwrap() + 8;
                    let _ = c;
                    // `at` on the condition's first char, after the space
                    let ws = tag.code[off..].len() - tag.code[off..].trim_start().len();
                    branches.push((Src { code: tag.code[off..].trim().to_string(), at: tag.at + off + ws }, self.nodes(None)?));
                } else if tt == ":else" {
                    otherwise = Some(self.nodes(None)?);
                } else {
                    return Err(self.err_at(tag_at, format!("unexpected `{{{tt}}}` in {{#if}}")));
                }
            }
            return Ok(Node::If { branches, otherwise });
        }
        if t.starts_with("#each") {
            let head = sub(5);
            let (iter, pattern, index, key) = split_each(&head).map_err(|m| self.err_at(head.at, m))?;
            let body = self.nodes(None)?;
            let mut otherwise = None;
            loop {
                let tag_at = self.i;
                let tag = self.braced().map_err(|_| self.err_at(at, "missing {/each}"))?;
                match tag.code.trim() {
                    "/each" => break,
                    ":else" => otherwise = Some(self.nodes(None)?),
                    other => return Err(self.err_at(tag_at, format!("unexpected `{{{other}}}` in {{#each}}"))),
                }
            }
            return Ok(Node::Each { iter, pattern, index, key, body, otherwise });
        }
        if t.starts_with("#snippet") {
            let head = sub(8);
            let open = head.code.find('(').ok_or_else(|| self.err_at(head.at, "expected `{#snippet name(params)}`"))?;
            let name = head.code[..open].trim().to_string();
            if !is_ident(&name) || !head.code.ends_with(')') {
                return Err(self.err_at(head.at, "expected `{#snippet name(params)}`"));
            }
            let params = Src { code: head.code[open + 1..head.code.len() - 1].to_string(), at: head.at + open + 1 };
            let body = self.nodes(None)?;
            self.close_tag(at, "/snippet")?;
            return Ok(Node::Snippet { name, params, body });
        }
        if t.starts_with("#key") {
            let expr = sub(4);
            let body = self.nodes(None)?;
            self.close_tag(at, "/key")?;
            return Ok(Node::Key { expr, body });
        }
        if t.starts_with("#await") {
            let head = sub(6);
            // `{#await f then v}` shorthand: no pending content
            let (future, mut then) = match find_word(&head.code, "then") {
                Some(k) => {
                    let pat = head.code[k + 4..].trim();
                    let pat_at = head.at + k + 4 + (head.code[k + 4..].len() - head.code[k + 4..].trim_start().len());
                    (Src { code: head.code[..k].trim().to_string(), at: head.at }, Some((Src { code: pat.to_string(), at: pat_at }, vec![])))
                }
                None => (head, None),
            };
            let first = self.nodes(None)?;
            let mut pending = vec![];
            match &mut then {
                Some((_, body)) => *body = first,
                None => pending = first,
            }
            let mut catch = None;
            loop {
                let tag_at = self.i;
                let tag = self.braced().map_err(|_| self.err_at(at, "missing {/await}"))?;
                let tt = tag.code.trim_start();
                let lead = tag.code.len() - tt.len();
                if tt.trim() == "/await" {
                    break;
                } else if let Some(r) = tt.strip_prefix(":then") {
                    then = Some((Src { code: r.trim().to_string(), at: tag.at + lead + 5 }, self.nodes(None)?));
                } else if let Some(r) = tt.strip_prefix(":catch") {
                    catch = Some((Src { code: r.trim().to_string(), at: tag.at + lead + 6 }, self.nodes(None)?));
                } else {
                    return Err(self.err_at(tag_at, format!("unexpected `{{{}}}` in {{#await}}", tt.trim())));
                }
            }
            return Ok(Node::Await { future, pending, then, catch });
        }
        if t.starts_with("@const") {
            return Ok(Node::Const(sub(6)));
        }
        if t.starts_with("@render") {
            return Ok(Node::Render(sub(7)));
        }
        if t.starts_with("@debug") {
            return Ok(Node::Text(String::new()));
        }
        if t.starts_with('#') || t.starts_with('@') {
            let word: String = t.chars().take_while(|c| !c.is_whitespace()).collect();
            return Err(self.err_at(at, format!("`{{{word}}}` isn't supported yet")));
        }
        Ok(Node::Expr(inner))
    }
}

/// Byte offset of `word` as a whole word at top level (not in brackets).
fn find_word(s: &str, word: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut d = 0;
    for i in 0..b.len() {
        match b[i] {
            b'(' | b'[' | b'{' => d += 1,
            b')' | b']' | b'}' => d -= 1,
            _ if d == 0 && s[i..].starts_with(word) => {
                let before = i == 0 || !is_ident_byte(b[i - 1]);
                let after = b.get(i + word.len()).is_none_or(|c| !is_ident_byte(*c));
                if before && after && i > 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn is_ident(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(f) if f.is_alphabetic() || f == '_') && c.all(|c| c.is_alphanumeric() || c == '_')
}

/// Index of the `}` matching the `{` at `open`, skipping Rust strings, raw
/// strings, char literals and nested brackets.
pub fn match_brace(s: &str, open: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut depth = 0i32;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            b'{' | b'(' | b'[' => depth += 1,
            b'}' | b')' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return (b[i] == b'}').then_some(i);
                }
            }
            b'"' => i = skip_string(b, i)?,
            b'r' if (b.get(i + 1) == Some(&b'"') || b.get(i + 1) == Some(&b'#')) && (i == 0 || !is_ident_byte(b[i - 1])) => {
                if let Some(e) = skip_raw_string(b, i) {
                    i = e;
                }
            }
            b'\'' => i = skip_char(b, i),
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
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

fn is_ident_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// `"…"` at `i` → index of the closing quote.
fn skip_string(b: &[u8], mut i: usize) -> Option<usize> {
    i += 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return Some(i),
            _ => i += 1,
        }
    }
    None
}

/// `r"…"` / `r#"…"#` at `i` → index of the last char.
fn skip_raw_string(b: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 1;
    let mut hashes = 0;
    while b.get(j) == Some(&b'#') {
        hashes += 1;
        j += 1;
    }
    if b.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    while j < b.len() {
        if b[j] == b'"' && (0..hashes).all(|k| b.get(j + 1 + k) == Some(&b'#')) {
            return Some(j + hashes);
        }
        j += 1;
    }
    None
}

/// `'x'`, `'\n'`, `'\u{..}'` → index of the closing quote; a lifetime or
/// label (`'a`) → `i` unchanged.
fn skip_char(b: &[u8], i: usize) -> usize {
    if b.get(i + 1) == Some(&b'\\') {
        let mut j = i + 2;
        while j < b.len() && j < i + 12 {
            if b[j] == b'\'' {
                return j;
            }
            j += 1;
        }
        return i;
    }
    // one (possibly multi-byte) char then a quote
    let rest = std::str::from_utf8(&b[i + 1..]).ok();
    if let Some(r) = rest {
        let mut cs = r.char_indices();
        if let Some((_, c)) = cs.next() {
            let after = i + 1 + c.len_utf8();
            if b.get(after) == Some(&b'\'') {
                return after;
            }
        }
    }
    i
}

/// Split at top-level occurrences of `sep` (outside brackets/strings).
pub fn split_top(s: &str, sep: char) -> Vec<(usize, &str)> {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut depth = 0;
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'{' | b'(' | b'[' => depth += 1,
            b'}' | b')' | b']' => depth -= 1,
            b'<' if sep == ',' && i > 0 && is_ident_byte(b[i - 1]) => depth += 1,
            b'>' if sep == ',' && depth > 0 && i > 0 && b[i - 1] != b'=' && b[i - 1] != b'-' => depth -= 1,
            b'"' => i = skip_string(b, i).unwrap_or(b.len()),
            b'\'' => i = skip_char(b, i),
            c if depth == 0 && c == sep as u8 => {
                out.push((start, &s[start..i]));
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push((start, &s[start..]));
    out
}

/// `items as item, i (key)` → parts.
#[allow(clippy::type_complexity)]
fn split_each(head: &Src) -> Result<(Src, Src, Option<String>, Option<Src>), String> {
    let s = &head.code;
    // top-level ` as `
    let b = s.as_bytes();
    let mut depth = 0;
    let mut as_at = None;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'{' | b'(' | b'[' => depth += 1,
            b'}' | b')' | b']' => depth -= 1,
            b'"' => i = skip_string(b, i).unwrap_or(b.len()),
            b' ' | b'\t' | b'\n' if depth == 0 && s[i..].len() > 4 && s[i + 1..].starts_with("as") && s.as_bytes().get(i + 3).is_some_and(|c| c.is_ascii_whitespace()) => {
                as_at = Some(i);
                break;
            }
            _ => {}
        }
        i += 1;
    }
    let as_at = as_at.ok_or("expected `{#each items as item}`")?;
    let iter = Src { code: s[..as_at].trim().to_string(), at: head.at };
    let rest_at = as_at + 4;
    let mut rest = s[rest_at..].trim_end().to_string();
    let rest_lead = s[rest_at..].len() - s[rest_at..].trim_start().len();
    rest = rest.trim_start().to_string();
    let rest_abs = head.at + rest_at + rest_lead;
    // trailing `(key)`: a parenthesised group with something before it
    let mut key = None;
    if rest.ends_with(')') {
        let rb = rest.as_bytes();
        let mut d = 0;
        let mut j = rb.len();
        while j > 0 {
            j -= 1;
            match rb[j] {
                b')' | b']' | b'}' => d += 1,
                b'(' | b'[' | b'{' => {
                    d -= 1;
                    if d == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
        let before = rest[..j].trim_end();
        if !before.is_empty() {
            key = Some(Src { code: rest[j + 1..rest.len() - 1].trim().to_string(), at: rest_abs + j + 1 });
            rest = before.to_string();
        }
    }
    let parts = split_top(&rest, ',');
    let (pattern, index) = match parts.as_slice() {
        [(_, p)] => (p.trim().to_string(), None),
        [(_, p), (_, idx)] => {
            let idx = idx.trim();
            if !is_ident(idx) {
                return Err(format!("the index in `{{#each}}` must be a name, found `{idx}`"));
            }
            (p.trim().to_string(), Some(idx.to_string()))
        }
        _ => return Err("expected `{#each items as item, index (key)}`".into()),
    };
    Ok((iter, Src { code: pattern, at: rest_abs }, index, key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn braces_skip_rust_literals() {
        let s = r#"{ "}" + '}' + r"}" + x.map(|a| { a }) }"#;
        assert_eq!(match_brace(s, 0), Some(s.len() - 1));
        let s = "{ f::<'a>(x) }";
        assert_eq!(match_brace(s, 0), Some(s.len() - 1));
    }

    #[test]
    fn sections_and_markup() {
        let f = parse(
            r#"<script lang="rust" module>use x::Y;</script>
<script lang="rust">let mut n = $state(0);</script>
<div class="a {b}" id=main onclick={|_| n += 1}>Hi {n}!<input bind:value={name} /></div>
<style>.a { color: red; }</style>"#,
        )
        .unwrap();
        assert!(f.module.unwrap().code.contains("use x::Y"));
        assert!(f.instance.unwrap().code.contains("$state"));
        assert!(f.style.unwrap().code.contains(".a"));
        let Node::Element(d) = &f.nodes[0] else { panic!() };
        assert_eq!(d.name, "div");
        assert!(matches!(d.attrs[0].value, AttrValue::Interp(_)));
        assert!(matches!(&d.attrs[1].value, AttrValue::Static(s) if s == "main"));
        assert_eq!(d.children.len(), 4);
    }

    #[test]
    fn blocks() {
        let f = parse("{#if a}A{:else if let Some(x) = b}B{:else}C{/if}{#each items as (k, v), i (k)}<div/>{:else}none{/each}").unwrap();
        let Node::If { branches, otherwise } = &f.nodes[0] else { panic!() };
        assert_eq!(branches.len(), 2);
        assert_eq!(branches[1].0.code, "let Some(x) = b");
        assert!(otherwise.is_some());
        let Node::Each { iter, pattern, index, key, otherwise, .. } = &f.nodes[1] else { panic!() };
        assert_eq!((iter.code.as_str(), pattern.code.as_str(), index.as_deref(), key.as_ref().map(|k| k.code.as_str())), ("items", "(k, v)", Some("i"), Some("k")));
        assert!(otherwise.is_some());
    }

    #[test]
    fn snippet_key_await_spread() {
        let f = parse("{#snippet row(n: u32)}<div>{n}</div>{/snippet}{#key k}x{/key}{#await load()}wait{:then v}{v}{:catch e}{e}{/await}{#await f then v}{v}{/await}<div {...rest} />").unwrap();
        assert!(matches!(&f.nodes[0], Node::Snippet { name, params, .. } if name == "row" && params.code == "n: u32"));
        assert!(matches!(&f.nodes[1], Node::Key { expr, .. } if expr.code == "k"));
        let Node::Await { future, pending, then, catch } = &f.nodes[2] else { panic!() };
        assert_eq!(future.code, "load()");
        assert_eq!(pending.len(), 1);
        assert_eq!(then.as_ref().unwrap().0.code, "v");
        assert_eq!(catch.as_ref().unwrap().0.code, "e");
        let Node::Await { future, pending, then, .. } = &f.nodes[3] else { panic!() };
        assert_eq!((future.code.as_str(), pending.len(), then.as_ref().unwrap().0.code.as_str()), ("f", 0, "v"));
        let Node::Element(d) = &f.nodes[4] else { panic!() };
        assert!(matches!(&d.attrs[0], Attr { name, value: AttrValue::Expr(e), .. } if name == "..." && e.code == "rest"));
    }

    #[test]
    fn block_heads_point_at_their_text() {
        // regression: positions were one char early (the space after the keyword)
        let src = "{#if a}x{:else if b == 1}y{/if}{#each items as it}z{/each}";
        let f = parse(src).unwrap();
        let Node::If { branches, .. } = &f.nodes[0] else { panic!() };
        for (cond, _) in branches {
            assert_eq!(&src[cond.at..cond.at + cond.code.len()], cond.code);
        }
        let Node::Each { iter, pattern, .. } = &f.nodes[1] else { panic!() };
        assert_eq!(&src[iter.at..iter.at + iter.code.len()], iter.code);
        assert_eq!(&src[pattern.at..pattern.at + pattern.code.len()], pattern.code);
    }

    #[test]
    fn errors_have_positions() {
        let e = parse("<div>\n  <span></div>").unwrap_err();
        assert_eq!((e.line, e.col), (2, 9), "{e}");
    }
}
