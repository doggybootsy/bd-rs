//! Minimal AArch64 decoding: just enough to find code references and to
//! relocate PC-relative instructions when building hook trampolines.

#[inline]
fn sext(v: u64, bits: u32) -> i64 {
	let s = 64 - bits;
	((v << s) as i64) >> s
}

#[inline]
pub fn read(code: &[u8], i: usize) -> u32 {
	u32::from_le_bytes(code[i..i + 4].try_into().unwrap())
}

/// `ADRP Xd, label` -> (rd, page)
pub fn decode_adrp(insn: u32, pc: usize) -> Option<(u32, usize)> {
	if insn & 0x9f00_0000 != 0x9000_0000 {
		return None;
	}
	let immlo = ((insn >> 29) & 3) as u64;
	let immhi = ((insn >> 5) & 0x7ffff) as u64;
	let imm = sext((immhi << 2) | immlo, 21) << 12;
	Some((insn & 0x1f, ((pc as i64 & !0xfff) + imm) as usize))
}

/// `ADR Xd, label` -> (rd, addr)
pub fn decode_adr(insn: u32, pc: usize) -> Option<(u32, usize)> {
	if insn & 0x9f00_0000 != 0x1000_0000 {
		return None;
	}
	let immlo = ((insn >> 29) & 3) as u64;
	let immhi = ((insn >> 5) & 0x7ffff) as u64;
	let imm = sext((immhi << 2) | immlo, 21);
	Some((insn & 0x1f, (pc as i64 + imm) as usize))
}

/// `ADD Xd, Xn, #imm` (64-bit, no shift) -> (rd, rn, imm)
pub fn decode_add_imm(insn: u32) -> Option<(u32, u32, usize)> {
	if insn & 0xffc0_0000 != 0x9100_0000 {
		return None;
	}
	Some((insn & 0x1f, (insn >> 5) & 0x1f, ((insn >> 10) & 0xfff) as usize))
}

/// `LDR Xt, [Xn, #imm]` (64-bit unsigned offset) -> (rt, rn, byte offset)
pub fn decode_ldr_x_uimm(insn: u32) -> Option<(u32, u32, usize)> {
	if insn & 0xffc0_0000 != 0xf940_0000 {
		return None;
	}
	Some((insn & 0x1f, (insn >> 5) & 0x1f, (((insn >> 10) & 0xfff) as usize) << 3))
}

/// `LDRB Wt, [Xn, #imm]` (unsigned offset) -> (rt, rn, byte offset)
pub fn decode_ldrb_uimm(insn: u32) -> Option<(u32, u32, usize)> {
	if insn & 0xffc0_0000 != 0x3940_0000 {
		return None;
	}
	Some((insn & 0x1f, (insn >> 5) & 0x1f, ((insn >> 10) & 0xfff) as usize))
}

/// `CMP Wn, #imm` (`SUBS WZR, Wn, #imm`, no shift) -> (rn, imm)
pub fn decode_cmp_w_imm(insn: u32) -> Option<(u32, u32)> {
	if insn & 0xffc0_001f != 0x7100_001f {
		return None;
	}
	Some(((insn >> 5) & 0x1f, (insn >> 10) & 0xfff))
}

/// `MOV Xd, Xm` (`ORR Xd, XZR, Xm`) -> (rd, rm)
pub fn decode_mov_x(insn: u32) -> Option<(u32, u32)> {
	if insn & 0xffe0_ffe0 != 0xaa00_03e0 {
		return None;
	}
	Some((insn & 0x1f, (insn >> 16) & 0x1f))
}

/// TBZ/TBNZ -> (rt, bit)
pub fn decode_tb_bit(insn: u32) -> Option<(u32, u32)> {
	if insn & 0x7e00_0000 != 0x3600_0000 {
		return None;
	}
	Some((insn & 0x1f, ((insn >> 31) << 5) | ((insn >> 19) & 0x1f)))
}

/// `B` / `BL` -> (is_bl, target)
pub fn decode_b(insn: u32, pc: usize) -> Option<(bool, usize)> {
	let op = insn & 0xfc00_0000;
	if op != 0x1400_0000 && op != 0x9400_0000 {
		return None;
	}
	let imm = sext((insn & 0x03ff_ffff) as u64, 26) << 2;
	Some((op == 0x9400_0000, (pc as i64 + imm) as usize))
}

/// Conditional branches with 19-bit offset: B.cond, CBZ/CBNZ. Returns target.
pub fn decode_cond19(insn: u32, pc: usize) -> Option<usize> {
	let is_bcond = insn & 0xff00_0010 == 0x5400_0000;
	let is_cbz = insn & 0x7e00_0000 == 0x3400_0000;
	if !is_bcond && !is_cbz {
		return None;
	}
	let imm = sext(((insn >> 5) & 0x7ffff) as u64, 19) << 2;
	Some((pc as i64 + imm) as usize)
}

/// TBZ/TBNZ (14-bit offset). Returns target.
pub fn decode_tb(insn: u32, pc: usize) -> Option<usize> {
	if insn & 0x7e00_0000 != 0x3600_0000 {
		return None;
	}
	let imm = sext(((insn >> 5) & 0x3fff) as u64, 14) << 2;
	Some((pc as i64 + imm) as usize)
}

/// LDR (literal) family: LDR Wt/Xt, LDRSW, LDR St/Dt/Qt, PRFM.
pub fn is_ldr_literal(insn: u32) -> bool {
	insn & 0x3b00_0000 == 0x1800_0000
}

/// Find instructions in `code` (at runtime address `base`) that materialise
/// `target` via `ADRP+ADD`, `ADRP+LDR` or `ADR`. Returns the address of the
/// instruction that completes the reference.
pub fn find_code_refs(code: &[u8], base: usize, target: usize) -> Vec<usize> {
	find_code_refs_in(code, base, target..target + 1).into_iter().map(|(at, _)| at).collect()
}

/// Like [`find_code_refs`] but accepts any target inside `range`.
/// Returns `(instruction address, referenced address)`.
///
/// Useful for Rust >= 1.9x `fmt::Arguments` templates, where a literal is
/// stored inline after a length prefix and code points at the template start.
pub fn find_code_refs_in(code: &[u8], base: usize, range: std::ops::Range<usize>) -> Vec<(usize, usize)> {
	const WINDOW: usize = 8;
	let first_page = range.start & !0xfff;
	let last_page = (range.end - 1) & !0xfff;
	let mut out = Vec::new();
	let n = code.len() / 4;
	for i in 0..n {
		let pc = base + i * 4;
		let insn = read(code, i * 4);
		if let Some((_, a)) = decode_adr(insn, pc) {
			if range.contains(&a) {
				out.push((pc, a));
			}
			continue;
		}
		let Some((rd, page)) = decode_adrp(insn, pc) else { continue };
		if page < first_page || page > last_page {
			continue;
		}
		for j in i + 1..(i + 1 + WINDOW).min(n) {
			let next = read(code, j * 4);
			let hit = decode_add_imm(next)
				.filter(|&(_, rn, _)| rn == rd)
				.map(|(_, _, imm)| page + imm)
				.or_else(|| decode_ldr_x_uimm(next).filter(|&(_, rn, _)| rn == rd).map(|(_, _, off)| page + off));
			if let Some(t) = hit {
				if range.contains(&t) {
					out.push((base + j * 4, t));
				}
				break;
			}
		}
	}
	out
}
