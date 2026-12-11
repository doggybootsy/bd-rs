//! Locate Phoenix functions in a Windows x64 PE image without hardcoded addresses.
//!
//! Rust loads a string literal with a RIP-relative `lea`. A literal that only one
//! function uses is an anchor: find the literal, find the `lea`s that point at it,
//! and map each to its function through the `.pdata` unwind table.

const SCN_EXEC: u32 = 0x2000_0000;

pub struct Section<'a> {
	pub name: String,
	pub rva: u32,
	pub exec: bool,
	pub bytes: &'a [u8],
}

pub struct Image<'a> {
	pub sections: Vec<Section<'a>>,
	/// (begin, end) RVAs of every function, sorted by begin
	pub functions: Vec<(u32, u32)>,
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
	Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
	Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

struct Raw {
	name: String,
	rva: u32,
	vsize: u32,
	raw_ptr: u32,
	raw_size: u32,
	flags: u32,
	exception: (u32, u32),
}

fn parse_headers(h: &[u8]) -> Option<Vec<Raw>> {
	if h.get(..2)? != b"MZ" {
		return None;
	}
	let pe = u32_at(h, 0x3C)? as usize;
	if h.get(pe..pe + 4)? != b"PE\0\0" || u16_at(h, pe + 24)? != 0x20B {
		return None;
	}
	let count = u16_at(h, pe + 6)? as usize;
	let opt = u16_at(h, pe + 20)? as usize;
	// data directory 3 is the exception table
	let dir = pe + 24 + 112 + 3 * 8;
	let exception = (u32_at(h, dir)?, u32_at(h, dir + 4)?);
	let first = pe + 24 + opt;
	(0..count)
		.map(|i| {
			let o = first + i * 40;
			let name = h.get(o..o + 8)?;
			let end = name.iter().position(|&c| c == 0).unwrap_or(8);
			Some(Raw {
				name: String::from_utf8_lossy(&name[..end]).into_owned(),
				vsize: u32_at(h, o + 8)?,
				rva: u32_at(h, o + 12)?,
				raw_size: u32_at(h, o + 16)?,
				raw_ptr: u32_at(h, o + 20)?,
				flags: u32_at(h, o + 36)?,
				exception,
			})
		})
		.collect()
}

impl<'a> Image<'a> {
	/// An executable file read from disk.
	pub fn from_file(file: &'a [u8]) -> Option<Self> {
		let raw = parse_headers(file)?;
		let sections = raw
			.iter()
			.map(|r| {
				let len = r.vsize.min(r.raw_size) as usize;
				Some(Section {
					name: r.name.clone(),
					rva: r.rva,
					exec: r.flags & SCN_EXEC != 0,
					bytes: file.get(r.raw_ptr as usize..r.raw_ptr as usize + len)?,
				})
			})
			.collect::<Option<Vec<_>>>()?;
		Self::finish(sections, raw.first()?.exception)
	}

	/// An image the loader mapped into this process.
	///
	/// # Safety
	/// `base` must be the base of a loaded x64 PE image that stays mapped for `'a`.
	pub unsafe fn from_memory(base: *const u8) -> Option<Self> {
		let headers = unsafe { std::slice::from_raw_parts(base, 0x1000) };
		let raw = parse_headers(headers)?;
		let sections = raw
			.iter()
			.map(|r| Section {
				name: r.name.clone(),
				rva: r.rva,
				exec: r.flags & SCN_EXEC != 0,
				bytes: unsafe { std::slice::from_raw_parts(base.add(r.rva as usize), r.vsize as usize) },
			})
			.collect::<Vec<_>>();
		Self::finish(sections, raw.first()?.exception)
	}

	fn finish(sections: Vec<Section<'a>>, (rva, size): (u32, u32)) -> Option<Self> {
		let table = self_slice(&sections, rva, size as usize)?;
		let functions = table
			.chunks_exact(12)
			.map(|e| (u32_at(e, 0).unwrap(), u32_at(e, 4).unwrap()))
			.collect();
		Some(Self { sections, functions })
	}

	fn function_of(&self, rva: u32) -> Option<u32> {
		let i = self.functions.partition_point(|f| f.0 <= rva).checked_sub(1)?;
		let (begin, end) = self.functions[i];
		(rva < end).then_some(begin)
	}

