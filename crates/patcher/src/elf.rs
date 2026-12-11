//! Adding a library to an ELF shared object's dependencies (`DT_NEEDED`), so
//! the loader brings BD in with it: Android's version of `macho::insert_load_dylib`.
//!
//! An ELF's program headers sit right after its header, with no room for
//! another, so the `PT_NOTE` entry becomes a new `PT_LOAD` (the loader never
//! reads notes) holding:
//! - a copy of the dynamic string table with the library's name added at the
//!   end (every existing offset into it stays valid), and
//! - a copy of the dynamic section with the new `DT_NEEDED` first and
//!   `DT_STRTAB`/`DT_STRSZ` pointing at the new table.
//!
//! `PT_DYNAMIC` and the `.dynamic`/`.dynstr` section headers move with them:
//! Android's loader checks that the section headers agree with the program
//! headers. Only 64-bit little-endian ELF (arm64, x86-64) is handled.

use anyhow::{Context, Result, bail, ensure};

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const PT_NOTE: u32 = 4;
const SHT_STRTAB: u32 = 3;
const SHT_DYNAMIC: u32 = 6;
const DT_NULL: u64 = 0;
const DT_NEEDED: u64 = 1;
const DT_STRTAB: u64 = 5;
const DT_STRSZ: u64 = 10;
const PF_R: u32 = 4;
const PF_W: u32 = 2;

fn u16_at(b: &[u8], o: usize) -> u16 {
	u16::from_le_bytes(b[o..o + 2].try_into().unwrap())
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

#[derive(Debug, Clone, Copy)]
struct Phdr {
	at: usize,
	kind: u32,
	offset: u64,
	vaddr: u64,
	filesz: u64,
	memsz: u64,
	align: u64,
}

fn phdrs(b: &[u8]) -> Result<Vec<Phdr>> {
	let (off, size, n) = (u64_at(b, 0x20) as usize, u16_at(b, 0x36) as usize, u16_at(b, 0x38) as usize);
	ensure!(size == 56 && off + size * n <= b.len(), "bad program header table");
	Ok((0..n)
		.map(|i| {
			let at = off + i * size;
			Phdr {
				at,
				kind: u32_at(b, at),
				offset: u64_at(b, at + 8),
				vaddr: u64_at(b, at + 16),
				filesz: u64_at(b, at + 32),
				memsz: u64_at(b, at + 40),
				align: u64_at(b, at + 48),
			}
		})
		.collect())
}

/// File offset of virtual address `va` (inside a `PT_LOAD`'s file bytes).
fn file_offset(loads: &[Phdr], va: u64) -> Result<usize> {
	loads
		.iter()
		.find(|p| va >= p.vaddr && va < p.vaddr + p.filesz)
		.map(|p| (va - p.vaddr + p.offset) as usize)
		.with_context(|| format!("address {va:#x} isn't in the file"))
}

/// The libraries `elf` depends on (its `DT_NEEDED` names), in order.
pub fn needed(elf: &[u8]) -> Result<Vec<String>> {
	let d = Dynamic::read(elf)?;
	Ok(d.entries
		.iter()
		.filter(|(t, _)| *t == DT_NEEDED)
		.map(|&(_, v)| d.string(v as usize))
		.collect())
}

struct Dynamic<'a> {
	entries: Vec<(u64, u64)>,
	strtab: &'a [u8],
}

impl<'a> Dynamic<'a> {
	fn read(b: &'a [u8]) -> Result<Self> {
		ensure!(b.len() > 0x40 && &b[..4] == b"\x7fELF", "not an ELF file");
		ensure!(b[4] == 2 && b[5] == 1, "only 64-bit little-endian ELF is handled");
		let ph = phdrs(b)?;
		let loads: Vec<Phdr> = ph.iter().copied().filter(|p| p.kind == PT_LOAD).collect();
		let dynp = ph.iter().find(|p| p.kind == PT_DYNAMIC).context("no PT_DYNAMIC (not a shared object?)")?;
		let mut entries = vec![];
		let (start, end) = (dynp.offset as usize, (dynp.offset + dynp.filesz) as usize);
		ensure!(end <= b.len(), "PT_DYNAMIC runs past the file");
		for at in (start..end).step_by(16) {
			let tag = u64_at(b, at);
			entries.push((tag, u64_at(b, at + 8)));
			if tag == DT_NULL {
				break;
			}
		}
		let get = |t: u64| entries.iter().find(|e| e.0 == t).map(|e| e.1);
		let strtab_va = get(DT_STRTAB).context("no DT_STRTAB")?;
		let strsz = get(DT_STRSZ).context("no DT_STRSZ")? as usize;
		let so = file_offset(&loads, strtab_va)?;
		ensure!(so + strsz <= b.len(), "DT_STRTAB runs past the file");
		Ok(Dynamic {
			entries,
			strtab: &b[so..so + strsz],
		})
	}

