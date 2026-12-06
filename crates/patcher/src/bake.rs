//! Bake hook sites into a Phoenix executable.
//!
//! For every function the runtime hooks (learned by a plan run, see
//! `betterdiscord::hook::plan_begin`), the function's first 12 bytes become
//! `adrp x16, D; add x16, x16, D; br x16`, where `D` is the site's
//! dispatcher in a new `__BD_TEXT` segment:
//!
//! ```text
//! D:  adrp x16, slot ; ldr x16, [x16, slot] ; cbz x16, O ; br x16
//! O:  <the 3 replaced instructions, PC-relative ones re-encoded>
//!     adrp x16, T+12 ; add x16, x16, T+12 ; br x16
//! ```
//!
//! Slots live in a new zero-filled `__BD_DATA` segment. The runtime hooks a
//! site by storing its stub's address in the slot; while a slot is 0 the
//! function runs as before. A table in `__BD_TEXT,__bd_sites` lists every
//! site (target, original `O`, slot, dispatcher, replaced bytes), so the
//! runtime finds them by section name.
//!
//! The two segments go between `__DATA` and `__LINKEDIT` (which moves up by
//! the new code's size, with every load command that points into it). The
//! chained-fixups table gets two more (empty) segment entries. The code
//! signature is dropped: the caller re-signs.
//!
//! Everything is addressed PC-relatively inside the image, so nothing here
//! needs a fixup and ASLR is unaffected.

use anyhow::{Context, Result, bail, ensure};
use std::path::Path;

pub const SITE_LEN: usize = 12;
const SITES_MAGIC: &[u8; 8] = b"BDSITES1";
const SITES_HEADER: usize = 16;
const SITE_ENTRY: usize = 48;
const PAGE: u64 = 0x4000;

const MH_MAGIC_64: u32 = 0xfeed_facf;
const LC_SEGMENT_64: u32 = 0x19;
const LC_SYMTAB: u32 = 0x2;
const LC_DYSYMTAB: u32 = 0xb;
const LC_CODE_SIGNATURE: u32 = 0x1d;
const LC_DYLD_INFO: u32 = 0x22;
const LC_DYLD_INFO_ONLY: u32 = 0x8000_0022;
const LC_DYLD_CHAINED_FIXUPS: u32 = 0x8000_0034;
/// linkedit_data_command types (`dataoff` at +8)
const LINKEDIT_DATA: &[u32] = &[
	0x1d,        // LC_CODE_SIGNATURE
	0x1e,        // LC_SEGMENT_SPLIT_INFO
	0x26,        // LC_FUNCTION_STARTS
	0x29,        // LC_DATA_IN_CODE
	0x2b,        // LC_DYLIB_CODE_SIGN_DRS
	0x2e,        // LC_LINKER_OPTIMIZATION_HINT
	0x36,        // LC_ATOM_INFO
	0x8000_0033, // LC_DYLD_EXPORTS_TRIE
	0x8000_0034, // LC_DYLD_CHAINED_FIXUPS
];

const X16: u32 = 16;
const X17: u32 = 17;

#[derive(Debug, Default)]
pub struct Report {
	pub baked: usize,
	/// (target vmaddr, why it was left to the runtime)
	pub skipped: Vec<(u64, String)>,
}