	/// RVAs of the functions that load the string literal `anchor`.
	pub fn functions_referencing(&self, anchor: &[u8]) -> Vec<u32> {
		let mut literals = Vec::new();
		for s in self.sections.iter().filter(|s| !s.exec) {
			literals.extend(memchr::memmem::find_iter(s.bytes, anchor).map(|o| s.rva + o as u32));
		}
		let mut found = Vec::new();
		for s in self.sections.iter().filter(|s| s.exec) {
			// `lea r64, [rip+disp32]`: REX.W (48/4C), 8D, modrm mod=00 rm=101
			for o in memchr::memchr2_iter(0x48, 0x4C, s.bytes) {
				let Some(ins) = s.bytes.get(o..o + 7) else { break };
				if ins[1] != 0x8D || ins[2] & 0xC7 != 0x05 {
					continue;
				}
				let site = s.rva + o as u32;
				let target = (site as i64 + 7 + i32::from_le_bytes(ins[3..7].try_into().unwrap()) as i64) as u32;
				// rustc packs literals, so the reference may start a little before the text
				if literals.iter().any(|&l| (l.saturating_sub(16)..=l).contains(&target))
					&& let Some(f) = self.function_of(site)
				{
					found.push(f);
				}
			}
		}
		found.sort_unstable();
		found.dedup();
		found
	}
}

fn self_slice<'a>(sections: &[Section<'a>], rva: u32, len: usize) -> Option<&'a [u8]> {
	let s = sections.iter().find(|s| s.rva <= rva && (rva - s.rva) as usize + len <= s.bytes.len())?;
	let o = (rva - s.rva) as usize;
	Some(&s.bytes[o..o + len])
}

#[cfg(test)]
mod tests {
	use super::*;

	/// One executable section whose function at RVA 0x1000 loads "anchor" at RVA 0x2010.
	fn synthetic() -> Vec<u8> {
		let mut f = vec![0u8; 0x1000];
		f[..2].copy_from_slice(b"MZ");
		f[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
		f[0x80..0x84].copy_from_slice(b"PE\0\0");
		f[0x80 + 6..0x80 + 8].copy_from_slice(&3u16.to_le_bytes());
		f[0x80 + 20..0x80 + 22].copy_from_slice(&240u16.to_le_bytes());
		f[0x80 + 24..0x80 + 26].copy_from_slice(&0x20Bu16.to_le_bytes());
		let dir = 0x80 + 24 + 112 + 24;
		f[dir..dir + 4].copy_from_slice(&0x3000u32.to_le_bytes());
		f[dir + 4..dir + 8].copy_from_slice(&24u32.to_le_bytes());
		let sec = |f: &mut Vec<u8>, i: usize, name: &[u8], rva: u32, raw: u32, flags: u32| {
			let o = 0x80 + 24 + 240 + i * 40;
			f[o..o + name.len()].copy_from_slice(name);
			f[o + 8..o + 12].copy_from_slice(&0x100u32.to_le_bytes());
			f[o + 12..o + 16].copy_from_slice(&rva.to_le_bytes());
			f[o + 16..o + 20].copy_from_slice(&0x100u32.to_le_bytes());
			f[o + 20..o + 24].copy_from_slice(&raw.to_le_bytes());
			f[o + 36..o + 40].copy_from_slice(&flags.to_le_bytes());
		};
		sec(&mut f, 0, b".text", 0x1000, 0x1000, SCN_EXEC);
		sec(&mut f, 1, b".rdata", 0x2000, 0x1100, 0);
		sec(&mut f, 2, b".pdata", 0x3000, 0x1200, 0);
		f.resize(0x1300, 0);
		// lea rcx, [rip + disp] at 0x1020 -> 0x2010
		let at = 0x1000 + 0x20;
		f[at..at + 3].copy_from_slice(&[0x48, 0x8D, 0x0D]);
		f[at + 3..at + 7].copy_from_slice(&(0x2010i32 - (0x1020 + 7)).to_le_bytes());
		f[0x1100 + 0x10..0x1100 + 0x16].copy_from_slice(b"anchor");
		// functions [0x1000, 0x1040) and [0x1040, 0x1080)
		for (i, (b, e)) in [(0x1000u32, 0x1040u32), (0x1040, 0x1080)].into_iter().enumerate() {
			let o = 0x1200 + i * 12;
			f[o..o + 4].copy_from_slice(&b.to_le_bytes());
			f[o + 4..o + 8].copy_from_slice(&e.to_le_bytes());
		}
		f
	}

	#[test]
	fn resolves_the_function_that_loads_a_literal() {
		let file = synthetic();
		let img = Image::from_file(&file).unwrap();
		assert_eq!(img.functions_referencing(b"anchor"), vec![0x1000]);
		assert!(img.functions_referencing(b"missing").is_empty());
	}

	/// Run against a real Phoenix: BD_TEST_PHOENIX=Discord.exe
	#[test]
	#[ignore = "set BD_TEST_PHOENIX to a Windows x64 Discord.exe"]
	fn phoenix_anchors_are_unique() {
		let file = std::fs::read(std::env::var_os("BD_TEST_PHOENIX").unwrap()).unwrap();
		let img = Image::from_file(&file).unwrap();
		for a in crate::ANCHORS {
			assert_eq!(img.functions_referencing(a.as_bytes()).len(), 1, "{a}");
		}
	}
}
