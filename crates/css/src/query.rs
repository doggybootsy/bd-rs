//! Selector queries over an [`OwnedTree`]: count matches, and build the
//! shortest selector that matches exactly one node ("Copy selector").

use crate::owned::OwnedTree;
use crate::selector::{BdImpl, SelParser, SelectorList};
use crate::tree::{El, ElementState};
use selectors::context::{MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags, QuirksMode, SelectorCaches};
use selectors::matching::matches_selector_list;

pub fn parse(selector: &str) -> Result<SelectorList, String> {
    let mut p = cssparser::Parser::new(selector);
    let list = SelectorList::parse(&SelParser, &mut p, selectors::parser::ParseRelative::No)
        .map_err(|e| format!("invalid selector: {:?}", e.kind))?;
    if !p.is_exhausted() {
        return Err("invalid selector: unexpected trailing input".into());
    }
    Ok(list)
}

/// Indices of every node matching `sel`, in tree order.
pub fn query_all(tree: &OwnedTree, sel: &SelectorList) -> Vec<usize> {
    let mut caches = SelectorCaches::default();
    let mut ctx: MatchingContext<BdImpl> = MatchingContext::new(
        MatchingMode::Normal,
        None,
        &mut caches,
        QuirksMode::NoQuirks,
        NeedsSelectorFlags::No,
        MatchingForInvalidation::No,
    );
    (0..tree.len()).filter(|&i| matches_selector_list(sel, El(tree.node(i)), &mut ctx)).collect()
}

pub fn count(tree: &OwnedTree, selector: &str) -> Result<usize, String> {
    Ok(query_all(tree, &parse(selector)?).len())
}

fn quote(v: &str) -> String {
    let mut s = String::new();
    let _ = cssparser::serialize_string(v, &mut s);
    s
}

fn ident(v: &str) -> String {
    let mut s = String::new();
    let _ = cssparser::serialize_identifier(v, &mut s);
    s
}

const LABEL_MAX: usize = 48;

/// The node's own compound selector: `tag#id.class[role=…][aria-label="…"]:state`.
pub fn compound(tree: &OwnedTree, i: usize) -> String {
    let n = &tree.nodes[i];
    let mut s = n.tag.clone();
    if let Some(id) = &n.id {
        s += &format!("#{}", ident(id));
    }
    for c in n.classes.iter().take(2) {
        s += &format!(".{}", ident(c));
    }
    if let Some(r) = n.attr("role") {
        s += &format!("[role={}]", ident(r));
    }
    // the element's text: aria-label, else title (Phoenix puts button text in title)
    if let Some((attr, l)) = n.attr("aria-label").map(|l| ("aria-label", l)).or_else(|| n.attr("title").map(|t| ("title", t))) {
        if l.chars().count() <= LABEL_MAX {
            s += &format!("[{attr}={}]", quote(l));
        } else {
            let head: String = l.chars().take(LABEL_MAX).collect();
            s += &format!("[{attr}^={}]", quote(&head));
        }
    }
    let st = ElementState(n.state);
    for (bit, name) in [(ElementState::SELECTED, ":selected"), (ElementState::EXPANDED, ":expanded"), (ElementState::CHECKED, ":checked"), (ElementState::DISABLED, ":disabled")] {
        if st.has(bit) {
            s += name;
        }
    }
    s
}

/// Shortest readable selector matching only node `i`, verified against the
/// tree. Returns the selector and how many nodes it matches (1 = unique).
pub fn unique_selector(tree: &OwnedTree, i: usize) -> (String, usize) {
    let mut parts = vec![compound(tree, i)];
    let mut cur = i;
    loop {
        let sel = parts.iter().rev().cloned().collect::<Vec<_>>().join(" > ");
        let n = count(tree, &sel).unwrap_or(usize::MAX);
        if n == 1 {
            return (sel, 1);
        }
        match tree.nodes[cur].parent() {
            Some(p) => {
                parts.push(compound(tree, p));
                cur = p;
            }
            None => break,
        }
    }
    // still ambiguous: pin each step with :nth-child, innermost first
    let mut idx: Vec<usize> = vec![];
    let mut c = i;
    while let Some(p) = tree.nodes[c].parent() {
        idx.push(tree.nodes[p].children().iter().position(|&x| x == c).unwrap() + 1);
        c = p;
    }
    for k in 0..parts.len() {
        if let Some(pos) = idx.get(k) {
            parts[k] += &format!(":nth-child({pos})");
        }
        let sel = parts.iter().rev().cloned().collect::<Vec<_>>().join(" > ");
        let n = count(tree, &sel).unwrap_or(usize::MAX);
        if n == 1 {
            return (sel, 1);
        }
    }
    let sel = parts.iter().rev().cloned().collect::<Vec<_>>().join(" > ");
    let n = count(tree, &sel).unwrap_or(0);
    (sel, n)
}
