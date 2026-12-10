//! Open Phoenix's developer / staff gates (Developer settings, Experiments,
//! DevTools) by making their predicates return `true`, offline.
//!
//! No hardcoded offsets: every gate is a function named in Phoenix's orphaned
//! export trie (or, for builds shipped without it, the `bd symbols` trie).
//! Each name must resolve to exactly one function start with room for the
//! patch; names a build lacks are skipped, not fatal.

use crate::experiment::{MachO, RETURN_TRUE_ARM64, RETURN_TRUE_X64, Section};
use anyhow::{Context, Result, bail};
use betterdiscord::apple::symbols::{SymbolTable, find_orphan_root};
use std::path::Path;

const CPU_TYPE_X86_64: u32 = 0x0100_0007;
const CPU_TYPE_ARM64: u32 = 0x0100_000c;

/// Predicates forced to `true`. All are `fn(..) -> bool` reads.
pub const GATES: &[(&str, &str)] = &[
	("developer", "<libdiscord::client::inner::Client>::is_developer"),
	("staff or staging", "<libdiscord::client::inner::Client>::is_staff_or_staging"),
	// the settings list ignores its visibility predicates
	(BYPASS, "discord_desktop::nav::settings::user::predicate_bypass"),
	(
		"settings search: staff (desktop)",
		"<discord_desktop::nav::settings::search::DesktopFacts as libdiscord_views::settings_search::gate::Facts>::staff",
	),
	(
		"settings search: staff",
		"<libdiscord_views::settings_search::gate::CacheFacts as libdiscord_views::settings_search::gate::Facts>::staff",
	),
	(
		"settings search: developer",
		"<libdiscord_views::settings_search::gate::CacheFacts as libdiscord_views::settings_search::gate::Facts>::developer",
	),
];

const BYPASS: &str = "settings predicate bypass";

/// Krisp refuses to start unless Phoenix is signed by Discord (our copy is
/// ad-hoc signed). `HostCheck::gate(&self) -> Result<(), Error>` writes its
/// result through x8: from a state table, `-1` (the niche for `Ok`) or an
/// error. It is patched to always write `-1`.
const KRISP: &str = "krisp host check";
const KRISP_GATE: &str = "<krisp::host_check::HostCheck>::gate";
/// `movn x9, #0; str x9, [x8]; ret`
const GATE_OK_ARM64: [u8; 12] = [0x09, 0x00, 0x80, 0x92, 0x09, 0x01, 0x00, 0xf9, 0xc0, 0x03, 0x5f, 0xd6];

#[derive(Debug, Clone)]
pub struct Forced {
	pub gate: &'static str,
	/// File offset
	pub offset: usize,
	/// Unslid vmaddr
	pub address: u64,
}

