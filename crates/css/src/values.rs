//! CSS values: lengths (+ calc/min/max/clamp), colors, numbers.

use cssparser::{Parser, Token};

pub type PResult<T> = Result<T, ()>;

/// A length as written. Resolved to px by [`Length::resolve`].
#[derive(Clone, Debug, PartialEq)]
pub enum Length {
    Px(f32),
    Rem(f32),
    Em(f32),
    Percent(f32),
    Vw(f32),
    Vh(f32),
    Calc(Box<Calc>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Calc {
    Len(Length),
    Num(f32),
    Add(Box<Calc>, Box<Calc>),
    Sub(Box<Calc>, Box<Calc>),
    Mul(Box<Calc>, Box<Calc>),
    Div(Box<Calc>, Box<Calc>),
    Min(Vec<Calc>),
    Max(Vec<Calc>),
    Clamp(Box<Calc>, Box<Calc>, Box<Calc>),
}

/// Context for resolving relative lengths.
#[derive(Clone, Copy, Debug)]
pub struct LengthCtx {
    pub font_size: f32,
    pub root_font_size: f32,
    pub viewport_w: f32,
    pub viewport_h: f32,
}

impl Default for LengthCtx {
    fn default() -> Self {
        // GPUI's default rem size is 16px
        LengthCtx { font_size: 16.0, root_font_size: 16.0, viewport_w: 1280.0, viewport_h: 800.0 }
    }
}

/// `px + percent%` — what taffy can represent (percent resolved during layout).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Resolved {
    pub px: f32,
    pub percent: f32,
}

impl Length {
    pub fn resolve(&self, c: &LengthCtx) -> Resolved {
        let px = |v| Resolved { px: v, percent: 0.0 };
        match self {
            Length::Px(v) => px(*v),
            Length::Rem(v) => px(v * c.root_font_size),
            Length::Em(v) => px(v * c.font_size),
            Length::Vw(v) => px(v * c.viewport_w / 100.0),
            Length::Vh(v) => px(v * c.viewport_h / 100.0),
            Length::Percent(p) => Resolved { px: 0.0, percent: *p },
            Length::Calc(e) => e.resolve(c).map(|(r, _)| r).unwrap_or_default(),
        }
    }

