//! Stylesheet parsing: rules, declarations, at-rules, rename migration.

use crate::media::{MediaList, supports};
use crate::properties::{ParseFail, PropertyId, Value, parse_declaration_str};
use crate::selector::{SelParser, SelectorList};
use crate::var::has_var;
use cssparser::{
    AtRuleParser, CowRcStr, DeclarationParser, ParseError, Parser, ParserState, QualifiedRuleParser,
    RuleBodyItemParser, RuleBodyParser, StyleSheetParser,
};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct CssError {
    pub line: u32,
    pub column: u32,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DeclValue {
    /// Parsed and validated.
    Parsed(Vec<(PropertyId, Value)>),
    /// Contains `var()`: parsed at computed-value time.
    Pending,
    /// `--custom-property`
    Custom,
    /// Kept for tooling, not applied (reason).
    Unsupported(&'static str),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Declaration {
    pub name: String,
    /// Raw value text (without `!important`).
    pub value: String,
    pub important: bool,
    pub parsed: DeclValue,
}

#[derive(Clone, Debug)]
pub struct StyleRule {
    pub selectors: SelectorList,
    /// As written (before renames are applied).
    pub selector_text: String,
    pub decls: Vec<Declaration>,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub enum Rule {
    Style(StyleRule),
    Media(MediaList, Vec<Rule>),
    Supports(bool, Vec<Rule>),
    /// `@layer name { ... }` (None = anonymous)
    Layer(Option<String>, Vec<Rule>),
    /// `@layer a, b;` (declares order)
    LayerOrder(Vec<String>),
    Import(String),
    /// Parsed but not supported yet (`@keyframes`, `@font-face`, ...)
    Ignored(String),
}

#[derive(Clone, Debug, Default)]
pub struct Stylesheet {
    pub rules: Vec<Rule>,
    pub errors: Vec<CssError>,
    pub warnings: Vec<CssError>,
}

/// Rename table: Phoenix names that changed between builds, old → new, so
/// themes keep using the names they were written against.
///
/// Keys are `.class` or `#id` tokens (`.message-view`, `#message`). A value
/// is the new token, or a full selector when one name became several
/// (substituted as `:is(…)`).
pub type Renames = BTreeMap<String, String>;

impl Stylesheet {
    pub fn parse(css: &str, renames: &Renames) -> Stylesheet {
        let mut sheet = Stylesheet::default();
        let mut parser = Parser::new(css);
        let mut tp = TopParser { renames, errors: vec![], warnings: vec![], anon_layers: 0 };
        let rules = parse_rule_list(&mut parser, &mut tp);
        sheet.rules = rules;
        sheet.errors = tp.errors;
        sheet.warnings = tp.warnings;
        sheet
    }
}

fn parse_rule_list<'i>(input: &mut Parser<'i>, tp: &mut TopParser<'_>) -> Vec<Rule> {
    let mut rules = vec![];
    let mut errs = vec![];
    for r in StyleSheetParser::new(input, tp) {
        match r {
            Ok(Some(rule)) => rules.push(rule),
            Ok(None) => {}
            Err((e, slice, loc)) => errs.push(CssError {
                line: loc.line + 1,
                column: loc.column,
                message: format!("invalid rule `{}`: {:?}", slice.trim().chars().take(60).collect::<String>(), e.kind),
            }),
        }
    }
    tp.errors.extend(errs);
    rules
}

struct TopParser<'a> {
    renames: &'a Renames,
    errors: Vec<CssError>,
    warnings: Vec<CssError>,
    anon_layers: u32,
}

/// Apply the rename table to a selector's source text. Quoted strings are
/// left alone, so `[background-color="#5865f2"]` is never touched.
pub fn apply_renames(sel: &str, renames: &Renames) -> String {
    if renames.is_empty() {
        return sel.to_owned();
    }
    let is_ident = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    let mut out = String::with_capacity(sel.len());
    let mut chars = sel.char_indices().peekable();
    let mut quote: Option<char> = None;
    while let Some((i, c)) = chars.next() {
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' {
                if let Some((_, n)) = chars.next() {
                    out.push(n);
                }
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => {
                quote = Some(c);
                out.push(c);
            }
            '.' | '#' => {
                let start = i + 1;
                let mut end = start;
                while let Some(&(j, n)) = chars.peek() {
                    if is_ident(n) {
                        end = j + n.len_utf8();
                        chars.next();
                    } else {
                        break;
                    }
                }
                let token = &sel[i..end];
                match renames.get(token) {
                    Some(new) if new.len() > 1 && new[1..].chars().all(is_ident) && (new.starts_with('.') || new.starts_with('#')) => {
                        out.push_str(new)
                    }
                    Some(new) => {
                        out.push_str(":is(");
                        out.push_str(new);
                        out.push(')');
                    }
                    None => out.push_str(token),
                }
            }
            c => out.push(c),
        }
    }
    out
}