/// What [`patch`] did.
#[derive(Debug, Default)]
pub struct Report {
	pub forced: Vec<Forced>,
	/// (gate, why)
	pub skipped: Vec<(&'static str, String)>,
}

/// Patch the thin Mach-O at `path` in place. `baked_trie` is a `bd symbols`
/// trie, used when the binary has no names of its own.
pub fn patch_file(path: &Path, baked_trie: Option<&Path>) -> Result<Report> {
	let mut bytes = std::fs::read(path).with_context(|| format!("read {path:?}"))?;
	let baked = baked_trie.map(|p| std::fs::read(p).with_context(|| format!("read {p:?}"))).transpose()?;
	let report = patch(&mut bytes, baked.as_deref()).with_context(|| format!("patch {path:?}"))?;
	if !report.forced.is_empty() {
		std::fs::write(path, &bytes).with_context(|| format!("write {path:?}"))?;
	}
	Ok(report)
}

/// Patch a thin 64-bit Mach-O held in memory.
pub fn patch(bytes: &mut [u8], baked_trie: Option<&[u8]>) -> Result<Report> {
	let macho = MachO::parse(bytes)?;
	let return_true = match macho.cpu {
		CPU_TYPE_ARM64 => RETURN_TRUE_ARM64,
		CPU_TYPE_X86_64 => RETURN_TRUE_X64,
		cpu => bail!("unsupported Phoenix host architecture: cputype {cpu:#x}"),
	};
	let code = macho.executable_section("__TEXT", "__text")?;
	let starts = macho.function_starts(bytes)?;
	let code_end = code.address + code.size as u64;

	let own = macho.exports_trie(bytes).filter(|t| find_orphan_root(t).is_some());
	let trie = own
		.or(baked_trie)
		.context("no function names (own trie stripped, no symbols trie given)")?;
	let mut wanted: Vec<&str> = GATES.iter().map(|g| g.1).collect();
	wanted.push(KRISP_GATE);
	let table = SymbolTable::for_names(trie, &wanted).map_err(anyhow::Error::msg)?;

	let mut report = Report::default();
	let mut patches = vec![];
	for &(gate, name) in GATES {
		let address = match table.unique(name) {
			Ok(off) => macho.text_base + off as u64,
			Err(e) => {
				report.skipped.push((gate, e));
				continue;
			}
		};
		let Ok(i) = starts.binary_search(&address) else {
			report.skipped.push((gate, format!("{address:#x} is not a function start")));
			continue;
		};
		let end = starts.get(i + 1).copied().unwrap_or(code_end).min(code_end);
		if address < code.address || address + return_true.len() as u64 > end {
			report.skipped.push((gate, format!("{address:#x} has no room for the patch")));
			continue;
		}
		patches.push((gate, address, code.offset + (address - code.address) as usize));
	}
	// A build whose names don't include `predicate_bypass` (2498): find it by
	// how the settings list calls it, if arm64 and `is_developer` resolved.
	if macho.cpu == CPU_TYPE_ARM64 && !patches.iter().any(|p| p.0 == BYPASS) {
		let developer = table.unique(GATES[0].1).ok().map(|o| macho.text_base + o as u64);
		match developer.map(|d| derive_bypass(bytes, &code, &starts, d)) {
			Some(Ok(address)) => {
				report.skipped.retain(|s| s.0 != BYPASS);
				patches.push((BYPASS, address, code.offset + (address - code.address) as usize));
			}
			Some(Err(e)) => report.skipped.push((BYPASS, format!("by shape: {e:#}"))),
			None => {}
		}
	}
	for (gate, address, offset) in patches {
		bytes[offset..offset + return_true.len()].copy_from_slice(return_true);
		report.forced.push(Forced { gate, offset, address });
	}

	if macho.cpu == CPU_TYPE_ARM64 {
		match krisp_gate(bytes, &macho, &code, &starts, &table) {
			Ok((address, offset)) => {
				bytes[offset..offset + GATE_OK_ARM64.len()].copy_from_slice(&GATE_OK_ARM64);
				report.forced.push(Forced {
					gate: KRISP,
					offset,
					address,
				});
			}
			Err(e) => report.skipped.push((KRISP, format!("{e:#}"))),
		}
	}
	Ok(report)
}

/// Address and file offset of `HostCheck::gate`, if it looks like the function
/// described at [`KRISP`]: it stores a word through x8 and ends in `ret`, with
/// room for the patch.
fn krisp_gate(bytes: &[u8], macho: &MachO, code: &Section, starts: &[u64], table: &SymbolTable) -> Result<(u64, usize)> {
	const STR_X9_X8: u32 = 0xf900_0109;
	const RET: u32 = 0xd65f_03c0;
	let address = macho.text_base + table.unique(KRISP_GATE).map_err(anyhow::Error::msg)? as u64;
	let i = starts.binary_search(&address).ok().context("not a function start")?;
	let end = starts.get(i + 1).copied().unwrap_or(u64::MAX).min(code.address + code.size as u64);
	if address < code.address || address + GATE_OK_ARM64.len() as u64 > end {
		bail!("no room for the patch");
	}
	let offset = code.offset + (address - code.address) as usize;
	let words: Vec<u32> = bytes[offset..offset + (end - address) as usize]
		.chunks_exact(4)
		.map(|c| u32::from_le_bytes(c.try_into().unwrap()))
		.collect();
	if words.len() > 16 || !words.contains(&STR_X9_X8) || words.last() != Some(&RET) {
		bail!("unexpected shape");
	}
	Ok((address, offset))
}

/// `predicate_bypass` without its name. The settings list builds its flags as
/// `is_developer()`, …, `predicate_bypass()`, then tests the last result with
/// `cmp w0, #0`. So: of the functions called right before that compare in
/// every caller of `is_developer`, the one that is a tiny bool getter (ends
/// in `and w0, w8, #1`) must be unique.
pub(crate) fn derive_bypass(bytes: &[u8], code: &Section, starts: &[u64], developer: u64) -> Result<u64> {
	const CMP_W0_0: u32 = 0x7100_001f;
	const AND_W0_W8_1: u32 = 0x1200_0100;
	let words: Vec<u32> = bytes[code.offset..code.offset + code.size]
		.chunks_exact(4)
		.map(|c| u32::from_le_bytes(c.try_into().unwrap()))
		.collect();
	let bl_target = |i: usize| -> Option<u64> {
		let w = words[i];
		(w >> 26 == 0b100101).then(|| {
			let imm = ((w & 0x03ff_ffff) << 6) as i32 >> 6;
			(code.address + i as u64 * 4).wrapping_add_signed(i64::from(imm) * 4)
		})
	};
	let mut found = std::collections::BTreeSet::new();
	for i in 0..words.len() {
		if bl_target(i) != Some(developer) {
			continue;
		}
		let pc = code.address + i as u64 * 4;
		let next = starts.get(starts.partition_point(|&s| s <= pc)).copied().unwrap_or(u64::MAX);
		let mut last = None;
		for j in i + 1..words.len().min(i + 200) {
			if code.address + j as u64 * 4 >= next || words[j] == CMP_W0_0 {
				break;
			}
			if let Some(t) = bl_target(j) {
				last = Some(t);
			}
		}
		// the compare must follow it directly
		let Some(t) = last else { continue };
		let Ok(k) = starts.binary_search(&t) else { continue };
		let end = starts.get(k + 1).copied().unwrap_or(u64::MAX);
		if end - t > 0x50 {
			continue;
		}
		let body = ((t - code.address) / 4) as usize..((end - code.address) / 4) as usize;
		if words[body].contains(&AND_W0_W8_1) {
			found.insert(t);
		}
	}
	match found.len() {
		1 => Ok(found.into_iter().next().unwrap()),
		n => bail!("{n} candidates"),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Every local build: the developer gate is found and forced; only gate bytes change.
	#[test]
	fn patches_local_builds() {
		let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../phoenix-builds");
		let Ok(dir) = std::fs::read_dir(root) else { return };
		for app in dir.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "app")) {
			let build = app.file_stem().unwrap().to_string_lossy().into_owned();
			let Ok(original) = std::fs::read(app.join("Contents/MacOS/Discord")) else {
				continue;
			};
			let baked = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../phoenix-symbols/{build}.symbols"))).ok();
			let mut bytes = original.clone();
			let r = patch(&mut bytes, baked.as_deref()).unwrap_or_else(|e| panic!("{build}: {e:#}"));
			eprintln!(
				"{build}: forced {:?}",
				r.forced.iter().map(|f| (f.gate, format!("{:#x}", f.address))).collect::<Vec<_>>()
			);
			eprintln!("{build}: skipped {:?}", r.skipped);
			assert!(r.forced.iter().any(|f| f.gate == "developer"), "{build}: developer gate missing");
			assert!(r.forced.iter().any(|f| f.gate == BYPASS), "{build}: bypass gate missing");
			assert!(r.forced.iter().any(|f| f.gate == KRISP), "{build}: krisp gate missing: {:?}", r.skipped);
			let changed = original.iter().zip(&bytes).filter(|(a, b)| a != b).count();
			assert!(changed <= r.forced.len() * GATE_OK_ARM64.len(), "{build}: {changed} bytes changed");
		}
	}