	fn string(&self, at: usize) -> String {
		let s = self.strtab.get(at..).unwrap_or_default();
		let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
		String::from_utf8_lossy(&s[..end]).into_owned()
	}
}

/// `elf` with `lib` added as its first dependency. None if it already
/// depends on `lib`.
pub fn add_needed(elf: &[u8], lib: &str) -> Result<Option<Vec<u8>>> {
	ensure!(!lib.is_empty() && !lib.contains('\0'), "bad library name {lib:?}");
	let d = Dynamic::read(elf)?;
	if needed(elf)?.iter().any(|n| n == lib) {
		return Ok(None);
	}
	let ph = phdrs(elf)?;
	let note = *ph.iter().find(|p| p.kind == PT_NOTE).context("no PT_NOTE to turn into the new segment")?;
	let dynp = *ph.iter().find(|p| p.kind == PT_DYNAMIC).unwrap();
	let loads: Vec<&Phdr> = ph.iter().filter(|p| p.kind == PT_LOAD).collect();
	let page = loads.iter().map(|p| p.align).max().unwrap_or(0x1000).max(0x1000);
	let round = |v: u64| v.div_ceil(page) * page;

	// the new segment: [strtab + lib\0][pad to 8][dynamic]
	let seg_off = round(elf.len() as u64);
	let seg_va = round(loads.iter().map(|p| p.vaddr + p.memsz).max().context("no PT_LOAD")?);
	let mut strtab = d.strtab.to_vec();
	let name_at = strtab.len() as u64;
	strtab.extend_from_slice(lib.as_bytes());
	strtab.push(0);
	let dyn_rel = strtab.len().div_ceil(8) * 8;
	let mut dynamic = vec![(DT_NEEDED, name_at)];
	for &(t, v) in &d.entries {
		dynamic.push(match t {
			DT_STRTAB => (t, seg_va),
			DT_STRSZ => (t, strtab.len() as u64),
			_ => (t, v),
		});
	}
	ensure!(dynamic.last().is_some_and(|e| e.0 == DT_NULL), "dynamic section has no DT_NULL");
	let mut seg = strtab.clone();
	seg.resize(dyn_rel, 0);
	for (t, v) in &dynamic {
		seg.extend_from_slice(&t.to_le_bytes());
		seg.extend_from_slice(&v.to_le_bytes());
	}
	let dyn_size = (dynamic.len() * 16) as u64;

	let mut out = elf.to_vec();
	out.resize(seg_off as usize, 0);
	out.extend_from_slice(&seg);

	// PT_NOTE → PT_LOAD (RW, like the dynamic section it now holds)
	let a = note.at;
	put32(&mut out, a, PT_LOAD);
	put32(&mut out, a + 4, PF_R | PF_W);
	put64(&mut out, a + 8, seg_off);
	put64(&mut out, a + 16, seg_va);
	put64(&mut out, a + 24, seg_va);
	put64(&mut out, a + 32, seg.len() as u64);
	put64(&mut out, a + 40, seg.len() as u64);
	put64(&mut out, a + 48, page);
	// PT_DYNAMIC → the new dynamic section
	let (dyn_off, dyn_va) = (seg_off + dyn_rel as u64, seg_va + dyn_rel as u64);
	let a = dynp.at;
	put64(&mut out, a + 8, dyn_off);
	put64(&mut out, a + 16, dyn_va);
	put64(&mut out, a + 24, dyn_va);
	put64(&mut out, a + 32, dyn_size);
	put64(&mut out, a + 40, dyn_size);

	// section headers: .dynamic and the string table it links to
	let (sh_off, sh_size, sh_n) = (u64_at(elf, 0x28) as usize, u16_at(elf, 0x3a) as usize, u16_at(elf, 0x3c) as usize);
	if sh_off != 0 && sh_n != 0 {
		ensure!(sh_size == 64 && sh_off + sh_size * sh_n <= elf.len(), "bad section header table");
		let sh = |i: usize| sh_off + i * sh_size;
		let dyn_sec = (0..sh_n).find(|&i| u32_at(elf, sh(i) + 4) == SHT_DYNAMIC);
		if let Some(i) = dyn_sec {
			let s = sh(i);
			put64(&mut out, s + 16, dyn_va);
			put64(&mut out, s + 24, dyn_off);
			put64(&mut out, s + 32, dyn_size);
			let link = u32_at(elf, s + 40) as usize;
			if link < sh_n && u32_at(elf, sh(link) + 4) == SHT_STRTAB {
				let t = sh(link);
				put64(&mut out, t + 16, seg_va);
				put64(&mut out, t + 24, seg_off);
				put64(&mut out, t + 32, strtab.len() as u64);
			} else {
				bail!(".dynamic's linked section isn't a string table");
			}
		}
	}
	Ok(Some(out))
}