    pub fn is_zero(&self) -> bool {
        matches!(self, Length::Px(v) | Length::Rem(v) | Length::Em(v) | Length::Percent(v) | Length::Vw(v) | Length::Vh(v) if *v == 0.0)
    }
}

impl Calc {
    /// Returns (value, is_number). Percent+px sums are kept; min/max over
    /// mixed percentages fall back to the px part.
    fn resolve(&self, c: &LengthCtx) -> Option<(Resolved, bool)> {
        let add = |a: Resolved, b: Resolved, s: f32| Resolved { px: a.px + s * b.px, percent: a.percent + s * b.percent };
        Some(match self {
            Calc::Len(l) => (l.resolve(c), false),
            Calc::Num(n) => (Resolved { px: *n, percent: 0.0 }, true),
            Calc::Add(a, b) | Calc::Sub(a, b) => {
                let (x, xn) = a.resolve(c)?;
                let (y, yn) = b.resolve(c)?;
                if xn != yn {
                    return None;
                }
                (add(x, y, if matches!(self, Calc::Sub(..)) { -1.0 } else { 1.0 }), xn)
            }
            Calc::Mul(a, b) => {
                let (x, xn) = a.resolve(c)?;
                let (y, yn) = b.resolve(c)?;
                match (xn, yn) {
                    (true, true) => (Resolved { px: x.px * y.px, percent: 0.0 }, true),
                    (true, false) => (Resolved { px: y.px * x.px, percent: y.percent * x.px }, false),
                    (false, true) => (Resolved { px: x.px * y.px, percent: x.percent * y.px }, false),
                    _ => return None,
                }
            }
            Calc::Div(a, b) => {
                let (x, xn) = a.resolve(c)?;
                let (y, yn) = b.resolve(c)?;
                if !yn || y.px == 0.0 {
                    return None;
                }
                (Resolved { px: x.px / y.px, percent: x.percent / y.px }, xn)
            }
            Calc::Min(v) | Calc::Max(v) => {
                let rs: Option<Vec<_>> = v.iter().map(|e| e.resolve(c)).collect();
                let rs = rs?;
                let num = rs.first()?.1;
                let pick = |a: f32, b: f32| if matches!(self, Calc::Min(_)) { a.min(b) } else { a.max(b) };
                let px = rs.iter().map(|r| r.0.px).reduce(pick)?;
                (Resolved { px, percent: 0.0 }, num)
            }
            Calc::Clamp(lo, v, hi) => {
                let (l, n) = lo.resolve(c)?;
                let (x, _) = v.resolve(c)?;
                let (h, _) = hi.resolve(c)?;
                (Resolved { px: x.px.min(h.px).max(l.px), percent: 0.0 }, n)
            }
        })
    }
}

fn length_from_dim(value: f32, unit: &str) -> PResult<Length> {
    Ok(match unit.to_ascii_lowercase().as_str() {
        "px" => Length::Px(value),
        "rem" => Length::Rem(value),
        "em" => Length::Em(value),
        "vw" => Length::Vw(value),
        "vh" => Length::Vh(value),
        "pt" => Length::Px(value * 4.0 / 3.0),
        _ => return Err(()),
    })
}

/// `<length-percentage>` (unitless 0 allowed).
pub fn parse_length(input: &mut Parser) -> PResult<Length> {
    let tok = input.next().map_err(|_| ())?.clone();
    match tok {
        Token::Dimension { value, ref unit, .. } => length_from_dim(value, unit),
        Token::Percentage { unit_value, .. } => Ok(Length::Percent(unit_value * 100.0)),
        Token::Number { value, .. } if value == 0.0 => Ok(Length::Px(0.0)),
        Token::Function(ref name) => {
            let name = name.to_ascii_lowercase();
            let e = input
                .parse_nested_block(|i| parse_math_fn(&name, i).map_err(|_| cssparser::ParseError::<()>::custom(())))
                .map_err(|_| ())?;
            Ok(Length::Calc(Box::new(e)))
        }
        _ => Err(()),
    }
}

pub fn parse_non_negative_length(input: &mut Parser) -> PResult<Length> {
    let l = parse_length(input)?;
    match l {
        Length::Px(v) | Length::Rem(v) | Length::Em(v) | Length::Percent(v) | Length::Vw(v) | Length::Vh(v) if v < 0.0 => Err(()),
        l => Ok(l),
    }
}

fn parse_math_fn(name: &str, i: &mut Parser) -> PResult<Calc> {
    match name {
        "calc" => parse_sum(i),
        "min" | "max" => {
            let args = i.parse_comma_separated(|i| parse_sum(i).map_err(|_| cssparser::ParseError::<()>::custom(()))).map_err(|_| ())?;
            Ok(if name == "min" { Calc::Min(args) } else { Calc::Max(args) })
        }
        "clamp" => {
            let mut a = i.parse_comma_separated(|i| parse_sum(i).map_err(|_| cssparser::ParseError::<()>::custom(()))).map_err(|_| ())?;
            if a.len() != 3 {
                return Err(());
            }
            let hi = a.pop().unwrap();
            let v = a.pop().unwrap();
            let lo = a.pop().unwrap();
            Ok(Calc::Clamp(Box::new(lo), Box::new(v), Box::new(hi)))
        }
        _ => Err(()),
    }
}

fn parse_sum(i: &mut Parser) -> PResult<Calc> {
    let mut acc = parse_product(i)?;
    loop {
        let op = i.try_parse(|i| match i.next() {
            Ok(Token::Delim('+')) => Ok(true),
            Ok(Token::Delim('-')) => Ok(false),
            _ => Err(()),
        });
        match op {
            Ok(plus) => {
                let rhs = parse_product(i)?;
                acc = if plus { Calc::Add(Box::new(acc), Box::new(rhs)) } else { Calc::Sub(Box::new(acc), Box::new(rhs)) };
            }
            Err(()) => return Ok(acc),
        }
    }
}

fn parse_product(i: &mut Parser) -> PResult<Calc> {
    let mut acc = parse_calc_value(i)?;
    loop {
        let op = i.try_parse(|i| match i.next() {
            Ok(Token::Delim('*')) => Ok(true),
            Ok(Token::Delim('/')) => Ok(false),
            _ => Err(()),
        });
        match op {
            Ok(mul) => {
                let rhs = parse_calc_value(i)?;
                acc = if mul { Calc::Mul(Box::new(acc), Box::new(rhs)) } else { Calc::Div(Box::new(acc), Box::new(rhs)) };
            }
            Err(()) => return Ok(acc),
        }
    }
}

fn parse_calc_value(i: &mut Parser) -> PResult<Calc> {
    if let Ok(n) = i.try_parse(|i| match i.next() {
        Ok(Token::Number { value, .. }) => Ok(*value),
        _ => Err(()),
    }) {
        return Ok(Calc::Num(n));
    }
    if i.try_parse(|i| i.expect_parenthesis_block()).is_ok() {
        return i.parse_nested_block(|i| parse_sum(i).map_err(|_| cssparser::ParseError::<()>::custom(()))).map_err(|_| ());
    }
    let l = parse_length(i)?;
    Ok(match l {
        Length::Calc(e) => *e,
        l => Calc::Len(l),
    })
}

/// sRGB color, components 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Color {
    Rgba(Rgba),
    CurrentColor,
}

impl Rgba {
    pub fn from_u8(r: u8, g: u8, b: u8, a: f32) -> Self {
        Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a }
    }
}