fn u32_at(b: &[u8], o: usize) -> u32 {
	u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], o: usize) -> u64 {
	u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn put32(b: &mut [u8], o: usize, v: u32) {
	b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(b: &mut [u8], o: usize, v: u64) {
	b[o..o + 8].copy_from_slice(&v.to_le_bytes());
}
fn name16(b: &[u8]) -> &[u8] {
	let n = &b[..16];
	&n[..n.iter().position(|&c| c == 0).unwrap_or(16)]
}
fn fixed16(s: &str) -> [u8; 16] {
	let mut n = [0u8; 16];
	n[..s.len()].copy_from_slice(s.as_bytes());
	n
}

// ---------------------------------------------------------------- encoding

fn adrp(rd: u32, pc: u64, target: u64) -> Result<u32> {
	let d = (target >> 12) as i64 - (pc >> 12) as i64;
	ensure!((-(1 << 20)..1 << 20).contains(&d), "adrp out of range ({pc:#x} → {target:#x})");
	let imm = d as u32;
	Ok(0x9000_0000 | ((imm & 3) << 29) | (((imm >> 2) & 0x7ffff) << 5) | rd)
}
fn add_lo12(rd: u32, rn: u32, target: u64) -> u32 {
	0x9100_0000 | (((target & 0xfff) as u32) << 10) | (rn << 5) | rd
}
fn ldr_x_lo12(rt: u32, rn: u32, target: u64) -> u32 {
	0xf940_0000 | ((((target & 0xfff) / 8) as u32) << 10) | (rn << 5) | rt
}
fn br(rn: u32) -> u32 {
	0xd61f_0000 | (rn << 5)
}
fn blr(rn: u32) -> u32 {
	0xd63f_0000 | (rn << 5)
}
fn b(off: i64) -> u32 {
	0x1400_0000 | (((off / 4) as u32) & 0x03ff_ffff)
}
fn cbz_x(rt: u32, off: i64) -> u32 {
	0xb400_0000 | ((((off / 4) as u32) & 0x7ffff) << 5) | rt
}

fn sext(v: u64, bits: u32) -> i64 {
	((v << (64 - bits)) as i64) >> (64 - bits)
}

/// Code being emitted at `base`.
struct Emit {
	base: u64,
	w: Vec<u32>,
}
impl Emit {
	fn pc(&self) -> u64 {
		self.base + 4 * self.w.len() as u64
	}
	/// `adrp r; add r` → r = `target`
	fn addr(&mut self, r: u32, target: u64) -> Result<()> {
		let i = adrp(r, self.pc(), target)?;
		self.w.push(i);
		self.w.push(add_lo12(r, r, target));
		Ok(())
	}
	fn jump(&mut self, r: u32, target: u64) -> Result<()> {
		self.addr(r, target)?;
		self.w.push(br(r));
		Ok(())
	}
}

/// Re-encode the instruction that was at `pc` for its new place in `e`.
fn relocate(e: &mut Emit, insn: u32, pc: u64) -> Result<()> {
	if insn & 0x9f00_0000 == 0x9000_0000 {
		// adrp
		let rd = insn & 0x1f;
		let imm = sext((((insn >> 5) & 0x7ffff) << 2 | ((insn >> 29) & 3)) as u64, 21);
		let page = ((pc & !0xfff) as i64 + (imm << 12)) as u64;
		let i = adrp(rd, e.pc(), page)?;
		e.w.push(i);
	} else if insn & 0x9f00_0000 == 0x1000_0000 {
		// adr
		let rd = insn & 0x1f;
		let imm = sext((((insn >> 5) & 0x7ffff) << 2 | ((insn >> 29) & 3)) as u64, 21);
		e.addr(rd, (pc as i64 + imm) as u64)?;
	} else if insn & 0x7c00_0000 == 0x1400_0000 {
		// b / bl
		let dst = (pc as i64 + sext((insn & 0x03ff_ffff) as u64, 26) * 4) as u64;
		if insn >> 31 == 1 {
			e.addr(X17, dst)?;
			e.w.push(blr(X17));
		} else {
			e.jump(X17, dst)?;
		}
	} else if insn & 0xff00_0010 == 0x5400_0000 || insn & 0x7e00_0000 == 0x3400_0000 {
		// b.cond / cbz / cbnz: taken → +8 (a far jump), else skip it
		let dst = (pc as i64 + sext(((insn >> 5) & 0x7ffff) as u64, 19) * 4) as u64;
		e.w.push((insn & !(0x7ffff << 5)) | (2 << 5));
		e.w.push(b(16));
		e.jump(X17, dst)?;
	} else if insn & 0x7e00_0000 == 0x3600_0000 {
		// tbz / tbnz
		let dst = (pc as i64 + sext(((insn >> 5) & 0x3fff) as u64, 14) * 4) as u64;
		e.w.push((insn & !(0x3fff << 5)) | (2 << 5));
		e.w.push(b(16));
		e.jump(X17, dst)?;
	} else if insn & 0x3b00_0000 == 0x1800_0000 {
		// ldr (literal)
		let rt = insn & 0x1f;
		let addr = (pc as i64 + sext(((insn >> 5) & 0x7ffff) as u64, 19) * 4) as u64;
		if insn & (1 << 26) != 0 {
			bail!("SIMD literal load {insn:#010x}");
		}
		let load = match insn >> 30 {
			0 => 0xb940_0000,   // ldr wt, [xt]
			1 => 0xf940_0000,   // ldr xt, [xt]
			2 => 0xb980_0000,   // ldrsw xt, [xt]
			_ => return Ok(()), // prfm: drop
		};
		e.addr(rt, addr)?;
		e.w.push(load | (rt << 5) | rt);
	} else {
		e.w.push(insn);
	}
	Ok(())
}

/// Register to jump back with: x16, or x17 if a replaced instruction names
/// x16 as its destination (then the value must survive), or none.
fn back_reg(insns: &[u32]) -> Option<u32> {
	[X16, X17].into_iter().find(|&r| insns.iter().all(|&i| i & 0x1f != r))
}

/// The site jump at `target` to `dispatch`.
fn site_jump(target: u64, dispatch: u64) -> Result<[u32; 3]> {
	Ok([adrp(X16, target, dispatch)?, add_lo12(X16, X16, dispatch), br(X16)])
}

/// The dispatcher for `target` (whose replaced instructions are `insns`) at
/// `base`, using `slot`. Returns its words and the address of its original.
fn dispatcher(base: u64, target: u64, insns: [u32; 3], slot: u64) -> Result<(Vec<u32>, u64)> {
	let back = back_reg(&insns).context("replaced instructions write x16 and x17")?;
	let mut e = Emit { base, w: vec![] };
	let i = adrp(X16, e.pc(), slot)?;
	e.w.push(i);
	e.w.push(ldr_x_lo12(X16, X16, slot));
	e.w.push(cbz_x(X16, 8));
	e.w.push(br(X16));
	let original = e.pc();
	for (k, &insn) in insns.iter().enumerate() {
		relocate(&mut e, insn, target + 4 * k as u64)?;
	}
	e.jump(back, target + SITE_LEN as u64)?;
	Ok((e.w, original))
}

// ---------------------------------------------------------------- Mach-O

struct Seg {
	cmd_off: usize,
	name: Vec<u8>,
	vmaddr: u64,
	fileoff: u64,
	filesize: u64,
}

/// Bake sites for `targets` (vmaddrs) into the executable at `path`.
pub fn bake_file(path: &Path, targets: &[u64]) -> Result<Report> {
	let file = std::fs::read(path).with_context(|| format!("read {path:?}"))?;
	let (out, report) = bake(&file, targets)?;
	let tmp = path.with_extension("bd-bake");
	std::fs::write(&tmp, &out).with_context(|| format!("write {tmp:?}"))?;
	let perms = std::fs::metadata(path)?.permissions();
	std::fs::set_permissions(&tmp, perms)?;
	std::fs::rename(&tmp, path)?;
	Ok(report)
}

/// [`bake_file`] on bytes.
pub fn bake(file: &[u8], targets: &[u64]) -> Result<(Vec<u8>, Report)> {
	ensure!(file.len() > 32 && u32_at(file, 0) == MH_MAGIC_64, "not a thin 64-bit Mach-O");
	let ncmds = u32_at(file, 16) as usize;
	let sizeofcmds = u32_at(file, 20) as usize;
	let mut segs: Vec<Seg> = vec![];
	let mut cmds: Vec<(usize, u32, usize)> = vec![]; // (offset, cmd, size)
	let mut min_sect_off = usize::MAX;
	let mut off = 32;
	for _ in 0..ncmds {
		let cmd = u32_at(file, off);
		let size = u32_at(file, off + 4) as usize;
		ensure!(size >= 8 && off + size <= 32 + sizeofcmds, "bad load command at {off:#x}");
		if cmd == LC_SEGMENT_64 {
			segs.push(Seg {
				cmd_off: off,
				name: name16(&file[off + 8..]).to_vec(),
				vmaddr: u64_at(file, off + 24),
				fileoff: u64_at(file, off + 40),
				filesize: u64_at(file, off + 48),
			});
			for s in 0..u32_at(file, off + 64) as usize {
				let so = off + 72 + s * 80;
				let fo = u32_at(file, so + 48) as usize;
				if fo != 0 {
					min_sect_off = min_sect_off.min(fo);
				}
			}
		}
		cmds.push((off, cmd, size));
		off += size;
	}
	if segs.iter().any(|s| s.name == b"__BD_TEXT") {
		bail!("sites are already baked into this executable");
	}
	let li = segs.len() - 1;
	let le = &segs[li];
	ensure!(le.name == b"__LINKEDIT", "the last segment isn't __LINKEDIT");
	ensure!(le.fileoff + le.filesize == file.len() as u64, "__LINKEDIT doesn't end the file");
	ensure!(le.fileoff % PAGE == 0 && le.vmaddr % PAGE == 0, "__LINKEDIT isn't page aligned");
	let text = segs.iter().find(|s| s.name == b"__TEXT").context("no __TEXT")?;
	ensure!(text.fileoff == 0, "__TEXT doesn't start the file");
	let text_file = |vm: u64| (vm - text.vmaddr) as usize;

	// ---- sites
	let mut want: Vec<u64> = targets.to_vec();
	want.sort_unstable();
	want.dedup();
	let mut report = Report::default();
	let mut chosen: Vec<(u64, [u32; 3])> = vec![];
	for &t in &want {
		let why = if t % 4 != 0 || t < text.vmaddr || t + SITE_LEN as u64 > text.vmaddr + text.filesize {
			Some("not in __TEXT".to_owned())
		} else if chosen.last().is_some_and(|&(p, _)| t < p + SITE_LEN as u64) {
			Some("overlaps the previous site".to_owned())
		} else {
			None
		};
		if let Some(why) = why {
			report.skipped.push((t, why));
			continue;
		}
		let o = text_file(t);
		let insns = [u32_at(file, o), u32_at(file, o + 4), u32_at(file, o + 8)];
		chosen.push((t, insns));
	}

	// new segments go where __LINKEDIT was
	let bd_text_vm = le.vmaddr;
	let table_len = SITES_HEADER + chosen.len() * SITE_ENTRY;
	let code_off = table_len.next_multiple_of(16) as u64;
	let bd_data_len = (chosen.len() as u64 * 8).max(8);
	// dispatchers: 4 + ≤ 3×5 (relocations) + 3 words, padded to 4
	let max_words = 4 + 15 + 3 + 3;
	let bd_text_size = (code_off + (chosen.len() * max_words * 4) as u64).next_multiple_of(PAGE);
	let bd_data_vm = bd_text_vm + bd_text_size;
	let bd_data_size = bd_data_len.next_multiple_of(PAGE);
	let new_le_vm = bd_data_vm + bd_data_size;

	let mut seg_bytes = vec![0u8; bd_text_size as usize];
	let mut code: Vec<u32> = vec![];
	let mut entries: Vec<[u8; SITE_ENTRY]> = vec![];
	let mut patches: Vec<(usize, [u32; 3])> = vec![];
	for &(t, insns) in &chosen {
		let slot = bd_data_vm + 8 * entries.len() as u64;
		let at = bd_text_vm + code_off + 4 * code.len() as u64;
		let built = dispatcher(at, t, insns, slot).and_then(|(w, orig)| Ok((w, orig, site_jump(t, at)?)));
		let (words, original, jump) = match built {
			Ok(x) => x,
			Err(e) => {
				report.skipped.push((t, e.to_string()));
				continue;
			}
		};
		code.extend(&words);
		while code.len() % 4 != 0 {
			code.push(0xd420_0000); // brk #0 between dispatchers
		}
		let mut e = [0u8; SITE_ENTRY];
		put64(&mut e, 0, t);
		put64(&mut e, 8, original);
		put64(&mut e, 16, slot);
		put64(&mut e, 24, at);
		for (k, w) in insns.iter().enumerate() {
			put32(&mut e, 32 + 4 * k, *w);
		}
		entries.push(e);
		patches.push((text_file(t), jump));
	}
	report.baked = entries.len();
	seg_bytes[..8].copy_from_slice(SITES_MAGIC);
	put32(&mut seg_bytes, 8, entries.len() as u32);
	put32(&mut seg_bytes, 12, SITE_ENTRY as u32);
	for (i, e) in entries.iter().enumerate() {
		let o = SITES_HEADER + i * SITE_ENTRY;
		seg_bytes[o..o + SITE_ENTRY].copy_from_slice(e);
	}
	for (i, w) in code.iter().enumerate() {
		put32(&mut seg_bytes, code_off as usize + 4 * i, *w);
	}
	let code_len = (code.len() * 4) as u64;
	ensure!(code_off + code_len <= bd_text_size, "dispatchers overflow __BD_TEXT");

	// ---- __LINKEDIT: drop the signature, move up, append the new fixups table
	let old_le_off = le.fileoff as usize;
	let delta = bd_text_size;
	let new_le_off = old_le_off as u64 + delta;
	let mut le_end = file.len();
	for &(o, cmd, _) in &cmds {
		if cmd == LC_CODE_SIGNATURE {
			let d = u32_at(file, o + 8) as usize;
			if d + u32_at(file, o + 12) as usize == file.len() && d >= old_le_off {
				le_end = d;
			}
		}
	}
	let mut linkedit = file[old_le_off..le_end].to_vec();
	let mut fixups: Option<(u32, u32)> = None; // new (dataoff, datasize)
	for &(o, cmd, _) in &cmds {
		if cmd == LC_DYLD_CHAINED_FIXUPS {
			let d = u32_at(file, o + 8) as usize;
			let n = u32_at(file, o + 12) as usize;
			let blob = grow_fixups(&file[d..d + n], li, 2)?;
			while linkedit.len() % 8 != 0 {
				linkedit.push(0);
			}
			fixups = Some(((new_le_off as usize + linkedit.len()) as u32, blob.len() as u32));
			linkedit.extend(blob);
		}
	}

	// ---- load commands
	let mut lc: Vec<u8> = vec![];
	let mut n = 0u32;
	for &(o, cmd, size) in &cmds {
		let mut c = file[o..o + size].to_vec();
		let shift = |c: &mut [u8], at: usize| {
			let v = u32_at(c, at);
			if v != 0 && v as usize >= old_le_off {
				put32(c, at, (v as u64 + delta) as u32);
			}
		};
		match cmd {
			LC_CODE_SIGNATURE => continue,
			LC_SEGMENT_64 if o == segs[li].cmd_off => {
				lc.extend(segment_cmd(
					"__BD_TEXT",
					bd_text_vm,
					bd_text_size,
					old_le_off as u64,
					bd_text_size,
					5,
					&[
						("__bd_sites", bd_text_vm, table_len as u64, old_le_off as u32, 3, 0),
						(
							"__bd_text",
							bd_text_vm + code_off,
							code_len,
							(old_le_off as u64 + code_off) as u32,
							2,
							0x8000_0400,
						),
					],
				));
				lc.extend(segment_cmd(
					"__BD_DATA",
					bd_data_vm,
					bd_data_size,
					new_le_off,
					0,
					3,
					&[(
						"__bd_slots",
						bd_data_vm,
						bd_data_len,
						0,
						3,
						0x1, // S_ZEROFILL
					)],
				));
				n += 2;
				put64(&mut c, 24, new_le_vm);
				put64(&mut c, 32, (linkedit.len() as u64).next_multiple_of(PAGE));
				put64(&mut c, 40, new_le_off);
				put64(&mut c, 48, linkedit.len() as u64);
			}
			LC_SYMTAB => {
				shift(&mut c, 8);
				shift(&mut c, 16);
			}
			LC_DYSYMTAB => {
				for at in [32, 40, 48, 56, 64, 72] {
					shift(&mut c, at);
				}
			}
			LC_DYLD_INFO | LC_DYLD_INFO_ONLY => {
				for at in [8, 16, 24, 32, 40] {
					shift(&mut c, at);
				}
			}
			LC_DYLD_CHAINED_FIXUPS => {
				let (d, s) = fixups.unwrap();
				put32(&mut c, 8, d);
				put32(&mut c, 12, s);
			}
			c_ if LINKEDIT_DATA.contains(&c_) => shift(&mut c, 8),
			_ => {}
		}
		lc.extend(c);
		n += 1;
	}
	ensure!(
		32 + lc.len() <= min_sect_off,
		"not enough header padding for two segments ({} bytes free, need {})",
		min_sect_off.saturating_sub(32 + sizeofcmds),
		lc.len() - sizeofcmds
	);

	// ---- assemble
	let mut out = Vec::with_capacity(file.len() + delta as usize + 4096);
	out.extend_from_slice(&file[..old_le_off]);
	put32(&mut out, 16, n);
	put32(&mut out, 20, lc.len() as u32);
	let end = 32 + sizeofcmds.max(lc.len());
	out[32..end].fill(0);
	out[32..32 + lc.len()].copy_from_slice(&lc);
	for (o, jump) in patches {
		for (k, w) in jump.iter().enumerate() {
			put32(&mut out, o + 4 * k, *w);
		}
	}
	out.extend_from_slice(&seg_bytes);
	out.extend_from_slice(&linkedit);
	Ok((out, report))
}

/// An `LC_SEGMENT_64` with its sections: (name, addr, size, offset, align, flags).
fn segment_cmd(name: &str, vm: u64, vmsize: u64, fileoff: u64, filesize: u64, prot: u32, sects: &[(&str, u64, u64, u32, u32, u32)]) -> Vec<u8> {
	let mut c = vec![0u8; 72 + 80 * sects.len()];
	put32(&mut c, 0, LC_SEGMENT_64);
	let len = c.len() as u32;
	put32(&mut c, 4, len);
	c[8..24].copy_from_slice(&fixed16(name));
	put64(&mut c, 24, vm);
	put64(&mut c, 32, vmsize);
	put64(&mut c, 40, fileoff);
	put64(&mut c, 48, filesize);
	put32(&mut c, 56, prot);
	put32(&mut c, 60, prot);
	put32(&mut c, 64, sects.len() as u32);
	for (i, &(sn, addr, size, off, align, flags)) in sects.iter().enumerate() {
		let s = 72 + 80 * i;
		c[s..s + 16].copy_from_slice(&fixed16(sn));
		c[s + 16..s + 32].copy_from_slice(&fixed16(name));
		put64(&mut c, s + 32, addr);
		put64(&mut c, s + 40, size);
		put32(&mut c, s + 48, off);
		put32(&mut c, s + 52, align);
		put32(&mut c, s + 64, flags);
	}
	c
}

/// The chained-fixups table with `add` empty segment entries inserted before
/// segment `at` (the old `__LINKEDIT`): `dyld_chained_starts_in_image` has
/// one entry per segment, and everything after the array moves down.
fn grow_fixups(blob: &[u8], at: usize, add: usize) -> Result<Vec<u8>> {
	ensure!(blob.len() >= 28, "chained fixups header too short");
	let starts = u32_at(blob, 4) as usize;
	let count = u32_at(blob, starts) as usize;
	if count <= at {
		// (no entry for __LINKEDIT: the new segments are past the table too)
		return Ok(blob.to_vec());
	}
	let ins = starts + 4 + 4 * at;
	let grow = 4 * add;
	ensure!(grow % 8 == 0, "fixups must grow by a multiple of 8");
	let mut out = Vec::with_capacity(blob.len() + grow);
	out.extend_from_slice(&blob[..ins]);
	out.extend(std::iter::repeat_n(0u8, grow));
	out.extend_from_slice(&blob[ins..]);
	put32(&mut out, starts, (count + add) as u32);
	for i in 0..count + add {
		let o = starts + 4 + 4 * i;
		let v = u32_at(&out, o) as usize;
		if v != 0 && starts + v >= ins {
			put32(&mut out, o, (v + grow) as u32);
		}
	}
	for h in [8, 12] {
		let v = u32_at(&out, h) as usize;
		if v >= ins {
			put32(&mut out, h, (v + grow) as u32);
		}
	}
	Ok(out)
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Decode an `adrp`'s page and an `add`'s low 12 bits.
	fn adrp_page(insn: u32, pc: u64) -> u64 {
		let imm = sext((((insn >> 5) & 0x7ffff) << 2 | ((insn >> 29) & 3)) as u64, 21);
		((pc & !0xfff) as i64 + (imm << 12)) as u64
	}

	#[test]
	fn site_jump_reaches_dispatcher() {
		let (t, d) = (0x1_0123_4568u64, 0x1_1454_0010u64);
		let j = site_jump(t, d).unwrap();
		assert_eq!(adrp_page(j[0], t) + ((j[1] >> 10) & 0xfff) as u64, d);
		assert_eq!(j[2], 0xd61f_0200);
	}

	#[test]
	fn dispatcher_plain_prologue() {
		// sub sp, sp, #0x90 ; stp x29, x30, [sp, #0x80] ; add x29, sp, #0x80
		let insns = [0xd102_43ff, 0xa908_7bfd, 0x9102_03fd];
		let (base, t, slot) = (0x1_1454_0100u64, 0x1_0000_4000u64, 0x1_1458_0008u64);
		let (w, orig) = dispatcher(base, t, insns, slot).unwrap();
		assert_eq!(adrp_page(w[0], base) + 8 * ((w[1] >> 10) & 0xfff) as u64, slot);
		assert_eq!(w[2], cbz_x(16, 8));
		assert_eq!(orig, base + 16);
		assert_eq!(&w[4..7], &insns);
		let back = base + 4 * 7;
		assert_eq!(adrp_page(w[7], back) + ((w[8] >> 10) & 0xfff) as u64, t + 12);
		assert_eq!(w[9], br(16));
	}

	#[test]
	fn relocates_adrp_and_bl() {
		let t = 0x1_0000_8000u64;
		// adrp x8, #+0x2000 (page t+0x2000) ; bl +0x100 ; nop
		let adrp_x8 = adrp(8, t, t + 0x2000).unwrap();
		let bl = 0x9400_0000 | 0x40;
		let insns = [adrp_x8, bl, 0xd503_201f];
		let base = 0x1_1454_0000u64;
		let (w, _) = dispatcher(base, t, insns, 0x1_1458_0000).unwrap();
		assert_eq!(adrp_page(w[4], base + 16), t + 0x2000);
		// bl → adrp x17; add x17; blr x17
		assert_eq!(adrp_page(w[5], base + 20) + ((w[6] >> 10) & 0xfff) as u64, t + 4 + 0x100);
		assert_eq!(w[7], blr(17));
	}

	#[test]
	fn back_register_avoids_written_x16() {
		assert_eq!(back_reg(&[0xd2800010]), Some(17)); // mov x16, #0
		assert_eq!(back_reg(&[0xd2800010, 0xd2800011]), None);
	}

	#[test]
	fn fixups_grow_before_linkedit() {
		// header (28) | starts: count 3, [0, 0x14, 0] | seg blob (8) | imports
		let mut b = vec![0u8; 28];
		put32(&mut b, 4, 28); // starts_offset
		put32(&mut b, 8, 28 + 16 + 8); // imports_offset
		b.extend(3u32.to_le_bytes());
		b.extend(0u32.to_le_bytes());
		b.extend(16u32.to_le_bytes());
		b.extend(0u32.to_le_bytes());
		b.extend([0xaa; 8]);
		b.extend([0xbb; 4]);
		let g = grow_fixups(&b, 2, 2).unwrap();
		assert_eq!(u32_at(&g, 28), 5);
		assert_eq!(u32_at(&g, 36), 24); // seg 1 moved by 8
		assert_eq!(&g[28 + 24..28 + 32], &[0xaa; 8]);
		assert_eq!(u32_at(&g, 8), 60);
		assert_eq!(&g[60..64], &[0xbb; 4]);
	}
}