	/// A decrypted iOS IPA in `phoenix-builds/`: its `PhoenixFatClient` framework.
	#[test]
	fn patches_local_ipas() {
		let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../phoenix-builds");
		let Ok(dir) = std::fs::read_dir(root) else { return };
		for ipa in dir.flatten().map(|e| e.path()) {
			let Ok(original) = std::fs::read(ipa.join("Payload/Discord.app/Frameworks/PhoenixFatClient.framework/PhoenixFatClient")) else {
				continue;
			};
			let mut bytes = original.clone();
			let baked = std::env::var_os("BD_IOS_TRIE").and_then(|p| std::fs::read(p).ok());
			if baked.is_none() {
				eprintln!("set BD_IOS_TRIE to a `bd symbols` file to test iOS gates");
				return;
			}
			let r = patch(&mut bytes, baked.as_deref()).unwrap_or_else(|e| panic!("{ipa:?}: {e:#}"));
			eprintln!(
				"{ipa:?}: forced {:?}",
				r.forced.iter().map(|f| (f.gate, format!("{:#x}", f.address))).collect::<Vec<_>>()
			);
			eprintln!("{ipa:?}: skipped {:?}", r.skipped);
		}
	}

	/// By shape, `predicate_bypass` is the function its name gives.
	#[test]
	fn derived_bypass_matches_name() {
		let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../phoenix-builds");
		for build in ["2208", "2233"] {
			let Ok(bytes) = std::fs::read(root.join(format!("{build}.app/Contents/MacOS/Discord"))) else {
				continue;
			};
			let m = MachO::parse(&bytes).unwrap();
			let code = m.executable_section("__TEXT", "__text").unwrap();
			let starts = m.function_starts(&bytes).unwrap();
			let table = SymbolTable::for_names(m.exports_trie(&bytes).unwrap(), &[GATES[0].1, GATES[2].1]).unwrap();
			let dev = m.text_base + table.unique(GATES[0].1).unwrap() as u64;
			let named = m.text_base + table.unique(GATES[2].1).unwrap() as u64;
			assert_eq!(derive_bypass(&bytes, &code, &starts, dev).unwrap(), named, "{build}");
		}
	}
}
