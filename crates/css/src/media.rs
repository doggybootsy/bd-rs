//! `@media` queries and `@supports` conditions.

use crate::values::{Length, LengthCtx, parse_length};
use cssparser::{Parser, Token};

/// Discord's base theme (Phoenix: light, Ash, dark, Onyx).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscordTheme {
    Light,
    Ash,
    Dark,
    Onyx,
}

impl DiscordTheme {
    pub fn name(self) -> &'static str {
        match self {
            DiscordTheme::Light => "light",
            DiscordTheme::Ash => "ash",
            DiscordTheme::Dark => "dark",
            DiscordTheme::Onyx => "onyx",
        }
    }
    pub fn from_name(n: &str) -> Option<Self> {
        Some(match n {
            "light" => DiscordTheme::Light,
            "ash" => DiscordTheme::Ash,
            "dark" => DiscordTheme::Dark,
            "onyx" => DiscordTheme::Onyx,
            _ => return None,
        })
    }
}

/// Operating system BetterDiscord runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Windows,
    Linux,
    Ios,
    Android,
    Web,
}

impl Platform {
    /// The platform this build targets.
    pub const fn current() -> Platform {
        if cfg!(target_os = "ios") {
            Platform::Ios
        } else if cfg!(target_os = "android") {
            Platform::Android
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else if cfg!(target_os = "windows") {
            Platform::Windows
        } else if cfg!(target_family = "wasm") {
            Platform::Web
        } else {
            Platform::Linux
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Platform::MacOs => "macos",
            Platform::Windows => "windows",
            Platform::Linux => "linux",
            Platform::Ios => "ios",
            Platform::Android => "android",
            Platform::Web => "web",
        }
    }
    pub fn is_mobile(self) -> bool {
        matches!(self, Platform::Ios | Platform::Android)
    }
    pub fn is_desktop(self) -> bool {
        matches!(self, Platform::MacOs | Platform::Windows | Platform::Linux)
    }
    /// `(platform: <value>)`: an OS name or a class (`desktop`, `mobile`).
    fn matches(self, value: &str) -> bool {
        match value {
            "desktop" => self.is_desktop(),
            "mobile" => self.is_mobile(),
            v => self.name() == v,
        }
    }
}

/// Per-window media state. Each Phoenix window (main, popouts, overlay) has
/// its own size, so media conditions are evaluated per window.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaContext {
    /// Window content size in px.
    pub width: f32,
    pub height: f32,
    /// Device pixel ratio.
    pub resolution: f32,
    /// `(discord-theme: …)`; `prefers-color-scheme` follows it (light vs the rest).
    pub theme: DiscordTheme,
    /// Active gradient theme in kebab-case (`aurora`, `neon-nights`), if any.
    pub gradient: Option<String>,
    /// Discord's reduced-motion setting → `prefers-reduced-motion`.
    pub reduced_motion: bool,
    /// Discord's message display → `(discord-message-display: compact|cozy)`.
    pub compact: bool,
    /// `(platform: macos|windows|linux|ios|android|web|desktop|mobile)`
    pub platform: Platform,
    /// Primary input is coarse (touch) → `(pointer: coarse)`, else `fine`.
    pub coarse_pointer: bool,
    /// Primary input can hover → `(hover: hover)`, else `none`.
    pub can_hover: bool,
}

