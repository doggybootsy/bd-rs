//! `var()` substitution and custom-property resolution.

use cssparser::{Parser, Token};
use std::collections::BTreeMap;

pub fn has_var(raw: &str) -> bool {
    raw.to_ascii_lowercase().contains("var(")
}

/// Substitute every `var(--x[, fallback])` in `raw` using `vars`.
/// `Err` = invalid at computed-value time (missing var without fallback).
pub fn substitute(raw: &str, vars: &BTreeMap<String, String>) -> Result<String, ()> {
    let mut p = Parser::new(raw);
    let mut out = String::new();
    sub(&mut p, vars, &mut out)?;
    Ok(out)
}

fn sub(i: &mut Parser, vars: &BTreeMap<String, String>, out: &mut String) -> Result<(), ()> {
    loop {
        let start = i.position();
        let tok = match i.next_including_whitespace_and_comments() {
            Ok(t) => t.clone(),
            Err(_) => return Ok(()),
        };
        match tok {
            Token::Function(ref name) if name.eq_ignore_ascii_case("var") => {
                let r: Result<(), cssparser::ParseError<()>> = i.parse_nested_block(|i| {
                    let name = i.expect_ident().map_err(|_| cssparser::ParseError::<()>::custom(()))?.to_string();
                    if !name.starts_with("--") {
                        return Err(cssparser::ParseError::<()>::custom(()));
                    }
                    let fallback = if i.try_parse(|i| i.expect_comma()).is_ok() {
                        let mut fb = String::new();
                        sub(i, vars, &mut fb).map_err(|_| cssparser::ParseError::<()>::custom(()))?;
                        Some(fb)
                    } else {
                        None
                    };
                    match (vars.get(&name), fallback) {
                        (Some(v), _) => out.push_str(v),
                        (None, Some(fb)) => out.push_str(fb.trim()),
                        (None, None) => return Err(cssparser::ParseError::<()>::custom(())),
                    }
                    Ok(())
                });
                r.map_err(|_| ())?;
            }
            Token::Function(ref name) => {
                out.push_str(name);
                out.push('(');
                nested(i, vars, out)?;
                out.push(')');
            }
            Token::ParenthesisBlock => {
                out.push('(');
                nested(i, vars, out)?;
                out.push(')');
            }
            Token::SquareBracketBlock => {
                out.push('[');
                nested(i, vars, out)?;
                out.push(']');
            }
            Token::CurlyBracketBlock => {
                out.push('{');
                nested(i, vars, out)?;
                out.push('}');
            }
            _ => out.push_str(i.slice_from(start)),
        }
    }
}

fn nested(i: &mut Parser, vars: &BTreeMap<String, String>, out: &mut String) -> Result<(), ()> {
    i.parse_nested_block(|i| sub(i, vars, out).map_err(|_| cssparser::ParseError::<()>::custom(()))).map_err(|_| ())
}

/// Resolve `var()` references inside custom properties themselves (cycle-safe).
/// Properties that are part of a cycle or reference a missing var without a
/// fallback become guaranteed-invalid and are removed.
pub fn resolve_customs(raw: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    fn resolve(
        name: &str,
        raw: &BTreeMap<String, String>,
        done: &mut BTreeMap<String, Option<String>>,
        stack: &mut Vec<String>,
    ) -> Option<String> {
        if let Some(r) = done.get(name) {
            return r.clone();
        }
        if stack.iter().any(|s| s == name) {
            return None; // cycle
        }
        let v = raw.get(name)?;
        if !has_var(v) {
            done.insert(name.to_owned(), Some(v.clone()));
            return Some(v.clone());
        }
        stack.push(name.to_owned());
        // resolve dependencies first
        let deps: Vec<String> = raw.keys().filter(|k| v.contains(k.as_str())).cloned().collect();
        let mut env = BTreeMap::new();
        for d in deps {
            if let Some(r) = resolve(&d, raw, done, stack) {
                env.insert(d, r);
            }
        }
        stack.pop();
        let r = substitute(v, &env).ok();
        done.insert(name.to_owned(), r.clone());
        r
    }
    let mut done = BTreeMap::new();
    let mut out = BTreeMap::new();
    for k in raw.keys() {
        if let Some(v) = resolve(k, raw, &mut done, &mut vec![]) {
            out.insert(k.clone(), v);
        }
    }
    out
}
