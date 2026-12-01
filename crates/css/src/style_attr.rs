//! Discord's own node styles exposed as selector attributes: `[display=flex]`,
//! `[background-color="#5865f2"]`, `[padding-left^="8"]`.
//!
//! The style tree answers `StyleNode::attr("<css property name>")` with the
//! element's **original** Phoenix style (before BetterDiscord's cascade), in the
//! canonical form produced here. Matching on BD's computed result would let a
//! rule change the attribute it matches on (`[display=flex] { display: grid }`).
//!
//! Canonical form (stable, so string selectors are predictable):
//! - keywords lowercase: `flex`, `auto`, `none`, `normal`
//! - numbers: up to 3 decimals, trailing zeros trimmed: `1`, `0.5`, `1.25`
//! - lengths keep the unit Phoenix used: `8px`, `0.5rem`, `50%`
//! - colours: lowercase `#rrggbb`, or `#rrggbbaa` when not opaque
//! - lists (shadows, font families): items joined with `, `

use crate::properties::{Global, Shadow, Value};
use crate::values::{Calc, Color, Length};

pub fn number(v: f32) -> String {
    let s = format!("{:.3}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

pub fn length(l: &Length) -> String {
    match l {
        Length::Px(v) => format!("{}px", number(*v)),
        Length::Rem(v) => format!("{}rem", number(*v)),
        Length::Em(v) => format!("{}em", number(*v)),
        Length::Percent(v) => format!("{}%", number(*v)),
        Length::Vw(v) => format!("{}vw", number(*v)),
        Length::Vh(v) => format!("{}vh", number(*v)),
        Length::Calc(c) => format!("calc({})", calc(c)),
    }
}

fn calc(c: &Calc) -> String {
    match c {
        Calc::Len(l) => length(l),
        Calc::Num(n) => number(*n),
        Calc::Add(a, b) => format!("{} + {}", calc(a), calc(b)),
        Calc::Sub(a, b) => format!("{} - {}", calc(a), calc(b)),
        Calc::Mul(a, b) => format!("{} * {}", calc(a), calc(b)),
        Calc::Div(a, b) => format!("{} / {}", calc(a), calc(b)),
        Calc::Min(v) => format!("min({})", v.iter().map(calc).collect::<Vec<_>>().join(", ")),
        Calc::Max(v) => format!("max({})", v.iter().map(calc).collect::<Vec<_>>().join(", ")),
        Calc::Clamp(a, b, d) => format!("clamp({}, {}, {})", calc(a), calc(b), calc(d)),
    }
}

pub fn color(c: &Color) -> String {
    match c {
        Color::CurrentColor => "currentcolor".into(),
        Color::Rgba(c) => {
            let b = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
            if b(c.a) == 255 {
                format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
            } else {
                format!("#{:02x}{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b), b(c.a))
            }
        }
    }
}

fn shadow(s: &Shadow) -> String {
    let mut out = String::new();
    if s.inset {
        out.push_str("inset ");
    }
    out.push_str(&format!("{} {} {} {}", length(&s.x), length(&s.y), length(&s.blur), length(&s.spread)));
    if let Some(c) = &s.color {
        out.push(' ');
        out.push_str(&color(c));
    }
    out
}

/// Canonical attribute string for a node-style value.
pub fn value(v: &Value) -> String {
    match v {
        Value::Length(l) => length(l),
        Value::Auto => "auto".into(),
        Value::None => "none".into(),
        Value::Normal => "normal".into(),
        Value::Keyword(k) => (*k).into(),
        Value::Color(c) => color(c),
        Value::Number(n) => number(*n),
        Value::Shadows(list) if list.is_empty() => "none".into(),
        Value::Shadows(list) => list.iter().map(shadow).collect::<Vec<_>>().join(", "),
        Value::FontFamily(f) => f.join(", "),
        Value::Global(Global::Inherit) => "inherit".into(),
        Value::Global(Global::Initial) => "initial".into(),
        Value::Global(Global::Unset) => "unset".into(),
    }
}
