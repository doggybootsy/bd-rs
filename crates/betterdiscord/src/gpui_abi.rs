//! Memory layouts of GPUI's id types, derived from Phoenix's own code.
//!
//! Rust layouts are not stable across builds, so nothing here is assumed:
//! each layout is read out of the `Display` impl that formats the type,
//! located by name (`apple::symbols`). If the code doesn't have the expected
//! shape, discovery fails and the caller turns the feature off.
//!
//! - [`SharedStringAbi`]: `gpui_shared_string::SharedString` (small-string
//!   optimised enum: inline bytes, `&'static str`, `Arc<str>`), from
//!   `<SharedString as Display>::fmt`.
//! - [`GlobalIdAbi`]: `gpui::element::GlobalElementId` (`Arc<[ElementId]>`),
//!   from its `Display` loop: data offset in the `ArcInner` and element stride.
//! - [`ElementIdAbi`]: tags and payload offsets of the `Name`, `Integer` and
//!   `NamedInteger` variants of `gpui::window::ElementId`, from the jump
//!   table of its `Display` impl: each case's `(payload offset, formatter)`
//!   pairs are recovered by a tiny interpreter, then classified by which
//!   formatter is `<&SharedString as Display>::fmt`.
//!
//! Pure functions over a code reader, so they are tested offline against the
//! reference builds (`tests/gpui_abi.rs`).

use crate::arm64::{decode_add_imm, decode_adr, decode_adrp, decode_b};

/// Reads one instruction word at a (runtime or file-mapped) address.
pub trait Code {
    fn word(&self, addr: usize) -> Option<u32>;
    fn byte(&self, addr: usize) -> Option<u8>;
}

impl<F: Fn(usize, &mut [u8]) -> bool> Code for F {
    fn word(&self, addr: usize) -> Option<u32> {
        let mut b = [0u8; 4];
        self(addr, &mut b).then(|| u32::from_le_bytes(b))
    }
    fn byte(&self, addr: usize) -> Option<u8> {
        let mut b = [0u8; 1];
        self(addr, &mut b).then_some(b[0])
    }
}

fn words(code: &dyn Code, at: usize, n: usize) -> Option<Vec<u32>> {
    (0..n).map(|i| code.word(at + 4 * i)).collect()
}

// ------------------------------------------------------------ encodings

const X0: u32 = 0;
const SP: u32 = 31;

fn add_imm(rd: u32, rn: u32, imm: u32) -> u32 {
    0x9100_0000 | (imm << 10) | (rn << 5) | rd
}
fn ldp_x(rt: u32, rt2: u32, rn: u32, off: u32) -> u32 {
    0xa940_0000 | ((off / 8) << 15) | (rt2 << 10) | (rn << 5) | rt
}
fn ldrb_w(rt: u32, rn: u32, off: u32) -> u32 {
    0x3940_0000 | (off << 10) | (rn << 5) | rt
}
/// `SUB Xd, Xn, #imm` → (rd, rn, imm)
fn dec_sub_imm(i: u32) -> Option<(u32, u32, u32)> {
    (i & 0xffc0_0000 == 0xd100_0000).then_some((i & 0x1f, (i >> 5) & 0x1f, (i >> 10) & 0xfff))
}
/// `SUBS Xd, Xn, #imm` (incl. `CMP`) → (rd, rn, imm)
fn dec_subs_imm(i: u32) -> Option<(u32, u32, u32)> {
    (i & 0xffc0_0000 == 0xf100_0000).then_some((i & 0x1f, (i >> 5) & 0x1f, (i >> 10) & 0xfff))
}
/// `CMP Wn, #imm` → (rn, imm)
fn dec_cmp_w_imm(i: u32) -> Option<(u32, u32)> {
    (i & 0xffc0_001f == 0x7100_001f).then_some(((i >> 5) & 0x1f, (i >> 10) & 0xfff))
}
/// `LDR Xt, [Xn, #imm]` → (rt, rn, off)
fn dec_ldr_x(i: u32) -> Option<(u32, u32, u32)> {
    (i & 0xffc0_0000 == 0xf940_0000).then_some((i & 0x1f, (i >> 5) & 0x1f, ((i >> 10) & 0xfff) << 3))
}
/// `STR Xt, [Xn, #imm]` → (rt, rn, off)
fn dec_str_x(i: u32) -> Option<(u32, u32, u32)> {
    (i & 0xffc0_0000 == 0xf900_0000).then_some((i & 0x1f, (i >> 5) & 0x1f, ((i >> 10) & 0xfff) << 3))
}
/// `STP Xt, Xt2, [Xn, #imm]` (signed offset) → (rt, rt2, rn, off)
fn dec_stp_x(i: u32) -> Option<(u32, u32, u32, i32)> {
    if i & 0xffc0_0000 != 0xa900_0000 {
        return None;
    }
    let imm7 = ((i >> 15) & 0x7f) as i32;
    let imm7 = if imm7 & 0x40 != 0 { imm7 - 0x80 } else { imm7 };
    Some((i & 0x1f, (i >> 10) & 0x1f, (i >> 5) & 0x1f, imm7 * 8))
}
fn is_ret_or_br(i: u32) -> bool {
    i & 0xffff_fc1f == 0xd65f_0000 || i & 0xffff_fc1f == 0xd61f_0000
}

