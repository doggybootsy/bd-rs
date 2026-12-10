//! iOS: make the app start Phoenix instead of React Native.
//!
//! The Swift launcher in the main executable asks one small function which
//! client to start. It reads the `launch_client` UserDefaults key and returns
//! the Swift string `"phoenix"` if that is what it holds, `"legacy"` otherwise
//! (React Native decides what to store from a server-side experiment). That
//! function is replaced by "return `"phoenix"`".
//!
//! No hardcoded offsets. Swift keeps strings of up to 15 bytes in two
//! registers, so the key and both values are `movz`/`movk` runs in the code.
//! The two functions that build the `launch_c` run are the getter and its
//! setter; the getter is the one that calls out before comparing anything
//! (the setter compares its argument first).

use crate::experiment::{MachO, Section};
use anyhow::{Context, Result, bail};
use std::path::Path;

const CPU_TYPE_ARM64: u32 = 0x0100_000c;

/// `"launch_c"` as a little-endian 64-bit word.
const KEY_LAUNCH_C: u64 = u64::from_le_bytes(*b"launch_c");

/// `movz x0, #0x6870; movk x0, #0x656f, lsl 16; movk x0, #0x696e, lsl 32;
/// movk x0, #0x78, lsl 48` (`"phoenix"`); `movz x1, #0xe700, lsl 48` (Swift's
/// small-string discriminator for 7 bytes); `ret`.
const RETURN_PHOENIX: [u32; 6] = [0xd28d_0e00, 0xf2ac_ade0, 0xf2cd_2dc0, 0xf2e0_0f00, 0xd2fc_e001, 0xd65f_03c0];

/// Where the patch went.
#[derive(Debug, Clone, Copy)]
pub struct Patched {
	pub offset: usize,
	/// Unslid vmaddr
	pub address: u64,
}

/// Patch the main executable of an iOS app at `path` in place.
pub fn force_phoenix_file(path: &Path) -> Result<Patched> {
	let mut bytes = std::fs::read(path).with_context(|| format!("read {path:?}"))?;
	let patched = force_phoenix(&mut bytes).with_context(|| format!("patch {path:?}"))?;
	std::fs::write(path, &bytes).with_context(|| format!("write {path:?}"))?;
	Ok(patched)
}

pub fn force_phoenix(bytes: &mut [u8]) -> Result<Patched> {
	let macho = MachO::parse(bytes)?;
	if macho.cpu != CPU_TYPE_ARM64 {
		bail!("not an arm64 executable");
	}
	let code = macho.executable_section("__TEXT", "__text")?;
	let starts = macho.function_starts(bytes)?;
	let address = find_getter(bytes, &code, &starts)?;
	let offset = code.offset + (address - code.address) as usize;
	for (i, w) in RETURN_PHOENIX.iter().enumerate() {
		bytes[offset + i * 4..offset + i * 4 + 4].copy_from_slice(&w.to_le_bytes());
	}
	Ok(Patched { offset, address })
}

fn find_getter(bytes: &[u8], code: &Section, starts: &[u64]) -> Result<u64> {
	let words: Vec<u32> = bytes[code.offset..code.offset + code.size]
		.chunks_exact(4)
		.map(|c| u32::from_le_bytes(c.try_into().unwrap()))
		.collect();
	let at = |a: u64| ((a - code.address) / 4) as usize;
	let code_end = code.address + code.size as u64;

	// every function that builds "launch_c" in a register
	let mut candidates = std::collections::BTreeSet::new();
	for i in 0..words.len().saturating_sub(3) {
		if movz_movk_value(&words[i..i + 4]) != Some(KEY_LAUNCH_C) {
			continue;
		}
		let pc = code.address + i as u64 * 4;
		let k = starts.partition_point(|&s| s <= pc);
		if k > 0 {
			candidates.insert(starts[k - 1]);
		}
	}

	let mut getters = vec![];
	for &start in &candidates {
		let end = starts.iter().copied().find(|&s| s > start).unwrap_or(code_end).min(code_end);
		let body = &words[at(start)..at(end)];
		if body.len() < RETURN_PHOENIX.len() || body.len() > 80 {
			continue;
		}
		let first_call = body.iter().position(|w| w >> 26 == 0b100101);
		let first_cmp = body.iter().position(|w| w & 0x7f20_001f == 0x6b00_001f);
		if let (Some(call), cmp) = (first_call, first_cmp)
			&& cmp.is_none_or(|c| call < c)
		{
			getters.push(start);
		}
	}
	match getters[..] {
		[one] => Ok(one),
		_ => bail!(
			"expected one launch_client getter, found {} of {} candidates",
			getters.len(),
			candidates.len()
		),
	}
}

/// The 64-bit value a `movz` + 3 `movk` run (any register, same for all four) builds.
fn movz_movk_value(w: &[u32]) -> Option<u64> {
	let rd = w[0] & 0x1f;
	let mut v = 0u64;
	for (i, &x) in w.iter().enumerate() {
		let (opc, hw, imm) = ((x >> 23) & 0x1ff, ((x >> 21) & 3) as usize, u64::from((x >> 5) & 0xffff));
		// 64-bit movz = 0x1a5, movk = 0x1e5
		let want = if i == 0 { 0x1a5 } else { 0x1e5 };
		if opc != want || x & 0x1f != rd || hw != i {
			return None;
		}
		v |= imm << (16 * hw);
	}
	Some(v)
}

