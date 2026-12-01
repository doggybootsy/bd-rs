//! Property registry: names → typed values. Shorthands expand to longhands.

use crate::values::*;
use cssparser::{Parser, Token};

macro_rules! props {
    ($( $id:ident = $name:literal $(, $inh:ident)? ;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum PropertyId { $($id),* }
        impl PropertyId {
            pub const ALL: &'static [PropertyId] = &[$(PropertyId::$id),*];
            pub fn name(self) -> &'static str { match self { $(PropertyId::$id => $name),* } }
            pub fn from_name(n: &str) -> Option<Self> { match n { $($name => Some(PropertyId::$id),)* _ => None } }
            /// Inherited by default (CSS semantics).
            pub fn inherited(self) -> bool { match self { $(PropertyId::$id => props!(@inh $($inh)?)),* } }
        }
    };
    (@inh inherited) => { true };
    (@inh) => { false };
}

props! {
    Color = "color", inherited;
    BackgroundColor = "background-color";
    Opacity = "opacity";
    Visibility = "visibility", inherited;
    Display = "display";
    Position = "position";
    Top = "top"; Right = "right"; Bottom = "bottom"; Left = "left";
    Width = "width"; Height = "height";
    MinWidth = "min-width"; MinHeight = "min-height";
    MaxWidth = "max-width"; MaxHeight = "max-height";
    MarginTop = "margin-top"; MarginRight = "margin-right"; MarginBottom = "margin-bottom"; MarginLeft = "margin-left";
    PaddingTop = "padding-top"; PaddingRight = "padding-right"; PaddingBottom = "padding-bottom"; PaddingLeft = "padding-left";
    RowGap = "row-gap"; ColumnGap = "column-gap";
    BorderTopWidth = "border-top-width"; BorderRightWidth = "border-right-width";
    BorderBottomWidth = "border-bottom-width"; BorderLeftWidth = "border-left-width";
    BorderTopColor = "border-top-color"; BorderRightColor = "border-right-color";
    BorderBottomColor = "border-bottom-color"; BorderLeftColor = "border-left-color";
    BorderTopStyle = "border-top-style"; BorderRightStyle = "border-right-style";
    BorderBottomStyle = "border-bottom-style"; BorderLeftStyle = "border-left-style";
    BorderTopLeftRadius = "border-top-left-radius"; BorderTopRightRadius = "border-top-right-radius";
    BorderBottomRightRadius = "border-bottom-right-radius"; BorderBottomLeftRadius = "border-bottom-left-radius";
    BoxShadow = "box-shadow";
    FlexDirection = "flex-direction"; FlexWrap = "flex-wrap";
    FlexGrow = "flex-grow"; FlexShrink = "flex-shrink"; FlexBasis = "flex-basis";
    AlignItems = "align-items"; AlignSelf = "align-self"; AlignContent = "align-content";
    JustifyContent = "justify-content";
    OverflowX = "overflow-x"; OverflowY = "overflow-y";
    AspectRatio = "aspect-ratio";
    ZIndex = "z-index";
    Cursor = "cursor", inherited;
    // `scrollbar-color: <thumb> <track>` is stored as these two longhands
    ScrollbarWidth = "scrollbar-width";
    ScrollbarThumbColor = "-bd-scrollbar-thumb-color", inherited;
    ScrollbarTrackColor = "-bd-scrollbar-track-color", inherited;
    FontSize = "font-size", inherited;
    FontWeight = "font-weight", inherited;
    FontFamily = "font-family", inherited;
    FontStyle = "font-style", inherited;
    LineHeight = "line-height", inherited;
    LetterSpacing = "letter-spacing", inherited;
    TextAlign = "text-align", inherited;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Global {
    Inherit,
    Initial,
    Unset,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shadow {
    pub inset: bool,
    pub x: Length,
    pub y: Length,
    pub blur: Length,
    pub spread: Length,
    pub color: Option<Color>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Length(Length),
    Auto,
    None,
    Normal,
    Keyword(&'static str),
    Color(Color),
    Number(f32),
    Shadows(Vec<Shadow>),
    FontFamily(Vec<String>),
    Global(Global),
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseFail {
    /// Not a property we know (kept raw, reported as unsupported).
    Unknown,
    /// Known property with a value we can't use (kept raw, reported).
    Unsupported,
    /// Known property, invalid value (declaration dropped, like browsers).
    Invalid,
}

type Out = Vec<(PropertyId, Value)>;
use PropertyId as P;

const TRBL_MARGIN: [P; 4] = [P::MarginTop, P::MarginRight, P::MarginBottom, P::MarginLeft];
const TRBL_PADDING: [P; 4] = [P::PaddingTop, P::PaddingRight, P::PaddingBottom, P::PaddingLeft];
const TRBL_INSET: [P; 4] = [P::Top, P::Right, P::Bottom, P::Left];
const BORDER_WIDTH: [P; 4] = [P::BorderTopWidth, P::BorderRightWidth, P::BorderBottomWidth, P::BorderLeftWidth];
const BORDER_COLOR: [P; 4] = [P::BorderTopColor, P::BorderRightColor, P::BorderBottomColor, P::BorderLeftColor];
const BORDER_STYLE: [P; 4] = [P::BorderTopStyle, P::BorderRightStyle, P::BorderBottomStyle, P::BorderLeftStyle];
const RADIUS: [P; 4] = [P::BorderTopLeftRadius, P::BorderTopRightRadius, P::BorderBottomRightRadius, P::BorderBottomLeftRadius];

/// Longhands a (shorthand) name expands to.
pub fn longhands(name: &str) -> Option<Vec<PropertyId>> {
    if let Some(p) = PropertyId::from_name(name) {
        return Some(vec![p]);
    }
    let side = |i: usize| vec![BORDER_WIDTH[i], BORDER_STYLE[i], BORDER_COLOR[i]];
    Some(match name {
        "margin" => TRBL_MARGIN.to_vec(),
        "padding" => TRBL_PADDING.to_vec(),
        "inset" => TRBL_INSET.to_vec(),
        "border-width" => BORDER_WIDTH.to_vec(),
        "border-color" => BORDER_COLOR.to_vec(),
        "border-style" => BORDER_STYLE.to_vec(),
        "border-radius" => RADIUS.to_vec(),
        "border" => [BORDER_WIDTH, BORDER_STYLE, BORDER_COLOR].concat(),
        "border-top" => side(0),
        "border-right" => side(1),
        "border-bottom" => side(2),
        "border-left" => side(3),
        "gap" => vec![P::RowGap, P::ColumnGap],
        "overflow" => vec![P::OverflowX, P::OverflowY],
        "flex" => vec![P::FlexGrow, P::FlexShrink, P::FlexBasis],
        "background" => vec![P::BackgroundColor],
        "scrollbar-color" => vec![P::ScrollbarThumbColor, P::ScrollbarTrackColor],
        _ => return None,
    })
}

fn kw(input: &mut Parser, allowed: &[&'static str]) -> PResult<Value> {
    let id = input.expect_ident().map_err(|_| ())?.to_ascii_lowercase();
    allowed.iter().find(|k| **k == id).map(|k| Value::Keyword(k)).ok_or(())
}

fn length_auto(i: &mut Parser) -> PResult<Value> {
    if i.try_parse(|i| i.expect_ident_matching("auto")).is_ok() {
        return Ok(Value::Auto);
    }
    parse_length(i).map(Value::Length)
}

fn length_none(i: &mut Parser) -> PResult<Value> {
    if i.try_parse(|i| i.expect_ident_matching("none")).is_ok() {
        return Ok(Value::None);
    }
    parse_non_negative_length(i).map(Value::Length)
}

fn nn_length(i: &mut Parser) -> PResult<Value> {
    parse_non_negative_length(i).map(Value::Length)
}

fn border_width(i: &mut Parser) -> PResult<Value> {
    if let Ok(v) = i.try_parse(|i| kw(i, &["thin", "medium", "thick"])) {
        let px = match v {
            Value::Keyword("thin") => 1.0,
            Value::Keyword("medium") => 3.0,
            _ => 5.0,
        };
        return Ok(Value::Length(Length::Px(px)));
    }
    nn_length(i)
}

const BORDER_STYLES: &[&str] = &["none", "hidden", "solid", "dashed", "dotted", "double"];

fn border_style(i: &mut Parser) -> PResult<Value> {
    kw(i, BORDER_STYLES)
}

fn color(i: &mut Parser) -> PResult<Value> {
    parse_color(i).map(Value::Color)
}

/// 1–4 values → top/right/bottom/left.
fn four(i: &mut Parser, ids: [P; 4], f: fn(&mut Parser) -> PResult<Value>) -> PResult<Out> {
    let mut v = vec![f(i)?];
    while v.len() < 4 {
        match i.try_parse(f) {
            Ok(x) => v.push(x),
            Err(()) => break,
        }
    }
    let (t, r, b, l) = match v.len() {
        1 => (0, 0, 0, 0),
        2 => (0, 1, 0, 1),
        3 => (0, 1, 2, 1),
        _ => (0, 1, 2, 3),
    };
    Ok(vec![(ids[0], v[t].clone()), (ids[1], v[r].clone()), (ids[2], v[b].clone()), (ids[3], v[l].clone())])
}

fn border_side(i: &mut Parser, ids: &[(P, P, P)]) -> PResult<Out> {
    let (mut w, mut s, mut c) = (None, None, None);
    for _ in 0..3 {
        if w.is_none() {
            if let Ok(v) = i.try_parse(border_width) {
                w = Some(v);
                continue;
            }
        }
        if s.is_none() {
            if let Ok(v) = i.try_parse(border_style) {
                s = Some(v);
                continue;
            }
        }
        if c.is_none() {
            if let Ok(v) = i.try_parse(color) {
                c = Some(v);
                continue;
            }
        }
        break;
    }
    if w.is_none() && s.is_none() && c.is_none() {
        return Err(());
    }
    let w = w.unwrap_or(Value::Length(Length::Px(3.0)));
    let s = s.unwrap_or(Value::Keyword("none"));
    let c = c.unwrap_or(Value::Color(Color::CurrentColor));
    Ok(ids.iter().flat_map(|(a, b, d)| [(*a, w.clone()), (*b, s.clone()), (*d, c.clone())]).collect())
}

fn shadows(i: &mut Parser) -> PResult<Value> {
    if i.try_parse(|i| i.expect_ident_matching("none")).is_ok() {
        return Ok(Value::None);
    }
    let list = i
        .parse_comma_separated(|i| {
            let mut inset = false;
            let mut color_v = None;
            let mut lens = vec![];
            loop {
                if !inset && i.try_parse(|i| i.expect_ident_matching("inset")).is_ok() {
                    inset = true;
                    continue;
                }
                if color_v.is_none() {
                    if let Ok(c) = i.try_parse(parse_color) {
                        color_v = Some(c);
                        continue;
                    }
                }
                if lens.len() < 4 {
                    if let Ok(l) = i.try_parse(parse_length) {
                        lens.push(l);
                        continue;
                    }
                }
                break;
            }
            if lens.len() < 2 {
                return Err(cssparser::ParseError::<()>::custom(()));
            }
            let z = || Length::Px(0.0);
            Ok(Shadow {
                inset,
                x: lens[0].clone(),
                y: lens[1].clone(),
                blur: lens.get(2).cloned().unwrap_or_else(z),
                spread: lens.get(3).cloned().unwrap_or_else(z),
                color: color_v,
            })
        })
        .map_err(|_| ())?;
    Ok(Value::Shadows(list))
}

fn font_family(i: &mut Parser) -> PResult<Value> {
    let fams = i
        .parse_comma_separated(|i| {
            if let Ok(s) = i.try_parse(|i| i.expect_string().map(|s| s.to_string())) {
                return Ok(s);
            }
            let mut words = vec![];
            while let Ok(w) = i.try_parse(|i| i.expect_ident().map(|s| s.to_string())) {
                words.push(w);
            }
            if words.is_empty() { Err(cssparser::ParseError::<()>::custom(())) } else { Ok(words.join(" ")) }
        })
        .map_err(|_| ())?;
    Ok(Value::FontFamily(fams))
}

const ALIGN: &[&str] = &["normal", "stretch", "flex-start", "flex-end", "start", "end", "center", "baseline"];
const JUSTIFY: &[&str] =
    &["normal", "flex-start", "flex-end", "start", "end", "center", "stretch", "space-between", "space-around", "space-evenly"];
const OVERFLOW: &[&str] = &["visible", "hidden", "scroll", "clip", "auto"];
const CURSORS: &[&str] = &[
    "auto", "default", "none", "pointer", "text", "move", "not-allowed", "grab", "grabbing", "crosshair", "wait",
    "help", "progress", "ew-resize", "ns-resize", "col-resize", "row-resize", "context-menu", "copy", "alias",
];

fn single(id: P, i: &mut Parser) -> PResult<Value> {
    match id {
        P::Color | P::BackgroundColor => color(i),
        P::BorderTopColor | P::BorderRightColor | P::BorderBottomColor | P::BorderLeftColor => color(i),
        P::Opacity => parse_alpha(i).map(|a| Value::Number(a.clamp(0.0, 1.0))),
        P::Visibility => kw(i, &["visible", "hidden", "collapse"]),
        P::Display => {
            let v = kw(i, &["none", "flex", "grid", "block", "inline-flex", "inline-block", "inline"])?;
            Ok(match v {
                Value::Keyword("inline-flex") => Value::Keyword("flex"),
                Value::Keyword("inline-block") | Value::Keyword("inline") => Value::Keyword("block"),
                v => v,
            })
        }
        P::Position => {
            let v = kw(i, &["relative", "absolute", "static"])?;
            Ok(if v == Value::Keyword("static") { Value::Keyword("relative") } else { v })
        }
        P::Top | P::Right | P::Bottom | P::Left => length_auto(i),
        P::Width | P::Height | P::MinWidth | P::MinHeight => {
            if i.try_parse(|i| i.expect_ident_matching("auto")).is_ok() {
                return Ok(Value::Auto);
            }
            nn_length(i)
        }
        P::MaxWidth | P::MaxHeight => length_none(i),
        P::MarginTop | P::MarginRight | P::MarginBottom | P::MarginLeft => length_auto(i),
        P::PaddingTop | P::PaddingRight | P::PaddingBottom | P::PaddingLeft => nn_length(i),
        P::RowGap | P::ColumnGap => {
            if i.try_parse(|i| i.expect_ident_matching("normal")).is_ok() {
                return Ok(Value::Length(Length::Px(0.0)));
            }
            nn_length(i)
        }
        P::BorderTopWidth | P::BorderRightWidth | P::BorderBottomWidth | P::BorderLeftWidth => border_width(i),
        P::BorderTopStyle | P::BorderRightStyle | P::BorderBottomStyle | P::BorderLeftStyle => border_style(i),
        P::BorderTopLeftRadius | P::BorderTopRightRadius | P::BorderBottomRightRadius | P::BorderBottomLeftRadius => nn_length(i),
        P::BoxShadow => shadows(i),
        P::FlexDirection => kw(i, &["row", "row-reverse", "column", "column-reverse"]),
        P::FlexWrap => kw(i, &["nowrap", "wrap", "wrap-reverse"]),
        P::FlexGrow | P::FlexShrink => {
            let n = parse_number(i)?;
            if n < 0.0 { Err(()) } else { Ok(Value::Number(n)) }
        }
        P::FlexBasis => {
            if i.try_parse(|i| i.expect_ident_matching("auto")).is_ok() {
                return Ok(Value::Auto);
            }
            nn_length(i)
        }
        P::AlignItems => kw(i, ALIGN),
        P::AlignSelf => {
            if i.try_parse(|i| i.expect_ident_matching("auto")).is_ok() {
                return Ok(Value::Auto);
            }
            kw(i, ALIGN)
        }
        P::AlignContent | P::JustifyContent => kw(i, JUSTIFY),
        P::OverflowX | P::OverflowY => kw(i, OVERFLOW),
        P::AspectRatio => {
            if i.try_parse(|i| i.expect_ident_matching("auto")).is_ok() {
                return Ok(Value::Auto);
            }
            let a = parse_number(i)?;
            let b = if i.try_parse(|i| i.expect_delim('/')).is_ok() { parse_number(i)? } else { 1.0 };
            if a <= 0.0 || b <= 0.0 { Err(()) } else { Ok(Value::Number(a / b)) }
        }
        P::ZIndex => {
            if i.try_parse(|i| i.expect_ident_matching("auto")).is_ok() {
                return Ok(Value::Auto);
            }
            match i.next().map_err(|_| ())? {
                Token::Number { int_value: Some(v), .. } => Ok(Value::Number(*v as f32)),
                _ => Err(()),
            }
        }
        P::Cursor => kw(i, CURSORS),
        P::ScrollbarWidth => kw(i, &["auto", "thin", "none"]),
        P::ScrollbarThumbColor | P::ScrollbarTrackColor => {
            if i.try_parse(|i| i.expect_ident_matching("auto")).is_ok() {
                return Ok(Value::Auto);
            }
            color(i)
        }
        P::FontSize => nn_length(i),
        P::FontWeight => {
            if let Ok(v) = i.try_parse(|i| kw(i, &["normal", "bold", "bolder", "lighter"])) {
                return Ok(match v {
                    Value::Keyword("normal") => Value::Number(400.0),
                    Value::Keyword("bold") => Value::Number(700.0),
                    v => v,
                });
            }
            let n = parse_number(i)?;
            if (1.0..=1000.0).contains(&n) { Ok(Value::Number(n)) } else { Err(()) }
        }
        P::FontFamily => font_family(i),
        P::FontStyle => kw(i, &["normal", "italic", "oblique"]),
        P::LineHeight => {
            if i.try_parse(|i| i.expect_ident_matching("normal")).is_ok() {
                return Ok(Value::Normal);
            }
            if let Ok(n) = i.try_parse(parse_number) {
                return if n < 0.0 { Err(()) } else { Ok(Value::Number(n)) };
            }
            nn_length(i)
        }
        P::LetterSpacing => {
            if i.try_parse(|i| i.expect_ident_matching("normal")).is_ok() {
                return Ok(Value::Normal);
            }
            parse_length(i).map(Value::Length)
        }
        P::TextAlign => kw(i, &["left", "right", "center", "justify", "start", "end"]),
    }
}

fn shorthand(name: &str, i: &mut Parser) -> Result<Out, ParseFail> {
    let inv = |_| ParseFail::Invalid;
    Ok(match name {
        "margin" => four(i, TRBL_MARGIN, length_auto).map_err(inv)?,
        "padding" => four(i, TRBL_PADDING, nn_length).map_err(inv)?,
        "inset" => four(i, TRBL_INSET, length_auto).map_err(inv)?,
        "border-width" => four(i, BORDER_WIDTH, border_width).map_err(inv)?,
        "border-color" => four(i, BORDER_COLOR, color).map_err(inv)?,
        "border-style" => four(i, BORDER_STYLE, border_style).map_err(inv)?,
        "border-radius" => {
            let v = four(i, RADIUS, nn_length).map_err(inv)?;
            // elliptical radii (`a / b`): keep the horizontal set, ignore the rest
            if i.try_parse(|i| i.expect_delim('/')).is_ok() {
                while i.next().is_ok() {}
            }
            v
        }
        "border" => {
            let ids: Vec<(P, P, P)> = (0..4).map(|k| (BORDER_WIDTH[k], BORDER_STYLE[k], BORDER_COLOR[k])).collect();
            border_side(i, &ids).map_err(inv)?
        }
        "border-top" | "border-right" | "border-bottom" | "border-left" => {
            let k = ["border-top", "border-right", "border-bottom", "border-left"].iter().position(|n| *n == name).unwrap();
            border_side(i, &[(BORDER_WIDTH[k], BORDER_STYLE[k], BORDER_COLOR[k])]).map_err(inv)?
        }
        "gap" => {
            let r = single(P::RowGap, i).map_err(inv)?;
            let c = i.try_parse(|i| single(P::ColumnGap, i)).unwrap_or_else(|_| r.clone());
            vec![(P::RowGap, r), (P::ColumnGap, c)]
        }
        "overflow" => {
            let x = kw(i, OVERFLOW).map_err(inv)?;
            let y = i.try_parse(|i| kw(i, OVERFLOW)).unwrap_or_else(|_| x.clone());
            vec![(P::OverflowX, x), (P::OverflowY, y)]
        }
        "flex" => {
            if i.try_parse(|i| i.expect_ident_matching("none")).is_ok() {
                vec![(P::FlexGrow, Value::Number(0.0)), (P::FlexShrink, Value::Number(0.0)), (P::FlexBasis, Value::Auto)]
            } else if i.try_parse(|i| i.expect_ident_matching("auto")).is_ok() {
                vec![(P::FlexGrow, Value::Number(1.0)), (P::FlexShrink, Value::Number(1.0)), (P::FlexBasis, Value::Auto)]
            } else {
                let mut grow = None;
                let mut shrink = None;
                let mut basis = None;
                for _ in 0..3 {
                    if grow.is_none() {
                        if let Ok(n) = i.try_parse(parse_number) {
                            grow = Some(n);
                            if let Ok(s) = i.try_parse(parse_number) {
                                shrink = Some(s);
                            }
                            continue;
                        }
                    }
                    if basis.is_none() {
                        if let Ok(b) = i.try_parse(|i| single(P::FlexBasis, i)) {
                            basis = Some(b);
                            continue;
                        }
                    }
                    break;
                }
                if grow.is_none() && basis.is_none() {
                    return Err(ParseFail::Invalid);
                }
                vec![
                    (P::FlexGrow, Value::Number(grow.unwrap_or(1.0))),
                    (P::FlexShrink, Value::Number(shrink.unwrap_or(1.0))),
                    (P::FlexBasis, basis.unwrap_or(Value::Length(Length::Px(0.0)))),
                ]
            }
        }
        "scrollbar-color" => {
            // `auto` | <thumb> <track>
            if i.try_parse(|i| i.expect_ident_matching("auto")).is_ok() {
                vec![(P::ScrollbarThumbColor, Value::Auto), (P::ScrollbarTrackColor, Value::Auto)]
            } else {
                let thumb = color(i).map_err(|_| ParseFail::Invalid)?;
                let track = color(i).map_err(|_| ParseFail::Invalid)?;
                vec![(P::ScrollbarThumbColor, thumb), (P::ScrollbarTrackColor, track)]
            }
        }
        "background" => {
            // v1: only a plain color is supported
            match color(i) {
                Ok(c) if i.is_exhausted() => vec![(P::BackgroundColor, c)],
                _ => return Err(ParseFail::Unsupported),
            }
        }
        _ => return Err(ParseFail::Unknown),
    })
}

/// Parse a full declaration value for `name`. The whole input must be consumed.
pub fn parse_declaration(name: &str, input: &mut Parser) -> Result<Out, ParseFail> {
    let name = name.to_ascii_lowercase();
    let Some(longs) = longhands(&name) else { return Err(ParseFail::Unknown) };
    // CSS-wide keywords
    if let Ok(g) = input.try_parse(|i| {
        let id = i.expect_ident().map_err(|_| ())?.to_ascii_lowercase();
        let g = match id.as_str() {
            "inherit" => Global::Inherit,
            "initial" => Global::Initial,
            "unset" | "revert" | "revert-layer" => Global::Unset,
            _ => return Err(()),
        };
        if i.is_exhausted() { Ok(g) } else { Err(()) }
    }) {
        return Ok(longs.into_iter().map(|p| (p, Value::Global(g))).collect());
    }
    let out = match PropertyId::from_name(&name) {
        Some(p) => vec![(p, single(p, input).map_err(|_| ParseFail::Invalid)?)],
        None => shorthand(&name, input)?,
    };
    if !input.is_exhausted() {
        return Err(if name == "background" { ParseFail::Unsupported } else { ParseFail::Invalid });
    }
    Ok(out)
}

/// Convenience for tests / tooling.
pub fn parse_declaration_str(name: &str, value: &str) -> Result<Out, ParseFail> {
    let mut p = Parser::new(value);
    parse_declaration(name, &mut p)
}