pub enum AtPrelude {
    Media(MediaList),
    Supports(bool),
    Layer(Vec<String>),
    Import(String),
    Other(String),
}

impl<'i> AtRuleParser<'i> for TopParser<'_> {
    type Prelude = AtPrelude;
    type AtRule = Option<Rule>;
    type Error = ();

    fn parse_prelude(&mut self, name: CowRcStr<'i>, input: &mut Parser<'i>) -> Result<AtPrelude, ParseError<()>> {
        let start = input.position();
        while input.next().is_ok() {}
        let text = input.slice_from(start).trim().to_owned();
        Ok(match name.to_ascii_lowercase().as_str() {
            "media" => AtPrelude::Media(MediaList::parse(&text)),
            "supports" => AtPrelude::Supports(supports(&text)),
            "layer" => AtPrelude::Layer(
                text.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect(),
            ),
            "import" => {
                let t = text.trim_start_matches("url(").trim_end_matches(')').trim_matches(|c| c == '"' || c == '\'');
                AtPrelude::Import(t.to_owned())
            }
            n => AtPrelude::Other(n.to_owned()),
        })
    }

    fn rule_without_block(&mut self, prelude: AtPrelude, start: &ParserState) -> Result<Option<Rule>, ()> {
        Ok(match prelude {
            AtPrelude::Layer(names) => Some(Rule::LayerOrder(names)),
            AtPrelude::Import(url) => Some(Rule::Import(url)),
            AtPrelude::Other(n) => {
                self.warn(start, format!("@{n} is not supported yet"));
                None
            }
            _ => None,
        })
    }

    fn parse_block<'t>(
        &mut self,
        prelude: AtPrelude,
        start: &ParserState,
        input: &mut Parser<'i>,
    ) -> Result<Option<Rule>, ParseError<()>> {
        Ok(match prelude {
            AtPrelude::Media(m) => Some(Rule::Media(m, parse_rule_list(input, self))),
            AtPrelude::Supports(ok) => Some(Rule::Supports(ok, parse_rule_list(input, self))),
            AtPrelude::Layer(names) => {
                let name = names.into_iter().next().or_else(|| {
                    self.anon_layers += 1;
                    Some(format!("\u{0}anon{}", self.anon_layers))
                });
                Some(Rule::Layer(name, parse_rule_list(input, self)))
            }
            AtPrelude::Import(_) => None,
            AtPrelude::Other(n) => {
                while input.next().is_ok() {}
                self.warn(start, format!("@{n} is not supported yet"));
                Some(Rule::Ignored(n))
            }
        })
    }
}

impl TopParser<'_> {
    fn warn(&mut self, at: &ParserState, message: String) {
        let loc = at.source_location();
        self.warnings.push(CssError { line: loc.line + 1, column: loc.column, message });
    }
}

pub struct SelPrelude {
    list: SelectorList,
    text: String,
}

