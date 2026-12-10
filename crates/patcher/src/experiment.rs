//! Force Phoenix's `2026-11-phoenix-app-access` experiment on, offline.
//!
//! Port of `patchPhoenixHost` (DiscordPhoenixPatcher, `src/lib/apk/native.ts`),
//! Mach-O only. No hardcoded offsets: the experiment name is a string literal
//! in `__TEXT`; the experiment table holds `&'static str` slots (pointer,
//! length) that point at it; the one function whose code references such a
//! slot is the evaluator, whose start comes from `LC_FUNCTION_STARTS`. Its
//! first instructions are replaced by "return `Some(true)`" (`1` in the low
//! byte of the return register).

use anyhow::{Context, Result, bail};
use std::collections::HashSet;
use std::path::Path;

pub const EXPERIMENT: &str = "2026-11-phoenix-app-access";

const MH_MAGIC_64: u32 = 0xfeed_facf;
const CPU_TYPE_X86_64: u32 = 0x0100_0007;
const CPU_TYPE_ARM64: u32 = 0x0100_000c;

const LC_SEGMENT_64: u32 = 0x19;
const LC_FUNCTION_STARTS: u32 = 0x26;
const LC_DYLD_EXPORTS_TRIE: u32 = 0x8000_0033;
const LC_DYLD_CHAINED_FIXUPS: u32 = 0x8000_0034;

const VM_PROT_EXECUTE: u32 = 4;
const S_ATTR_PURE_INSTRUCTIONS: u32 = 0x8000_0000;
const S_ATTR_SOME_INSTRUCTIONS: u32 = 0x0000_0400;
/// S_ZEROFILL, S_GB_ZEROFILL, S_THREAD_LOCAL_ZEROFILL: no file contents.
const ZEROFILL_TYPES: [u32; 3] = [0x1, 0xc, 0x12];

/// `mov w0, #1; ret`
pub(crate) const RETURN_TRUE_ARM64: &[u8] = &[0x20, 0x00, 0x80, 0x52, 0xc0, 0x03, 0x5f, 0xd6];
/// `mov al, 1; ret`
pub(crate) const RETURN_TRUE_X64: &[u8] = &[0xb0, 0x01, 0xc3];

/// Where the patch went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Patched {
	/// File offset of the evaluator function
	pub offset: usize,
	pub len: usize,
	/// Unslid vmaddr of the evaluator function
	pub address: u64,
}

/// Patch the thin Mach-O at `path` in place.
pub fn patch_file(path: &Path) -> Result<Patched> {
	let mut bytes = std::fs::read(path).with_context(|| format!("read {path:?}"))?;
	let patched = patch(&mut bytes).with_context(|| format!("patch {path:?}"))?;
	std::fs::write(path, &bytes).with_context(|| format!("write {path:?}"))?;
	Ok(patched)
}

/// Patch a thin 64-bit Mach-O held in memory.
pub fn patch(bytes: &mut [u8]) -> Result<Patched> {
	let macho = MachO::parse(bytes)?;
	let (return_true, references): (&[u8], fn(&Section, &[u8], &HashSet<u64>) -> Vec<CodeRange>) = match macho.cpu {
		CPU_TYPE_ARM64 => (RETURN_TRUE_ARM64, arm64_references),
		CPU_TYPE_X86_64 => (RETURN_TRUE_X64, x64_references),
		cpu => bail!("unsupported Phoenix host architecture: cputype {cpu:#x}"),
	};

	let code = macho.executable_section("__TEXT", "__text")?;
	let slots = macho.experiment_slots(bytes)?;
	let starts = macho.function_starts(bytes)?;
	let code_bytes = &bytes[code.offset..code.offset + code.size];

	let mut evaluator: Option<u64> = None;
	for reference in references(&code, code_bytes, &slots) {
		let start = function_for(&starts, &code, &reference, return_true.len())?;
		if evaluator.is_some_and(|e| e != start) {
			bail!("multiple Phoenix host functions reference {EXPERIMENT}");
		}
		evaluator = Some(start);
	}
	let Some(address) = evaluator else {
		bail!("no Phoenix host function references {EXPERIMENT}");
	};

	let offset = code.offset + (address - code.address) as usize;
	bytes[offset..offset + return_true.len()].copy_from_slice(return_true);
	Ok(Patched {
		offset,
		len: return_true.len(),
		address,
	})
}