// ------------------------------------------------------------ SharedString

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SharedStringAbi {
    /// tag values `0..=inline_max` are inline strings of that length
    pub inline_max: u8,
    /// inline bytes start here
    pub inline_off: usize,
    /// tag of the `&'static str` variant; `ptr`/`len` at `ptr_off`/`ptr_off+8`
    pub static_tag: u8,
    pub ptr_off: usize,
    /// `Arc<str>` data offset inside the `ArcInner`
    pub arc_data: usize,
    pub size: usize,
}

/// From `<gpui_shared_string::SharedString as core::fmt::Display>::fmt`.
pub fn shared_string_abi(code: &dyn Code, fmt: usize) -> Result<SharedStringAbi, String> {
    let w = words(code, fmt, 16).ok_or("SharedString::fmt unreadable")?;
    if w[0] != ldrb_w(8, X0, 0) {
        return Err(format!("SharedString::fmt: no tag load ({:#010x})", w[0]));
    }
    let (_, rn, n) = dec_sub_imm(w[1]).ok_or("SharedString::fmt: no tag bias")?;
    if rn != 8 || dec_cmp_w_imm(w[2]) != Some((8, n)) || !(1..=63).contains(&n) {
        return Err("SharedString::fmt: unexpected tag compare".into());
    }
    let has = |x: u32| w.contains(&x);
    if !has(add_imm(9, X0, 1)) {
        return Err("SharedString::fmt: inline data not at +1".into());
    }
    if !has(ldp_x(9, 8, X0, 8)) || !has(add_imm(9, 9, 16)) {
        return Err("SharedString::fmt: pointer variants not at +8 / Arc data not at +16".into());
    }
    Ok(SharedStringAbi { inline_max: n as u8, inline_off: 1, static_tag: n as u8 + 1, ptr_off: 8, arc_data: 16, size: 24 })
}

/// What a `SharedString` value points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrRef<'a> {
    Inline(&'a [u8]),
    Static { ptr: usize, len: usize },
    Arc { ptr: usize, len: usize },
}

impl SharedStringAbi {
    pub fn classify<'a>(&self, b: &'a [u8]) -> Option<StrRef<'a>> {
        let tag = *b.first()?;
        let word = |o: usize| b.get(o..o + 8).map(|s| usize::from_le_bytes(s.try_into().unwrap()));
        if tag <= self.inline_max {
            return b.get(self.inline_off..self.inline_off + tag as usize).map(StrRef::Inline);
        }
        let (ptr, len) = (word(self.ptr_off)?, word(self.ptr_off + 8)?);
        if len > 4096 {
            return None;
        }
        Some(if tag == self.static_tag { StrRef::Static { ptr, len } } else { StrRef::Arc { ptr: ptr + self.arc_data, len } })
    }
}

// ------------------------------------------------------------ GlobalElementId

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlobalIdAbi {
    /// `(ArcInner ptr, len)` at `ptr_off`/`len_off`
    pub ptr_off: usize,
    pub len_off: usize,
    /// first element inside the ArcInner
    pub data_off: usize,
    /// size of one `ElementId`
    pub stride: usize,
}