impl Default for MediaContext {
    fn default() -> Self {
        MediaContext {
            width: 1280.0,
            height: 800.0,
            resolution: 2.0,
            theme: DiscordTheme::Dark,
            gradient: None,
            reduced_motion: false,
            compact: false,
            platform: Platform::current(),
            coarse_pointer: Platform::current().is_mobile(),
            can_hover: !Platform::current().is_mobile(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cmp {
    Min,
    Max,
    Eq,
    Lt,
    Gt,
}

#[derive(Clone, Debug, PartialEq)]
enum Feature {
    Dark(bool),
    Theme(DiscordTheme),
    /// None = any gradient (boolean form)
    Gradient(Option<String>),
    ReducedMotion(bool),
    Compact(bool),
    Platform(String),
    CoarsePointer(bool),
    Hover(bool),
    Width(Cmp, Length),
    Height(Cmp, Length),
    Landscape(bool),
    Resolution(Cmp, f32),
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
struct Query {
    not: bool,
    media_type_ok: bool,
    features: Vec<Feature>,
}

/// Comma-separated media query list; empty = matches everything.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MediaList(Vec<Query>);

impl MediaList {
    pub fn parse(text: &str) -> MediaList {
        let mut p = Parser::new(text);
        if p.is_exhausted() {
            return MediaList(vec![]);
        }
        let qs = p.parse_comma_separated(|i| Ok::<_, cssparser::ParseError<()>>(parse_query(i))).unwrap_or_default();
        MediaList(qs)
    }

    pub fn matches(&self, ctx: &MediaContext) -> bool {
        self.0.is_empty() || self.0.iter().any(|q| q.matches(ctx))
    }
}

fn parse_query(i: &mut Parser) -> Query {
    let mut q = Query { not: false, media_type_ok: true, features: vec![] };
    loop {
        if i.is_exhausted() {
            break;
        }
        let Ok(tok) = i.next().cloned() else { break };
        match tok {
            Token::Ident(id) => match id.to_ascii_lowercase().as_str() {
                "not" => q.not = true,
                "only" | "and" | "all" | "screen" => {}
                _ => q.media_type_ok = false, // print, speech, ...
            },
            Token::ParenthesisBlock => {
                let f = i.parse_nested_block(|i| Ok::<_, cssparser::ParseError<()>>(parse_feature(i))).unwrap_or(Feature::Unknown);
                q.features.push(f);
            }
            _ => q.features.push(Feature::Unknown),
        }
    }
    q
}

fn parse_feature(i: &mut Parser) -> Feature {
    let Ok(name) = i.expect_ident().map(|s| s.to_ascii_lowercase()) else { return Feature::Unknown };
    // range syntax: (width >= 600px)
    if let Ok(cmp) = i.try_parse(|i| -> Result<Cmp, ()> {
        let c = match i.next().map_err(|_| ())? {
            Token::Delim('>') => Cmp::Gt,
            Token::Delim('<') => Cmp::Lt,
            Token::Delim('=') => return Ok(Cmp::Eq),
            _ => return Err(()),
        };
        if i.try_parse(|i| i.expect_delim('=')).is_ok() {
            return Ok(if c == Cmp::Gt { Cmp::Min } else { Cmp::Max });
        }
        Ok(c)
    }) {
        return match (name.as_str(), parse_length(i)) {
            ("width", Ok(l)) => Feature::Width(cmp, l),
            ("height", Ok(l)) => Feature::Height(cmp, l),
            _ => Feature::Unknown,
        };
    }
    if i.is_exhausted() {
        // boolean context: (discord-gradient), (prefers-reduced-motion)
        return match name.as_str() {
            "discord-gradient" => Feature::Gradient(None),
            "prefers-reduced-motion" => Feature::ReducedMotion(true),
            _ => Feature::Unknown,
        };
    }
    if i.expect_colon().is_err() {
        return Feature::Unknown;
    }
    let (cmp, base) = if let Some(b) = name.strip_prefix("min-") {
        (Cmp::Min, b)
    } else if let Some(b) = name.strip_prefix("max-") {
        (Cmp::Max, b)
    } else {
        (Cmp::Eq, name.as_str())
    };
    match base {
        "prefers-color-scheme" => match i.expect_ident().map(|s| s.to_ascii_lowercase()) {
            Ok(s) if s == "dark" => Feature::Dark(true),
            Ok(s) if s == "light" => Feature::Dark(false),
            _ => Feature::Unknown,
        },
        "discord-theme" => match i.expect_ident().map(|s| s.to_ascii_lowercase()) {
            Ok(s) => DiscordTheme::from_name(&s).map(Feature::Theme).unwrap_or(Feature::Unknown),
            _ => Feature::Unknown,
        },
        "discord-gradient" => match i.expect_ident().map(|s| s.to_ascii_lowercase()) {
            Ok(s) if s == "none" => Feature::Gradient(Some(String::new())),
            Ok(s) => Feature::Gradient(Some(s)),
            _ => Feature::Unknown,
        },
        "prefers-reduced-motion" => match i.expect_ident().map(|s| s.to_ascii_lowercase()) {
            Ok(s) if s == "reduce" => Feature::ReducedMotion(true),
            Ok(s) if s == "no-preference" => Feature::ReducedMotion(false),
            _ => Feature::Unknown,
        },
        "platform" => match i.expect_ident().map(|s| s.to_ascii_lowercase()) {
            Ok(s) if ["macos", "windows", "linux", "ios", "android", "web", "desktop", "mobile"].contains(&s.as_str()) => {
                Feature::Platform(s)
            }
            _ => Feature::Unknown,
        },
        "pointer" | "any-pointer" => match i.expect_ident().map(|s| s.to_ascii_lowercase()) {
            Ok(s) if s == "coarse" => Feature::CoarsePointer(true),
            Ok(s) if s == "fine" => Feature::CoarsePointer(false),
            _ => Feature::Unknown,
        },
        "hover" | "any-hover" => match i.expect_ident().map(|s| s.to_ascii_lowercase()) {
            Ok(s) if s == "hover" => Feature::Hover(true),
            Ok(s) if s == "none" => Feature::Hover(false),
            _ => Feature::Unknown,
        },
        "discord-message-display" => match i.expect_ident().map(|s| s.to_ascii_lowercase()) {
            Ok(s) if s == "compact" => Feature::Compact(true),
            Ok(s) if s == "cozy" => Feature::Compact(false),
            _ => Feature::Unknown,
        },
        "orientation" => match i.expect_ident().map(|s| s.to_ascii_lowercase()) {
            Ok(s) if s == "landscape" => Feature::Landscape(true),
            Ok(s) if s == "portrait" => Feature::Landscape(false),
            _ => Feature::Unknown,
        },
        "width" => parse_length(i).map(|l| Feature::Width(cmp, l)).unwrap_or(Feature::Unknown),
        "height" => parse_length(i).map(|l| Feature::Height(cmp, l)).unwrap_or(Feature::Unknown),
        "resolution" => match i.next() {
            Ok(Token::Dimension { value, unit, .. }) if unit.eq_ignore_ascii_case("dppx") || unit.eq_ignore_ascii_case("x") => {
                Feature::Resolution(cmp, *value)
            }
            _ => Feature::Unknown,
        },
        _ => Feature::Unknown,
    }
}

fn cmp(c: Cmp, actual: f32, v: f32) -> bool {
    match c {
        Cmp::Min => actual >= v,
        Cmp::Max => actual <= v,
        Cmp::Eq => (actual - v).abs() < 0.5,
        Cmp::Lt => actual < v,
        Cmp::Gt => actual > v,
    }
}

impl Query {
    fn matches(&self, ctx: &MediaContext) -> bool {
        let lc = LengthCtx { viewport_w: ctx.width, viewport_h: ctx.height, ..Default::default() };
        let ok = self.media_type_ok
            && self.features.iter().all(|f| match f {
                Feature::Dark(d) => (ctx.theme != DiscordTheme::Light) == *d,
                Feature::Theme(t) => ctx.theme == *t,
                Feature::Gradient(None) => ctx.gradient.is_some(),
                Feature::Gradient(Some(g)) if g.is_empty() => ctx.gradient.is_none(),
                Feature::Gradient(Some(g)) => ctx.gradient.as_deref() == Some(g.as_str()),
                Feature::ReducedMotion(r) => ctx.reduced_motion == *r,
                Feature::Compact(c) => ctx.compact == *c,
                Feature::Platform(p) => ctx.platform.matches(p),
                Feature::CoarsePointer(c) => ctx.coarse_pointer == *c,
                Feature::Hover(h) => ctx.can_hover == *h,
                Feature::Width(c, l) => cmp(*c, ctx.width, l.resolve(&lc).px),
                Feature::Height(c, l) => cmp(*c, ctx.height, l.resolve(&lc).px),
                Feature::Landscape(l) => (ctx.width >= ctx.height) == *l,
                Feature::Resolution(c, v) => cmp(*c, ctx.resolution, *v),
                Feature::Unknown => false,
            });
        ok != self.not
    }
}

/// Evaluate an `@supports` condition against our property registry.
pub fn supports(text: &str) -> bool {
    let mut p = Parser::new(text);
    supports_cond(&mut p).unwrap_or(false)
}

fn supports_cond(i: &mut Parser) -> Result<bool, ()> {
    if i.try_parse(|i| i.expect_ident_matching("not")).is_ok() {
        return supports_in_parens(i).map(|b| !b);
    }
    let mut acc = supports_in_parens(i)?;
    loop {
        if i.try_parse(|i| i.expect_ident_matching("and")).is_ok() {
            acc &= supports_in_parens(i)?;
        } else if i.try_parse(|i| i.expect_ident_matching("or")).is_ok() {
            acc |= supports_in_parens(i)?;
        } else {
            return Ok(acc);
        }
    }
}

fn supports_in_parens(i: &mut Parser) -> Result<bool, ()> {
    match i.next().map_err(|_| ())?.clone() {
        Token::ParenthesisBlock => i
            .parse_nested_block(|i| {
                // nested condition or a declaration
                if let Ok(b) = i.try_parse(supports_cond) {
                    return Ok::<_, cssparser::ParseError<()>>(b);
                }
                let Ok(name) = i.expect_ident().map(|s| s.to_string()) else { return Ok(false) };
                if i.expect_colon().is_err() {
                    return Ok(false);
                }
                Ok(crate::properties::parse_declaration(&name, i).is_ok())
            })
            .map_err(|_| ()),
        Token::Function(ref f) if f.eq_ignore_ascii_case("selector") => i
            .parse_nested_block(|i| {
                let ok = selectors::SelectorList::parse(&crate::selector::SelParser, i, selectors::parser::ParseRelative::No).is_ok();
                Ok::<_, cssparser::ParseError<()>>(ok)
            })
            .map_err(|_| ()),
        _ => Err(()),
    }
}