#[derive(Debug, Clone, Copy)]
struct CodeRange {
	start: u64,
	end: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct Section {
	pub address: u64,
	/// File offset
	pub offset: usize,
	pub size: usize,
	executable: bool,
}

struct Segment {
	address: u64,
	offset: usize,
	size: usize,
	executable: bool,
	linkedit: bool,
}

pub(crate) struct MachO {
	pub cpu: u32,
	pub text_base: u64,
	segments: Vec<Segment>,
	/// "SEG,sect" → section
	sections: Vec<(String, Section)>,
	/// File range of `LC_FUNCTION_STARTS`
	function_starts: Option<(usize, usize)>,
	/// File range of `LC_DYLD_EXPORTS_TRIE`
	exports_trie: Option<(usize, usize)>,
	/// Chained-fixups pointer format (2 = `PTR_64`, 6 = `PTR_64_OFFSET`)
	pointer_format: Option<u16>,
}

fn u16_at(b: &[u8], o: usize) -> Result<u16> {
	Ok(u16::from_le_bytes(b.get(o..o + 2).context("truncated Mach-O")?.try_into()?))
}
fn u32_at(b: &[u8], o: usize) -> Result<u32> {
	Ok(u32::from_le_bytes(b.get(o..o + 4).context("truncated Mach-O")?.try_into()?))
}
fn u64_at(b: &[u8], o: usize) -> Result<u64> {
	Ok(u64::from_le_bytes(b.get(o..o + 8).context("truncated Mach-O")?.try_into()?))
}
fn name_at(b: &[u8], o: usize) -> Result<String> {
	let field = b.get(o..o + 16).context("truncated Mach-O")?;
	let end = field.iter().position(|&c| c == 0).unwrap_or(16);
	Ok(String::from_utf8_lossy(&field[..end]).into_owned())
}

impl MachO {
	pub(crate) fn parse(b: &[u8]) -> Result<MachO> {
		if b.len() < 32 || u32_at(b, 0)? != MH_MAGIC_64 {
			bail!("expected a thin 64-bit Mach-O executable");
		}
		let mut m = MachO {
			cpu: u32_at(b, 4)?,
			text_base: 0,
			segments: vec![],
			sections: vec![],
			function_starts: None,
			exports_trie: None,
			pointer_format: None,
		};
		let mut at = 32usize;
		for _ in 0..u32_at(b, 16)? {
			let cmd = u32_at(b, at)?;
			let size = u32_at(b, at + 4)? as usize;
			if size < 8 || at + size > b.len() {
				bail!("invalid Mach-O load command");
			}
			match cmd {
				LC_SEGMENT_64 => m.segment(b, at)?,
				LC_FUNCTION_STARTS => m.function_starts = Some((u32_at(b, at + 8)? as usize, u32_at(b, at + 12)? as usize)),
				LC_DYLD_EXPORTS_TRIE => m.exports_trie = Some((u32_at(b, at + 8)? as usize, u32_at(b, at + 12)? as usize)),
				LC_DYLD_CHAINED_FIXUPS => {
					let fixups = u32_at(b, at + 8)? as usize;
					let starts = fixups + u32_at(b, fixups + 4)? as usize;
					for seg in 0..u32_at(b, starts)? as usize {
						let off = u32_at(b, starts + 4 + seg * 4)? as usize;
						if off != 0 {
							m.pointer_format = Some(u16_at(b, starts + off + 6)?);
						}
					}
				}
				_ => {}
			}
			at += size;
		}
		if let Some(f) = m.pointer_format
			&& f != 2
			&& f != 6
		{
			bail!("unsupported Mach-O chained pointer format {f}");
		}
		Ok(m)
	}

	fn segment(&mut self, b: &[u8], at: usize) -> Result<()> {
		let name = name_at(b, at + 8)?;
		let address = u64_at(b, at + 24)?;
		let offset = u64_at(b, at + 40)? as usize;
		let size = u64_at(b, at + 48)? as usize;
		if offset.checked_add(size).is_none_or(|e| e > b.len()) {
			bail!("Mach-O segment is outside the file");
		}
		if name == "__TEXT" {
			self.text_base = address;
		}
		self.segments.push(Segment {
			address,
			offset,
			size,
			executable: u32_at(b, at + 60)? & VM_PROT_EXECUTE != 0,
			linkedit: name == "__LINKEDIT",
		});
		for s in 0..u32_at(b, at + 64)? as usize {
			let h = at + 72 + s * 80;
			let flags = u32_at(b, h + 64)?;
			if ZEROFILL_TYPES.contains(&(flags & 0xff)) {
				continue;
			}
			let section = Section {
				address: u64_at(b, h + 32)?,
				size: u64_at(b, h + 40)? as usize,
				offset: u32_at(b, h + 48)? as usize,
				executable: flags & (S_ATTR_PURE_INSTRUCTIONS | S_ATTR_SOME_INSTRUCTIONS) != 0,
			};
			if section.offset.checked_add(section.size).is_none_or(|e| e > b.len()) {
				bail!("Mach-O section is outside the file");
			}
			self.sections.push((format!("{},{}", name_at(b, h + 16)?, name_at(b, h)?), section));
		}
		Ok(())
	}