impl<'i> QualifiedRuleParser<'i> for TopParser<'_> {
    type Prelude = SelPrelude;
    type QualifiedRule = Option<Rule>;
    type Error = ();

    fn parse_prelude(&mut self, input: &mut Parser<'i>) -> Result<SelPrelude, ParseError<()>> {
        let start = input.position();
        let loc = input.current_source_location();
        while input.next().is_ok() {}
        let text = input.slice_from(start).trim().to_owned();
        let expanded = apply_renames(&text, self.renames);
        let mut p = Parser::new(&expanded);
        match SelectorList::parse(&SelParser, &mut p, selectors::parser::ParseRelative::No) {
            Ok(list) => Ok(SelPrelude { list, text }),
            Err(e) => {
                self.errors.push(CssError {
                    line: loc.line + 1,
                    column: loc.column,
                    message: format!("invalid selector `{text}`: {:?}", e.kind),
                });
                Err(cssparser::ParseError::<()>::custom(()))
            }
        }
    }

    fn parse_block<'t>(
        &mut self,
        prelude: SelPrelude,
        start: &ParserState,
        input: &mut Parser<'i>,
    ) -> Result<Option<Rule>, ParseError<()>> {
        let mut dp = DeclParser { errors: vec![], warnings: vec![] };
        let mut decls = vec![];
        for d in RuleBodyParser::new(input, &mut dp) {
            match d {
                Ok(Some(d)) => decls.push(d),
                Ok(None) => {}
                Err((_, slice, loc)) => self.errors.push(CssError {
                    line: loc.line + 1,
                    column: loc.column,
                    message: format!("invalid declaration `{}`", slice.trim()),
                }),
            }
        }
        self.errors.extend(dp.errors);
        self.warnings.extend(dp.warnings);
        Ok(Some(Rule::Style(StyleRule {
            selectors: prelude.list,
            selector_text: prelude.text,
            decls,
            line: start.source_location().line + 1,
        })))
    }
}

struct DeclParser {
    errors: Vec<CssError>,
    warnings: Vec<CssError>,
}

/// Split a raw value into (value, important).
fn split_important(raw: &str) -> (String, bool) {
    let t = raw.trim_end();
    let lower = t.to_ascii_lowercase();
    if let Some(head) = lower.strip_suffix("important") {
        let h = head.trim_end();
        if let Some(h2) = h.strip_suffix('!') {
            return (t[..h2.trim_end().len()].trim().to_owned(), true);
        }
    }
    (t.trim().to_owned(), false)
}

impl<'i> DeclarationParser<'i> for DeclParser {
    type Declaration = Option<Declaration>;
    type Error = ();

    fn parse_value(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
        start: &ParserState,
    ) -> Result<Option<Declaration>, ParseError<()>> {
        let s = input.position();
        while input.next_including_whitespace_and_comments().is_ok() {}
        let (value, important) = split_important(input.slice_from(s));
        let name = name.to_string();
        let loc = start.source_location();
        let at = |message: String| CssError { line: loc.line + 1, column: loc.column, message };
        let parsed = if name.starts_with("--") {
            DeclValue::Custom
        } else if has_var(&value) {
            DeclValue::Pending
        } else {
            match parse_declaration_str(&name, &value) {
                Ok(v) => DeclValue::Parsed(v),
                Err(ParseFail::Unknown) => {
                    self.warnings.push(at(format!("`{name}` is not supported in Phoenix yet")));
                    DeclValue::Unsupported("unknown property")
                }
                Err(ParseFail::Unsupported) => {
                    self.warnings.push(at(format!("`{name}: {value}` is not supported yet")));
                    DeclValue::Unsupported("unsupported value")
                }
                Err(ParseFail::Invalid) => {
                    self.errors.push(at(format!("invalid value for `{name}`: `{value}`")));
                    return Ok(None);
                }
            }
        };
        Ok(Some(Declaration { name, value, important, parsed }))
    }
}

impl<'i> AtRuleParser<'i> for DeclParser {
    type Prelude = ();
    type AtRule = Option<Declaration>;
    type Error = ();
}

impl<'i> QualifiedRuleParser<'i> for DeclParser {
    type Prelude = ();
    type QualifiedRule = Option<Declaration>;
    type Error = ();
}

impl<'i> RuleBodyItemParser<'i, Option<Declaration>, ()> for DeclParser {
    fn parse_declarations(&self) -> bool {
        true
    }
    fn parse_qualified(&self) -> bool {
        false // CSS nesting: not in v1
    }
}