pub fn parse_color(input: &mut Parser) -> PResult<Color> {
    let tok = input.next().map_err(|_| ())?.clone();
    match tok {
        Token::Hash(ref h) | Token::IDHash(ref h) => {
            let (r, g, b, a) = cssparser::color::parse_hash_color(h.as_bytes())?;
            Ok(Color::Rgba(Rgba::from_u8(r, g, b, a)))
        }
        Token::Ident(ref id) => {
            let id = id.to_ascii_lowercase();
            match id.as_str() {
                "transparent" => Ok(Color::Rgba(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 })),
                "currentcolor" => Ok(Color::CurrentColor),
                _ => {
                    let (r, g, b) = cssparser::color::parse_named_color(&id)?;
                    Ok(Color::Rgba(Rgba::from_u8(r, g, b, 1.0)))
                }
            }
        }
        Token::Function(ref name) => {
            let name = name.to_ascii_lowercase();
            input
                .parse_nested_block(|i| parse_color_fn(&name, i).map_err(|_| cssparser::ParseError::<()>::custom(())))
                .map(Color::Rgba)
                .map_err(|_| ())
        }
        _ => Err(()),
    }
}

/// number | percentage, both legacy-comma and modern space/slash syntax.
fn parse_color_fn(name: &str, i: &mut Parser) -> PResult<Rgba> {
    #[derive(Clone, Copy)]
    enum C {
        N(f32),
        P(f32),
        Deg(f32),
    }
    let comp = |i: &mut Parser| -> PResult<C> {
        match i.next().map_err(|_| ())?.clone() {
            Token::Number { value, .. } => Ok(C::N(value)),
            Token::Percentage { unit_value, .. } => Ok(C::P(unit_value)),
            Token::Dimension { value, ref unit, .. } => match unit.to_ascii_lowercase().as_str() {
                "deg" => Ok(C::Deg(value)),
                "turn" => Ok(C::Deg(value * 360.0)),
                "rad" => Ok(C::Deg(value.to_degrees())),
                _ => Err(()),
            },
            Token::Ident(ref s) if s.eq_ignore_ascii_case("none") => Ok(C::N(0.0)),
            _ => Err(()),
        }
    };
    let mut parts = vec![comp(i)?];
    let legacy = i.try_parse(|i| i.expect_comma()).is_ok();
    let mut alpha = None;
    for k in 0..2 {
        if legacy && k == 1 {
            i.expect_comma().map_err(|_| ())?;
        }
        parts.push(comp(i)?);
    }
    if legacy {
        if i.try_parse(|i| i.expect_comma()).is_ok() {
            alpha = Some(comp(i)?);
        }
    } else if i.try_parse(|i| i.expect_delim('/')).is_ok() {
        alpha = Some(comp(i)?);
    }
    if !i.is_exhausted() {
        return Err(());
    }
    let a = match alpha {
        None => 1.0,
        Some(C::N(n)) => n,
        Some(C::P(p)) => p,
        Some(C::Deg(_)) => return Err(()),
    }
    .clamp(0.0, 1.0);
    match name {
        "rgb" | "rgba" => {
            let ch = |c: C| match c {
                C::N(n) => Ok((n / 255.0).clamp(0.0, 1.0)),
                C::P(p) => Ok(p.clamp(0.0, 1.0)),
                C::Deg(_) => Err(()),
            };
            Ok(Rgba { r: ch(parts[0])?, g: ch(parts[1])?, b: ch(parts[2])?, a })
        }
        "hsl" | "hsla" => {
            let h = match parts[0] {
                C::N(n) | C::Deg(n) => n,
                C::P(_) => return Err(()),
            };
            let pc = |c: C| match c {
                C::P(p) => Ok(p),
                C::N(n) => Ok(n / 100.0),
                C::Deg(_) => Err(()),
            };
            let (s, l) = (pc(parts[1])?.clamp(0.0, 1.0), pc(parts[2])?.clamp(0.0, 1.0));
            let h = h.rem_euclid(360.0) / 360.0;
            let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
            let p = 2.0 * l - q;
            let hue = |mut t: f32| {
                t = t.rem_euclid(1.0);
                if t < 1.0 / 6.0 {
                    p + (q - p) * 6.0 * t
                } else if t < 0.5 {
                    q
                } else if t < 2.0 / 3.0 {
                    p + (q - p) * (2.0 / 3.0 - t) * 6.0
                } else {
                    p
                }
            };
            Ok(Rgba { r: hue(h + 1.0 / 3.0), g: hue(h), b: hue(h - 1.0 / 3.0), a })
        }
        _ => Err(()),
    }
}

pub fn parse_number(input: &mut Parser) -> PResult<f32> {
    match input.next().map_err(|_| ())? {
        Token::Number { value, .. } => Ok(*value),
        _ => Err(()),
    }
}

/// number or percentage (as 0..1)
pub fn parse_alpha(input: &mut Parser) -> PResult<f32> {
    match input.next().map_err(|_| ())? {
        Token::Number { value, .. } => Ok(*value),
        Token::Percentage { unit_value, .. } => Ok(*unit_value),
        _ => Err(()),
    }
}
