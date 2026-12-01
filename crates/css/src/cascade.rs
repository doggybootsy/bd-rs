//! The style engine: sheets → compiled rules → per-node computed styles.

use crate::media::MediaContext;
use crate::properties::{Global, PropertyId, Value, longhands, parse_declaration_str};
use crate::selector::{BdImpl, Selector};
use crate::stylesheet::{CssError, DeclValue, Declaration, Renames, Rule, Stylesheet};
use crate::tree::{El, StyleNode};
use crate::values::{Length, LengthCtx};
use crate::var::{resolve_customs, substitute};
use cssparser::ToCss;
use selectors::context::{MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags, QuirksMode, SelectorCaches};
use selectors::matching::matches_selector;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Where a stylesheet comes from, lowest priority first (user decision,
/// 2026-11-29): node styles < compat < plugins < themes < Custom CSS <
/// inspector.
///
/// `!important` lifts a declaration above every normal declaration, and
/// among `!important` declarations the higher origin still wins (no
/// spec-style inversion): an `!important` only loses to an `!important` from
/// an origin above it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Origin {
    /// Phoenix's own node styles expressed as CSS.
    Base,
    /// BD compat sheet (Discord variable mapping); anything can override it.
    Compat,
    Plugin,
    Theme,
    Custom,
    /// Temporary live edits from the inspector.
    Inspector,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SheetId(pub u64);

struct Sheet {
    id: SheetId,
    origin: Origin,
    name: String,
    css: String,
    parsed: Stylesheet,
    enabled: bool,
}

#[derive(Clone)]
struct CompiledRule {
    selector: Selector,
    selector_text: String,
    specificity: u32,
    decls: Arc<Vec<Declaration>>,
    origin: Origin,
    sheet: SheetId,
    /// cascade layer rank; unlayered = u32::MAX
    layer: u32,
    order: u32,
    /// enclosing @media conditions, all must match (evaluated per window)
    media: Arc<Vec<crate::media::MediaList>>,
}

/// One matched rule, for tooling (inspector Styles pane).
#[derive(Clone, Debug)]
pub struct MatchedRule {
    pub selector: String,
    pub specificity: (u32, u32, u32),
    pub origin: Origin,
    pub sheet: String,
    pub layer: Option<String>,
    pub decls: Vec<Declaration>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ComputedStyle {
    pub props: BTreeMap<PropertyId, Value>,
    pub custom: Arc<BTreeMap<String, String>>,
    /// Computed `font-size` in px (for `em`).
    pub font_size: f32,
}

impl ComputedStyle {
    pub fn get(&self, p: PropertyId) -> Option<&Value> {
        self.props.get(&p)
    }
    pub fn is_empty(&self) -> bool {
        self.props.is_empty() && self.custom.is_empty()
    }
}

pub struct StyleEngine {
    sheets: Vec<Sheet>,
    next_id: u64,
    renames: Renames,
    media: MediaContext,
    rules: Vec<CompiledRule>,
    layer_names: Vec<String>,
    pub root_font_size: f32,
}

impl Default for StyleEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl StyleEngine {
    pub fn new() -> Self {
        StyleEngine {
            sheets: vec![],
            next_id: 1,
            renames: Renames::new(),
            media: MediaContext::default(),
            rules: vec![],
            layer_names: vec![],
            root_font_size: 16.0,
        }
    }

    /// Install the rename table for the running Phoenix build (re-parses all
    /// sheets, so old theme selectors keep matching renamed components).
    pub fn set_renames(&mut self, renames: Renames) {
        self.renames = renames;
        for s in &mut self.sheets {
            s.parsed = Stylesheet::parse(&s.css, &self.renames);
        }
        self.rebuild();
    }

    pub fn add_sheet(&mut self, origin: Origin, name: &str, css: &str) -> (SheetId, Vec<CssError>) {
        let id = SheetId(self.next_id);
        self.next_id += 1;
        let parsed = Stylesheet::parse(css, &self.renames);
        let errors = parsed.errors.clone();
        self.sheets.push(Sheet { id, origin, name: name.to_owned(), css: css.to_owned(), parsed, enabled: true });
        self.rebuild();
        (id, errors)
    }

    pub fn replace_sheet(&mut self, id: SheetId, css: &str) -> Option<Vec<CssError>> {
        let s = self.sheets.iter_mut().find(|s| s.id == id)?;
        s.css = css.to_owned();
        s.parsed = Stylesheet::parse(css, &self.renames);
        let errs = s.parsed.errors.clone();
        self.rebuild();
        Some(errs)
    }

    pub fn remove_sheet(&mut self, id: SheetId) -> bool {
        let n = self.sheets.len();
        self.sheets.retain(|s| s.id != id);
        self.rebuild();
        n != self.sheets.len()
    }

    pub fn set_enabled(&mut self, id: SheetId, enabled: bool) {
        if let Some(s) = self.sheets.iter_mut().find(|s| s.id == id) {
            s.enabled = enabled;
        }
        self.rebuild();
    }

    /// Default media context, used by [`StyleEngine::compute`]. Per-window
    /// callers use [`StyleEngine::compute_in`] instead.
    pub fn set_media(&mut self, m: MediaContext) {
        self.media = m;
    }

    pub fn warnings(&self, id: SheetId) -> Vec<CssError> {
        self.sheets.iter().find(|s| s.id == id).map(|s| s.parsed.warnings.clone()).unwrap_or_default()
    }

    /// Flatten all enabled sheets into an ordered rule list (respecting
    /// @media/@supports/@layer).
    fn rebuild(&mut self) {
        self.rules.clear();
        self.layer_names.clear();
        let mut order = 0u32;
        // cascade order: origin, then insertion order within origin
        let mut idx: Vec<usize> = (0..self.sheets.len()).filter(|&i| self.sheets[i].enabled).collect();
        idx.sort_by_key(|&i| self.sheets[i].origin);
        for i in idx {
            let s = &self.sheets[i];
            let (origin, id) = (s.origin, s.id);
            let rules = s.parsed.rules.clone();
            let prefix = format!("{}:", id.0);
            self.flatten(&rules, origin, id, None, &prefix, &mut order);
        }
    }

    fn layer_rank(&mut self, full: &str) -> u32 {
        if let Some(i) = self.layer_names.iter().position(|n| n == full) {
            return i as u32;
        }
        self.layer_names.push(full.to_owned());
        (self.layer_names.len() - 1) as u32
    }

    fn flatten(&mut self, rules: &[Rule], origin: Origin, sheet: SheetId, layer: Option<&str>, prefix: &str, order: &mut u32) {
        self.flatten_in(rules, origin, sheet, layer, prefix, order, &Arc::new(vec![]));
    }

    #[allow(clippy::too_many_arguments)]
    fn flatten_in(
        &mut self,
        rules: &[Rule],
        origin: Origin,
        sheet: SheetId,
        layer: Option<&str>,
        prefix: &str,
        order: &mut u32,
        media: &Arc<Vec<crate::media::MediaList>>,
    ) {
        for r in rules {
            match r {
                Rule::Style(sr) => {
                    let layer_rank = match layer {
                        Some(l) => self.layer_rank(&format!("{prefix}{l}")),
                        None => u32::MAX,
                    };
                    let decls = Arc::new(sr.decls.clone());
                    for sel in sr.selectors.slice() {
                        let mut text = String::new();
                        let _ = sel.to_css(&mut text);
                        self.rules.push(CompiledRule {
                            selector: sel.clone(),
                            selector_text: text,
                            specificity: sel.specificity(),
                            decls: decls.clone(),
                            origin,
                            sheet,
                            layer: layer_rank,
                            order: *order,
                            media: media.clone(),
                        });
                    }
                    *order += 1;
                }
                Rule::Media(m, inner) => {
                    let mut stack = media.as_ref().clone();
                    stack.push(m.clone());
                    self.flatten_in(inner, origin, sheet, layer, prefix, order, &Arc::new(stack));
                }
                Rule::Supports(ok, inner) => {
                    if *ok {
                        self.flatten_in(inner, origin, sheet, layer, prefix, order, media);
                    }
                }
                Rule::Layer(name, inner) => {
                    let full = match (layer, name) {
                        (Some(p), Some(n)) => format!("{p}.{n}"),
                        (None, Some(n)) => n.clone(),
                        (p, None) => p.unwrap_or("").to_owned(),
                    };
                    self.layer_rank(&format!("{prefix}{full}"));
                    self.flatten_in(inner, origin, sheet, Some(&full), prefix, order, media);
                }
                Rule::LayerOrder(names) => {
                    for n in names {
                        let full = match layer {
                            Some(p) => format!("{p}.{n}"),
                            None => n.clone(),
                        };
                        self.layer_rank(&format!("{prefix}{full}"));
                    }
                }
                Rule::Import(_) | Rule::Ignored(_) => {}
            }
        }
    }

    fn matching<N: StyleNode>(&self, node: N, media: &MediaContext) -> Vec<&CompiledRule> {
        let mut caches = SelectorCaches::default();
        let mut ctx: MatchingContext<BdImpl> = MatchingContext::new(
            MatchingMode::Normal,
            None,
            &mut caches,
            QuirksMode::NoQuirks,
            NeedsSelectorFlags::No,
            MatchingForInvalidation::No,
        );
        self.rules
            .iter()
            .filter(|r| r.media.iter().all(|m| m.matches(media)))
            .filter(|r| matches_selector(&r.selector, 0, None, El(node), &mut ctx))
            .collect()
    }

    /// Matched rules, lowest to highest priority (normal declarations).
    pub fn matched_rules<N: StyleNode>(&self, node: N) -> Vec<MatchedRule> {
        self.matched_rules_in(node, &self.media.clone())
    }

    pub fn matched_rules_in<N: StyleNode>(&self, node: N, media: &MediaContext) -> Vec<MatchedRule> {
        let mut m = self.matching(node, media);
        m.sort_by_key(|r| (r.origin, r.layer, r.specificity, r.order));
        m.into_iter()
            .map(|r| MatchedRule {
                selector: r.selector_text.clone(),
                specificity: ((r.specificity >> 20) & 0x3ff, (r.specificity >> 10) & 0x3ff, r.specificity & 0x3ff),
                origin: r.origin,
                sheet: self.sheets.iter().find(|s| s.id == r.sheet).map(|s| s.name.clone()).unwrap_or_default(),
                layer: (r.layer != u32::MAX)
                    .then(|| self.layer_names.get(r.layer as usize).cloned())
                    .flatten()
                    .map(|l| l.split_once(':').map(|(_, n)| n.to_owned()).unwrap_or(l)),
                decls: r.decls.as_ref().clone(),
            })
            .collect()
    }

    /// Compute the style of `node`, given its parent's computed style, using
    /// the default media context.
    pub fn compute<N: StyleNode>(&self, node: N, parent: Option<&ComputedStyle>) -> ComputedStyle {
        self.compute_in(node, parent, &self.media.clone())
    }

    /// Compute with an explicit media context (the node's window).
    pub fn compute_in<N: StyleNode>(&self, node: N, parent: Option<&ComputedStyle>, media: &MediaContext) -> ComputedStyle {
        let rules = self.matching(node, media);
        // (important, origin, layer', specificity, order, index) — ascending = later wins
        let mut decls: Vec<((bool, Origin, u32, u32, u32, usize), &Declaration)> = vec![];
        for r in &rules {
            for (k, d) in r.decls.iter().enumerate() {
                let layer = if d.important { u32::MAX - r.layer } else { r.layer };
                decls.push(((d.important, r.origin, layer, r.specificity, r.order, k), d));
            }
        }
        decls.sort_by_key(|(k, _)| *k);

        let parent_font = parent.map(|p| p.font_size).unwrap_or(self.root_font_size);

        // custom properties (inherit by default)
        let mut raw_custom: BTreeMap<String, String> = parent.map(|p| p.custom.as_ref().clone()).unwrap_or_default();
        for (_, d) in decls.iter().filter(|(_, d)| d.parsed == DeclValue::Custom) {
            match d.value.trim().to_ascii_lowercase().as_str() {
                "initial" => {
                    raw_custom.remove(&d.name);
                }
                "inherit" | "unset" => match parent.and_then(|p| p.custom.get(&d.name)) {
                    Some(v) => {
                        raw_custom.insert(d.name.clone(), v.clone());
                    }
                    None => {
                        raw_custom.remove(&d.name);
                    }
                },
                _ => {
                    raw_custom.insert(d.name.clone(), d.value.clone());
                }
            }
        }
        let custom = resolve_customs(&raw_custom);

        // properties: inherited ones start from the parent
        let mut props: BTreeMap<PropertyId, Value> = parent
            .map(|p| p.props.iter().filter(|(k, _)| k.inherited()).map(|(k, v)| (*k, v.clone())).collect())
            .unwrap_or_default();
        for (_, d) in &decls {
            let values = match &d.parsed {
                DeclValue::Parsed(v) => v.clone(),
                DeclValue::Pending => match substitute(&d.value, &custom).ok().and_then(|s| parse_declaration_str(&d.name, &s).ok()) {
                    Some(v) => v,
                    // invalid at computed-value time → unset
                    None => longhands(&d.name).unwrap_or_default().into_iter().map(|p| (p, Value::Global(Global::Unset))).collect(),
                },
                DeclValue::Custom | DeclValue::Unsupported(_) => continue,
            };
            for (p, v) in values {
                let from_parent = || parent.and_then(|pp| pp.props.get(&p).cloned());
                match v {
                    Value::Global(Global::Inherit) => match from_parent() {
                        Some(pv) => {
                            props.insert(p, pv);
                        }
                        None => {
                            props.remove(&p);
                        }
                    },
                    Value::Global(Global::Initial) => {
                        props.remove(&p);
                    }
                    Value::Global(Global::Unset) => match (p.inherited(), from_parent()) {
                        (true, Some(pv)) => {
                            props.insert(p, pv);
                        }
                        _ => {
                            props.remove(&p);
                        }
                    },
                    v => {
                        props.insert(p, v);
                    }
                }
            }
        }

        let font_size = match props.get(&PropertyId::FontSize) {
            Some(Value::Length(l)) => {
                let ctx = LengthCtx {
                    font_size: parent_font,
                    root_font_size: self.root_font_size,
                    viewport_w: media.width,
                    viewport_h: media.height,
                };
                let r = match l {
                    Length::Percent(p) => crate::values::Resolved { px: parent_font * p / 100.0, percent: 0.0 },
                    l => l.resolve(&ctx),
                };
                r.px + parent_font * r.percent / 100.0
            }
            _ => parent_font,
        };

        ComputedStyle { props, custom: Arc::new(custom), font_size }
    }

    /// Length context for resolving this style's lengths.
    /// Whether any rule could depend on an earlier sibling (`+`, `~`;
    /// conservative: `:nth-child(2n+1)` also counts). Lets callers restyle
    /// less after a state change.
    pub fn has_sibling_selectors(&self) -> bool {
        self.rules.iter().any(|r| r.selector_text.contains('+') || r.selector_text.contains('~'))
    }

    pub fn length_ctx(&self, style: &ComputedStyle) -> LengthCtx {
        LengthCtx {
            font_size: style.font_size,
            root_font_size: self.root_font_size,
            viewport_w: self.media.width,
            viewport_h: self.media.height,
        }
    }
}