/// What the iOS client's staff / developer predicates look like, immediates and
/// branch targets masked (see [`mask`]): load the account state, treat tag `2`
/// as "not loaded", else OR two flag pairs into a `bool`. The first dozen
/// instructions are the same whatever the struct layout.
const STAFF_SHAPE: [u32; 12] = [
	0xd10103ff, 0xa9024ff4, 0xa9037bfd, 0x910003fd, 0x910003e8, 0x94000000, 0xf94003e8, 0x91400109, 0xf9400128, 0xf100011f, 0x54000001, 0x52800013,
];

/// The same check inside the other predicates (they take a flag first, or add
/// a fallback): `tag == 2 → false, else flag-pair | flag-pair`. Only functions
/// of at most [`SMALL`] bytes are taken, so large functions that merely
/// contain it are left alone.
const STAFF_CORE: [u32; 11] = [
	0xf9400109, 0xf100013f, 0x54000001, 0x52800013, 0x14000000, 0xb940010a, 0xb940010b, 0xb940010c, 0x7100015f, 0x1a9f116a, 0x7200013f,
];
const SMALL: u64 = 0xb0;

/// Immediates, offsets and branch targets masked: what changes between builds.
fn mask(w: u32) -> u32 {
	let m = if w & 0x7c00_0000 == 0x1400_0000 {
		0xfc00_0000 // b / bl
	} else if w & 0x1f00_0000 == 0x1000_0000 {
		0x9f00_001f // adr / adrp
	} else if w & 0xff00_0010 == 0x5400_0000 {
		0xff00_001f // b.cond
	} else if w & 0x7e00_0000 == 0x3400_0000 {
		0xff00_001f // cbz / cbnz
	} else if w & 0x7e00_0000 == 0x3600_0000 {
		0xfff8_001f // tbz / tbnz
	} else if w & 0x3b00_0000 == 0x3900_0000 || w & 0x7f80_0000 == 0x1100_0000 || w & 0x7f00_0000 == 0x7100_0000 {
		0xffc0_03ff // ldr/str, add, cmp (immediate)
	} else if w & 0x1f80_0000 == 0x1280_0000 {
		0xff80_001f // movz / movn / movk
	} else {
		return w;
	};
	w & m
}

/// Make the iOS client's staff / developer predicates return `true` (opens
/// the settings that are hidden for non-staff: LaunchPad, Experiments, …).
/// `bytes` is the `PhoenixFatClient` framework. Returns the patched addresses.
pub fn force_staff(bytes: &mut [u8]) -> Result<Vec<Patched>> {
	let macho = MachO::parse(bytes)?;
	if macho.cpu != CPU_TYPE_ARM64 {
		bail!("not an arm64 image");
	}
	let code = macho.executable_section("__TEXT", "__text")?;
	let starts = macho.function_starts(bytes)?;
	let words: Vec<u32> = bytes[code.offset..code.offset + code.size]
		.chunks_exact(4)
		.map(|c| u32::from_le_bytes(c.try_into().unwrap()))
		.collect();
	let mut found = vec![];
	for (k, &a) in starts.iter().enumerate() {
		let i = ((a - code.address) / 4) as usize;
		let end = starts.get(k + 1).copied().unwrap_or(code.address + code.size as u64);
		let body = &words[i..((end - code.address) / 4) as usize];
		let head = body.len() >= STAFF_SHAPE.len() && body.iter().zip(STAFF_SHAPE).all(|(&w, m)| mask(w) == m);
		let core = end - a <= SMALL
			&& body
				.windows(STAFF_CORE.len())
				.any(|win| win.iter().zip(STAFF_CORE).all(|(&w, m)| mask(w) == m));
		if head || core {
			found.push(a);
		}
	}
	if found.is_empty() || found.len() > 12 {
		bail!("expected a few staff predicates, found {}", found.len());
	}
	let mut out = vec![];
	for address in found {
		let offset = code.offset + (address - code.address) as usize;
		bytes[offset..offset + 8].copy_from_slice(crate::experiment::RETURN_TRUE_ARM64);
		out.push(Patched { offset, address });
	}
	Ok(out)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn forces_staff_in_local_ipas() {
		let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../phoenix-builds");
		let Ok(dir) = std::fs::read_dir(root) else { return };
		for ipa in dir.flatten().map(|e| e.path()) {
			let Ok(mut bytes) = std::fs::read(ipa.join("Payload/Discord.app/Frameworks/PhoenixFatClient.framework/PhoenixFatClient")) else {
				continue;
			};
			let found: Vec<u64> = force_staff(&mut bytes).unwrap().iter().map(|p| p.address).collect();
			assert_eq!(found, [0x9912b4, 0x991d60, 0xe35754, 0xe38660, 0xe38704, 0x1a33648, 0x1a86e3c], "{ipa:?}");
		}
	}

	#[test]
	fn forces_phoenix_in_local_ipas() {
		let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../phoenix-builds");
		let Ok(dir) = std::fs::read_dir(root) else { return };
		for ipa in dir.flatten().map(|e| e.path()) {
			let Ok(original) = std::fs::read(ipa.join("Payload/Discord.app/Discord")) else {
				continue;
			};
			let mut bytes = original.clone();
			let p = force_phoenix(&mut bytes).unwrap_or_else(|e| panic!("{ipa:?}: {e:#}"));
			eprintln!("{ipa:?}: getter at {:#x}", p.address);
			let changed = original.iter().zip(&bytes).filter(|(a, b)| a != b).count();
			assert!(changed <= RETURN_PHOENIX.len() * 4);
		}
	}
}