/// From `<gpui::element::GlobalElementId as core::fmt::Display>::fmt`.
pub fn global_id_abi(code: &dyn Code, fmt: usize, len: usize) -> Result<GlobalIdAbi, String> {
    let w = words(code, fmt, (len / 4).min(96)).ok_or("GlobalElementId::fmt unreadable")?;
    let mut ptr = None;
    let mut cnt = None;
    for &i in &w[..w.len().min(16)] {
        match dec_ldr_x(i) {
            Some((rt, 0, 0)) if ptr.is_none() => ptr = Some(rt),
            Some((rt, 0, 8)) if cnt.is_none() => cnt = Some(rt),
            _ => {}
        }
    }
    let p = ptr.ok_or("GlobalElementId::fmt: no Arc pointer load")?;
    cnt.ok_or("GlobalElementId::fmt: no length load")?;
    let data_off = w
        .iter()
        .find_map(|&i| decode_add_imm(i).filter(|&(_, rn, _)| rn == p).map(|(_, _, imm)| imm))
        .ok_or("GlobalElementId::fmt: no data offset")?;
    // loop stride: `add xN, xN, #S` and `sub(s) xM, xM, #S`
    let stride = w
        .iter()
        .filter_map(|&i| decode_add_imm(i).filter(|&(rd, rn, imm)| rd == rn && (16..=128).contains(&imm) && imm % 8 == 0).map(|t| t.2))
        .find(|&s| w.iter().any(|&i| dec_subs_imm(i).or_else(|| dec_sub_imm(i)).is_some_and(|(rd, rn, imm)| rd == rn && imm as usize == s)))
        .ok_or("GlobalElementId::fmt: no element stride")?;
    Ok(GlobalIdAbi { ptr_off: 0, len_off: 8, data_off, stride })
}

// ------------------------------------------------------------ ElementId

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ElementIdAbi {
    pub size: usize,
    pub name_tag: u8,
    pub name_off: usize,
    pub int_tag: u8,
    pub int_off: usize,
    pub named_int_tag: u8,
    pub named_int_name_off: usize,
    pub named_int_int_off: usize,
    /// number of variants (jump-table cases inside the function)
    pub variants: u8,
}

/// `(payload offset, formatter fn)` pairs of one `Display` case.
fn case_pairs(code: &dyn Code, start: usize, fn_range: &std::ops::Range<usize>) -> Vec<(usize, usize)> {
    #[derive(Clone, Copy)]
    enum V {
        X0Off(usize),
        SpOff(usize),
        Addr(usize),
    }
    let mut regs: [Option<V>; 32] = [None; 32];
    let mut slots: Vec<(usize, usize)> = vec![]; // sp offset → x0 offset
    let mut out = vec![];
    let mut pc = start;
    for _ in 0..48 {
        let Some(i) = code.word(pc) else { break };
        if let Some((rd, rn, imm)) = decode_add_imm(i) {
            regs[rd as usize] = match (rn, regs[rn as usize]) {
                (X0, _) => Some(V::X0Off(imm)),
                (SP, _) => Some(V::SpOff(imm)),
                (_, Some(V::Addr(a))) if rd == rn => Some(V::Addr(a + imm)),
                _ => None,
            };
        } else if let Some((rd, page)) = decode_adrp(i, pc) {
            regs[rd as usize] = Some(V::Addr(page));
        } else if let Some((rt, SP, off)) = dec_str_x(i) {
            if let Some(V::X0Off(o)) = regs[rt as usize] {
                slots.push((off as usize, o));
            }
        } else if let Some((a, b, SP, _)) = dec_stp_x(i) {
            if let (Some(V::SpOff(s)), Some(V::Addr(f))) = (regs[a as usize], regs[b as usize]) {
                if let Some(&(_, o)) = slots.iter().rev().find(|(so, _)| *so == s) {
                    out.push((o, f));
                }
            }
        } else if let Some((is_bl, t)) = decode_b(i, pc) {
            if is_bl || !fn_range.contains(&t) {
                break;
            }
            pc = t;
            continue;
        } else if is_ret_or_br(i) {
            break;
        }
        pc += 4;
    }
    out
}

/// `<&SharedString as Display>::fmt`: `ldr x0, [x0]; b <SharedString::fmt>`.
fn is_shared_string_thunk(code: &dyn Code, f: usize, shared_fmt: usize) -> bool {
    code.word(f) == Some(0xf940_0000) && code.word(f + 4).and_then(|w| decode_b(w, f + 4)) == Some((false, shared_fmt))
}

