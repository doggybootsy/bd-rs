//! Offline Mach-O reader for anchor work (`bd xref`): sections, function
//! starts and string → code cross-references in a Phoenix binary on disk.
//! Addresses are unslid vmaddrs, matching `llvm-objdump` output.

use anyhow::{Context, Result, bail};
use betterdiscord::arm64;

pub struct Section {
	pub seg: String,
	pub name: String,
	pub addr: u64,
	pub size: u64,
	pub offset: u32,
}

pub struct MachO {
	pub data: Vec<u8>,
	pub sections: Vec<Section>,
	pub function_starts: Vec<u64>,
	/// `__TEXT` vmaddr (the image header; export offsets are relative to it)
	pub text_vm: u64,
	/// `LC_DYLD_EXPORTS_TRIE` (file offset, size)
	pub exports_trie: Option<(usize, usize)>,
	/// `LC_DYLD_CHAINED_FIXUPS` (file offset, size)
	pub chained_fixups: Option<(usize, usize)>,
}

fn u32_at(b: &[u8], o: usize) -> u32 {
	u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], o: usize) -> u64 {
	u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn fixed(b: &[u8]) -> String {
	let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
	String::from_utf8_lossy(&b[..end]).into_owned()
}

impl MachO {
	pub fn open(path: &std::path::Path) -> Result<MachO> {
		let data = std::fs::read(path).with_context(|| format!("read {path:?}"))?;
		if u32_at(&data, 0) != 0xfeed_facf {
			bail!("not a thin 64-bit Mach-O");
		}
		let ncmds = u32_at(&data, 16);
		let mut off = 32;
		let (mut sections, mut text_vm, mut fstarts, mut linkedit, mut exports_trie) = (vec![], 0u64, None, None, None);
		let mut chained_fixups = None;
		for _ in 0..ncmds {
			let cmd = u32_at(&data, off);
			let size = u32_at(&data, off + 4) as usize;
			if cmd == 0x19 {
				let seg = fixed(&data[off + 8..off + 24]);
				let vmaddr = u64_at(&data, off + 24);
				let fileoff = u64_at(&data, off + 40);
				if seg == "__TEXT" {
					text_vm = vmaddr;
				}
				if seg == "__LINKEDIT" {
					linkedit = Some((vmaddr, fileoff));
				}
				let n = u32_at(&data, off + 64) as usize;
				for s in 0..n {
					let so = off + 72 + s * 80;
					sections.push(Section {
						name: fixed(&data[so..so + 16]),
						seg: fixed(&data[so + 16..so + 32]),
						addr: u64_at(&data, so + 32),
						size: u64_at(&data, so + 40),
						offset: u32_at(&data, so + 48),
					});
				}
			} else if cmd == 0x26 {
				fstarts = Some((u32_at(&data, off + 8) as usize, u32_at(&data, off + 12) as usize));
			} else if cmd == 0x8000_0034 {
				chained_fixups = Some((u32_at(&data, off + 8) as usize, u32_at(&data, off + 12) as usize));
			} else if cmd == 0x8000_0033 {
				exports_trie = Some((u32_at(&data, off + 8) as usize, u32_at(&data, off + 12) as usize));
			}
			off += size;
		}
		let mut function_starts = vec![];
		if let (Some((o, n)), Some(_)) = (fstarts, linkedit) {
			let (mut addr, mut i) = (text_vm, o);
			while i < o + n {
				let (mut v, mut shift) = (0u64, 0);
				loop {
					let b = data[i];
					i += 1;
					v |= ((b & 0x7f) as u64) << shift;
					if b & 0x80 == 0 {
						break;
					}
					shift += 7;
				}
				if v == 0 {
					break;
				}
				addr += v;
				function_starts.push(addr);
			}
		}
		Ok(MachO {
			data,
			sections,
			function_starts,
			text_vm,
			exports_trie,
			chained_fixups,
		})
	}

	/// Rebased pointers (chained fixups, `DYLD_CHAINED_PTR_64_OFFSET` or
	/// `DYLD_CHAINED_PTR_64`): (vmaddr of the pointer, vmaddr it points to),
	/// sorted. Binds (imports) are left out.
	pub fn rebases(&self) -> Vec<(u64, u64)> {
		let mut out = vec![];
		let Some((fo, _)) = self.chained_fixups else { return out };
		let d = &self.data;
		let get32 = |o: usize| d.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
		let Some(starts) = get32(fo + 4).map(|v| fo + v as usize) else {
			return out;
		};
		let Some(segs) = get32(starts) else { return out };
		for i in 0..segs as usize {
			let Some(so) = get32(starts + 4 + 4 * i).filter(|&v| v != 0) else {
				continue;
			};
			let s = starts + so as usize;
			let Some(h) = d.get(s..s + 22) else { continue };
			let page_size = u16::from_le_bytes([h[4], h[5]]) as u64;
			let format = u16::from_le_bytes([h[6], h[7]]);
			let seg_off = u64::from_le_bytes(h[8..16].try_into().unwrap());
			let pages = u16::from_le_bytes([h[20], h[21]]) as usize;
			let (absolute, base) = match format {
				2 => (true, 0),
				6 => (false, self.text_vm),
				_ => continue,
			};
			for p in 0..pages {
				let Some(start) = d.get(s + 22 + 2 * p..s + 24 + 2 * p).map(|b| u16::from_le_bytes([b[0], b[1]])) else {
					break;
				};
				if start == 0xffff || start & 0x8000 != 0 {
					continue;
				}
				let mut at = seg_off + p as u64 * page_size + start as u64; // file offset
				loop {
					let Some(w) = d.get(at as usize..at as usize + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap())) else {
						break;
					};
					if w >> 63 == 0 {
						let t = w & 0xf_ffff_ffff;
						out.push((self.text_vm + at, if absolute { t } else { base + t }));
					}
					let next = (w >> 51) & 0xfff;
					if next == 0 {
						break;
					}
					at += next * 4;
				}
			}
		}
		out.sort_unstable();
		out
	}

	/// Bytes at a vmaddr (every segment is mapped at `vmaddr - __TEXT vmaddr` in the file).
	pub fn bytes_at(&self, addr: u64, n: usize) -> Option<&[u8]> {
		let o = usize::try_from(addr.checked_sub(self.text_vm)?).ok()?;
		self.data.get(o..o + n)
	}

	/// The `LC_DYLD_EXPORTS_TRIE` payload.
	pub fn exports_trie_bytes(&self) -> Option<&[u8]> {
		let (o, n) = self.exports_trie?;
		self.data.get(o..o + n)
	}

	/// The instruction words at `addr` (in `__TEXT`, which starts at file offset 0).
	pub fn words(&self, addr: u64, n: usize) -> Option<impl Iterator<Item = u32> + '_> {
		let o = usize::try_from(addr.checked_sub(self.text_vm)?).ok()?;
		let b = self.data.get(o..o + n * 4)?;
		Some(b.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())))
	}

	pub fn section(&self, seg: &str, name: &str) -> Option<&Section> {
		self.sections.iter().find(|s| s.seg == seg && s.name == name)
	}

	pub fn bytes(&self, s: &Section) -> &[u8] {
		&self.data[s.offset as usize..s.offset as usize + s.size as usize]
	}

	pub fn function_containing(&self, addr: u64) -> Option<u64> {
		let i = self.function_starts.partition_point(|&s| s <= addr);
		(i > 0).then(|| self.function_starts[i - 1])
	}

	/// vmaddrs of `needle` in __TEXT data sections (not code).
	pub fn find_string(&self, needle: &[u8]) -> Vec<u64> {
		let mut out = vec![];
		for s in self
			.sections
			.iter()
			.filter(|s| s.seg == "__TEXT" && s.name != "__text" && s.name != "__stubs")
		{
			for p in memchr::memmem::find_iter(self.bytes(s), needle) {
				out.push(s.addr + p as u64);
			}
		}
		out
	}

	/// (instruction, function start, referenced address) for every code
	/// reference into `[addr - slack, addr]` (fmt templates put a header
	/// before the literal, so a little slack is needed).
	pub fn code_refs(&self, addr: u64, slack: u64) -> Vec<(u64, u64, u64)> {
		let text = self.section("__TEXT", "__text").expect("__text");
		let code = self.bytes(text);
		let range = (addr.saturating_sub(slack)) as usize..(addr + 1) as usize;
		arm64::find_code_refs_in(code, text.addr as usize, range)
			.into_iter()
			.map(|(at, t)| (at as u64, self.function_containing(at as u64).unwrap_or(0), t as u64))
			.collect()
	}
}