	pub(crate) fn executable_section(&self, seg: &str, name: &str) -> Result<Section> {
		let key = format!("{seg},{name}");
		match self.sections.iter().find(|(k, _)| *k == key) {
			Some((_, s)) if s.size != 0 && s.executable => Ok(s.clone()),
			_ => bail!("missing Mach-O section {key}"),
		}
	}

	/// Decode a pointer stored in the image (a chained rebase, or a plain value).
	fn decode_pointer(&self, value: u64) -> Option<u64> {
		let Some(format) = self.pointer_format else { return Some(value) };
		if value >> 63 != 0 {
			return None; // bind (import)
		}
		// the target is the low 36 bits; bits 36..44 are the top byte
		let target = (value & 0xf_ffff_ffff) | (((value >> 36) & 0xff) << 56);
		Some(if format == 6 { self.text_base.wrapping_add(target) } else { target })
	}

	/// vmaddrs of the `&'static str` slots (pointer, length) for [`EXPERIMENT`].
	fn experiment_slots(&self, b: &[u8]) -> Result<HashSet<u64>> {
		let name = EXPERIMENT.as_bytes();
		let mut strings = HashSet::new();
		// `__TEXT` on macOS; iOS keeps its literals in `__DATA*` sections
		for (_, s) in &self.sections {
			if s.executable || s.size == 0 {
				continue;
			}
			let data = &b[s.offset..s.offset + s.size];
			for i in memchr::memmem::find_iter(data, name) {
				strings.insert(s.address + i as u64);
			}
		}
		if strings.is_empty() {
			bail!("missing Phoenix host experiment {EXPERIMENT}");
		}

		let mut slots = HashSet::new();
		for seg in self.segments.iter().filter(|s| !s.executable && !s.linkedit && s.size != 0) {
			let data = &b[seg.offset..seg.offset + seg.size];
			// slots are 8-aligned in memory
			let first = ((8 - seg.address % 8) % 8) as usize;
			let mut off = first;
			while off + 16 <= data.len() {
				// length first: it's the cheap test
				if u64_at(data, off + 8)? == name.len() as u64 && self.decode_pointer(u64_at(data, off)?).is_some_and(|p| strings.contains(&p)) {
					slots.insert(seg.address + off as u64);
				}
				off += 8;
			}
		}
		if slots.is_empty() {
			bail!("missing Phoenix host table for experiment {EXPERIMENT}");
		}
		Ok(slots)
	}

	/// The `LC_DYLD_EXPORTS_TRIE` payload.
	pub(crate) fn exports_trie<'a>(&self, b: &'a [u8]) -> Option<&'a [u8]> {
		let (o, n) = self.exports_trie?;
		b.get(o..o.checked_add(n)?)
	}

	pub(crate) fn function_starts(&self, b: &[u8]) -> Result<Vec<u64>> {
		let (off, len) = self.function_starts.context("Phoenix host patching requires Mach-O function starts")?;
		let data = b.get(off..off + len).context("Mach-O function starts are outside the file")?;
		let mut starts = vec![];
		let mut address = self.text_base;
		let mut i = 0;
		while i < data.len() && data[i] != 0 {
			let (mut delta, mut shift) = (0u64, 0u32);
			loop {
				let byte = *data.get(i).context("truncated Mach-O function starts")?;
				i += 1;
				delta |= u64::from(byte & 0x7f).checked_shl(shift).context("bad function start delta")?;
				shift += 7;
				if byte & 0x80 == 0 {
					break;
				}
			}
			address += delta;
			starts.push(address);
		}
		Ok(starts)
	}
}