/// From `<gpui::window::ElementId as core::fmt::Display>::fmt` (at `fmt`,
/// `len` bytes long), `<SharedString as Display>::fmt` and the element size
/// from [`GlobalIdAbi::stride`].
pub fn element_id_abi(code: &dyn Code, fmt: usize, len: usize, shared_fmt: usize, size: usize) -> Result<ElementIdAbi, String> {
    let w = words(code, fmt, 16).ok_or("ElementId::fmt unreadable")?;
    let tag_load = w.iter().position(|&i| i == ldrb_w(8, X0, 0)).ok_or("ElementId::fmt: no tag load")?;
    let mut table = None;
    let mut base = None;
    for (k, &i) in w.iter().enumerate().skip(tag_load) {
        let pc = fmt + 4 * k;
        if let Some((rd, page)) = decode_adrp(i, pc) {
            if let Some((_, rn, imm)) = w.get(k + 1).and_then(|&n| decode_add_imm(n)) {
                if rn == rd && table.is_none() {
                    table = Some(page + imm);
                }
            }
        } else if let Some((_, a)) = decode_adr(i, pc) {
            base = Some(a);
        }
    }
    let (table, base) = (table.ok_or("ElementId::fmt: no jump table")?, base.ok_or("ElementId::fmt: no case base")?);
    let range = fmt..fmt + len;
    let mut cases: Vec<(u8, Vec<(usize, usize)>)> = vec![];
    for tag in 0..32u8 {
        let Some(b) = code.byte(table + tag as usize) else { break };
        let at = base + 4 * b as usize;
        if !range.contains(&at) {
            break;
        }
        cases.push((tag, case_pairs(code, at, &range)));
    }
    if cases.len() < 3 {
        return Err(format!("ElementId::fmt: only {} variants", cases.len()));
    }
    let thunk = |f: usize| is_shared_string_thunk(code, f, shared_fmt);
    let names: Vec<_> = cases.iter().filter(|(_, p)| p.len() == 1 && thunk(p[0].1)).collect();
    let [(name_tag, np)] = names.as_slice() else {
        return Err(format!("ElementId::fmt: {} Name-like variants", names.len()));
    };
    // NamedInteger: (string, other) where `other` also formats a single-payload
    // variant (that one is Integer)
    let mut found = None;
    for (t, p) in &cases {
        if p.len() != 2 {
            continue;
        }
        let (s, o) = if thunk(p[0].1) { (p[0], p[1]) } else if thunk(p[1].1) { (p[1], p[0]) } else { continue };
        let ints: Vec<_> = cases.iter().filter(|(_, q)| q.len() == 1 && q[0].1 == o.1).collect();
        if let [(it, q)] = ints.as_slice() {
            if found.is_some() {
                return Err("ElementId::fmt: several NamedInteger-like variants".into());
            }
            found = Some((*t, s.0, o.0, *it, q[0].0));
        }
    }
    let (nt, nso, nio, it, io) = found.ok_or("ElementId::fmt: no NamedInteger/Integer variants")?;
    let fits = |o: usize, n: usize| o >= 1 && o + n <= size;
    if !(fits(np[0].0, 24) && fits(nso, 24) && fits(nio, 8) && fits(io, 8)) {
        return Err(format!("ElementId::fmt: payload offsets outside a {size}-byte ElementId"));
    }
    Ok(ElementIdAbi {
        size,
        name_tag: *name_tag,
        name_off: np[0].0,
        int_tag: it,
        int_off: io,
        named_int_tag: nt,
        named_int_name_off: nso,
        named_int_int_off: nio,
        variants: cases.len() as u8,
    })
}

/// A decoded `ElementId`, still pointing into Phoenix memory for strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RawId<'a> {
    Name(StrRef<'a>),
    Integer(u64),
    NamedInteger(StrRef<'a>, u64),
    Other(u8),
}

impl ElementIdAbi {
    pub fn classify<'a>(&self, s: &SharedStringAbi, b: &'a [u8]) -> Option<RawId<'a>> {
        if b.len() < self.size {
            return None;
        }
        let tag = b[0];
        if tag >= self.variants {
            return None;
        }
        let u64_at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
        Some(if tag == self.name_tag {
            RawId::Name(s.classify(&b[self.name_off..self.name_off + s.size])?)
        } else if tag == self.int_tag {
            RawId::Integer(u64_at(self.int_off))
        } else if tag == self.named_int_tag {
            RawId::NamedInteger(s.classify(&b[self.named_int_name_off..self.named_int_name_off + s.size])?, u64_at(self.named_int_int_off))
        } else {
            RawId::Other(tag)
        })
    }
}