/// Start (vmaddr) of the function holding `reference`, checked to have room for the patch.
fn function_for(starts: &[u64], code: &Section, reference: &CodeRange, patch_size: usize) -> Result<u64> {
	let code_end = code.address + code.size as u64;
	let index = starts.partition_point(|&s| s <= reference.start);
	if index == 0 {
		bail!("Phoenix host experiment reference has no function boundary");
	}
	let start = starts[index - 1];
	let end = starts.get(index).copied().unwrap_or(code_end).min(code_end);
	if start < code.address || reference.end > end || start + patch_size as u64 > end {
		bail!("Phoenix host experiment reference is outside a patchable function");
	}
	Ok(start)
}

/// `ADRP` + `ADD`/`LDR` pairs addressing a slot.
fn arm64_references(code: &Section, bytes: &[u8], slots: &HashSet<u64>) -> Vec<CodeRange> {
	let word = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
	let mut out = vec![];
	let mut offset = 0;
	while offset + 8 <= bytes.len() {
		let ins = word(offset);
		let at = offset;
		offset += 4;
		if ins & 0x9f00_0000 != 0x9000_0000 {
			continue;
		}
		// ADRP forms the page address; a nearby ADD or LDR supplies the offset
		let immhi_lo = (((ins >> 5) & 0x7ffff) << 2) | ((ins >> 29) & 3);
		let pages = ((immhi_lo << 11) as i32 >> 11) as i64;
		let pc = code.address + at as u64;
		let page = (pc - pc % 4096).wrapping_add_signed(pages * 4096);
		let reg = ins & 31;
		let end = (at + 16).min(bytes.len() - 4);
		for next in (at + 4..=end).step_by(4) {
			let partner = word(next);
			if (partner >> 5) & 31 != reg {
				continue;
			}
			let disp = u64::from((partner >> 10) & 0xfff);
			let hit = match partner & 0xffc0_0000 {
				0x9100_0000 => slots.contains(&(page + disp)),
				0xf940_0000 => slots.contains(&(page + disp * 8)),
				_ => false,
			};
			if hit {
				out.push(CodeRange {
					start: pc,
					end: code.address + next as u64 + 4,
				});
				break;
			}
		}
	}
	out
}

/// RIP-relative `MOV r64, [rip+d]` / `LEA r64, [rip+d]` addressing a slot.
fn x64_references(code: &Section, bytes: &[u8], slots: &HashSet<u64>) -> Vec<CodeRange> {
	let mut out = vec![];
	for opcode in [0x8bu8, 0x8d] {
		let mut from = 1;
		while let Some(i) = bytes.get(from..).and_then(|s| memchr::memchr(opcode, s)).map(|i| i + from) {
			from = i + 1;
			if i + 6 > bytes.len() {
				break;
			}
			let prefix = bytes[i - 1];
			if (prefix != 0x48 && prefix != 0x4c) || bytes[i + 1] & 0xc7 != 5 {
				continue;
			}
			// RIP-relative addresses are based on the next instruction
			let pc = code.address + i as u64 - 1;
			let disp = i32::from_le_bytes(bytes[i + 2..i + 6].try_into().unwrap());
			if slots.contains(&(pc + 7).wrapping_add_signed(i64::from(disp))) {
				out.push(CodeRange { start: pc, end: pc + 7 });
			}
		}
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Every build in `phoenix-builds/` has one evaluator, and patching is
	/// not a no-op. Skipped when there are none.
	#[test]
	fn patches_local_builds() {
		let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../phoenix-builds");
		let Ok(dir) = std::fs::read_dir(root) else { return };
		for app in dir.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "app")) {
			let exe = app.join("Contents/MacOS/Discord");
			let Ok(original) = std::fs::read(&exe) else { continue };
			let mut bytes = original.clone();
			let p = patch(&mut bytes).unwrap_or_else(|e| panic!("{app:?}: {e:#}"));
			assert_eq!(p.len, RETURN_TRUE_ARM64.len());
			assert_eq!(&bytes[p.offset..p.offset + p.len], RETURN_TRUE_ARM64);
			assert_ne!(&original[p.offset..p.offset + p.len], RETURN_TRUE_ARM64, "{app:?}");
			// nothing else changed
			let changed = original.iter().zip(&bytes).filter(|(a, b)| a != b).count();
			assert!(changed <= p.len, "{app:?}: {changed} bytes changed");
			eprintln!("{app:?}: evaluator at {:#x} (file {:#x})", p.address, p.offset);
		}
	}
}
