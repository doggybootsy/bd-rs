//! BetterDiscord for Discord's Android app: its split APKs, patched.
//!
//! - BD's runtime (`libbetterdiscord_android.so`) goes into the arm64 split,
//!   stored (Android maps native libraries straight from the APK), and one of
//!   Discord's own libraries that loads first gets it as a dependency
//!   ([`crate::elf::add_needed`]): Android's version of the iOS load command.
//!   Discord's Java code is left alone.
//! - Sentry: the DSNs in the manifest and the dex files are pointed at a host
//!   that never resolves ([`crate::sentry::redirect`]); a changed dex gets its
//!   checksum and signature recomputed, or ART refuses it.
//! - Old v1 signature files are dropped. Aligning (`zipalign -P 16`) and
//!   signing (`apksigner`, every split with the same key) come after, with the
//!   Android SDK's own tools.

use anyhow::{Context, Result, bail, ensure};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;

/// BD's runtime library, as it's named in the APK.
pub const RUNTIME_SO: &str = "libbetterdiscord_android.so";
/// The library of Discord's that brings BD in: the first one it loads, in
/// both its React Native and Phoenix modes.
pub const HOST_LIB: &str = "liblibdiscord_wasm_host.so";
const ABI_DIR: &str = "lib/arm64-v8a/";

/// The split APKs of a download (`base.apk`, `config.*.apk`, or APKMirror's
/// `split_config.*.apk`), sorted, with the base first.
pub fn splits(dir: &Path) -> Result<Vec<PathBuf>> {
	let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
		.with_context(|| format!("read {}", dir.display()))?
		.flatten()
		.map(|e| e.path())
		.filter(|p| p.extension().is_some_and(|e| e == "apk"))
		.collect();
	v.sort_by_key(|p| (p.file_name().is_none_or(|n| n != "base.apk"), p.clone()));
	ensure!(v.first().is_some_and(|p| p.ends_with("base.apk")), "no base.apk in {}", dir.display());
	ensure!(
		v.iter().any(is_arm64),
		"no arm64-v8a split in {} (`bd download-android` fetches one)",
		dir.display()
	);
	Ok(v)
}

fn is_arm64(p: &PathBuf) -> bool {
	p.file_name()
		.and_then(|n| n.to_str())
		.is_some_and(|n| n.ends_with("config.arm64_v8a.apk"))
}

/// Patch every split in `src` into `out` (same file names). Returns what was
/// done, one line each.
pub fn patch(src: &Path, out: &Path, runtime: &[u8]) -> Result<Vec<String>> {
	std::fs::create_dir_all(out)?;
	let mut report = vec![];
	for apk in splits(src)? {
		let name = apk.file_name().unwrap().to_string_lossy().into_owned();
		let dst = out.join(&name);
		let lines = if name == "base.apk" {
			repack(&apk, &dst, &mut base_edit, &[])?
		} else if is_arm64(&apk) {
			repack(&apk, &dst, &mut arm64_edit, &[(format!("{ABI_DIR}{RUNTIME_SO}"), runtime)])?
		} else {
			repack(&apk, &dst, &mut |_, _| Ok(None), &[])?
		};
		report.extend(lines.into_iter().map(|l| format!("{name}: {l}")));
	}
	Ok(report)
}

/// An entry edit: the new bytes and what changed, or None to copy it as is.
type Edit<'a> = dyn FnMut(&str, &[u8]) -> Result<Option<(Vec<u8>, String)>> + 'a;

fn base_edit(name: &str, data: &[u8]) -> Result<Option<(Vec<u8>, String)>> {
	if name == "AndroidManifest.xml" {
		let mut b = data.to_vec();
		let n = crate::sentry::redirect_utf16(&mut b);
		return Ok((n > 0).then(|| (b, format!("Sentry: {n} DSN redirected"))));
	}
	if is_dex(name) {
		let mut b = data.to_vec();
		let n = crate::sentry::redirect(&mut b);
		if n > 0 {
			fix_dex_checksums(&mut b)?;
			return Ok(Some((b, format!("Sentry: {n} DSN redirected (checksum fixed)"))));
		}
	}
	Ok(None)
}

fn arm64_edit(name: &str, data: &[u8]) -> Result<Option<(Vec<u8>, String)>> {
	if name == format!("{ABI_DIR}{HOST_LIB}") {
		return Ok(crate::elf::add_needed(data, RUNTIME_SO)?.map(|b| (b, format!("loads {RUNTIME_SO}"))));
	}
	Ok(None)
}

fn is_dex(name: &str) -> bool {
	name.strip_prefix("classes")
		.and_then(|r| r.strip_suffix(".dex"))
		.is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
}

/// v1 (JAR) signature files: the new signature replaces them.
fn is_v1_signature(name: &str) -> bool {
	let Some(f) = name.strip_prefix("META-INF/") else { return false };
	!f.contains('/') && (f == "MANIFEST.MF" || [".SF", ".RSA", ".DSA", ".EC"].iter().any(|e| f.ends_with(e)))
}

fn repack(src: &Path, dst: &Path, edit: &mut Edit, add: &[(String, &[u8])]) -> Result<Vec<String>> {
	let mut zin = zip::ZipArchive::new(std::fs::File::open(src).with_context(|| format!("open {}", src.display()))?)
		.with_context(|| format!("{} isn't a zip", src.display()))?;
	let mut zout = zip::ZipWriter::new(std::fs::File::create(dst).with_context(|| format!("create {}", dst.display()))?);
	let mut report = vec![];
	let mut seen = std::collections::HashSet::new();
	for i in 0..zin.len() {
		let name = zin.by_index_raw(i)?.name().to_owned();
		if is_v1_signature(&name) {
			continue;
		}
		seen.insert(name.clone());
		if let Some((_, bytes)) = add.iter().find(|(n, _)| *n == name) {
			zout.start_file(&name, SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored))?;
			zout.write_all(bytes)?;
			report.push(format!("replaced {name}"));
			continue;
		}
		let (method, data) = {
			let mut f = zin.by_index(i)?;
			let mut data = Vec::with_capacity(f.size() as usize);
			if wants_edit(&name) {
				f.read_to_end(&mut data)?;
			}
			(f.compression(), data)
		};
		match if wants_edit(&name) { edit(&name, &data)? } else { None } {
			Some((bytes, what)) => {
				zout.start_file(&name, SimpleFileOptions::default().compression_method(method))?;
				zout.write_all(&bytes)?;
				report.push(what);
			}
			None => zout.raw_copy_file(zin.by_index_raw(i)?)?,
		}
	}
	for (name, bytes) in add {
		if !seen.contains(name) {
			zout.start_file(name, SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored))?;
			zout.write_all(bytes)?;
			report.push(format!("added {name}"));
		}
	}
	zout.finish()?;
	Ok(report)
}

/// Entries any edit looks at (the rest are copied without being read).
fn wants_edit(name: &str) -> bool {
	name == "AndroidManifest.xml" || is_dex(name) || name == format!("{ABI_DIR}{HOST_LIB}")
}

/// Recompute a dex file's SHA-1 signature (of everything after it) and then
/// its Adler-32 checksum (of everything after the checksum).
pub fn fix_dex_checksums(dex: &mut [u8]) -> Result<()> {
	use sha1::Digest;
	if dex.len() < 0x70 || !dex.starts_with(b"dex\n") {
		bail!("not a dex file");
	}
	let sig: [u8; 20] = sha1::Sha1::digest(&dex[32..]).into();
	dex[12..32].copy_from_slice(&sig);
	let sum = adler32(&dex[12..]);
	dex[8..12].copy_from_slice(&sum.to_le_bytes());
	Ok(())
}

fn adler32(b: &[u8]) -> u32 {
	let (mut a, mut s) = (1u32, 0u32);
	for chunk in b.chunks(5552) {
		for &x in chunk {
			a += x as u32;
			s += a;
		}
		a %= 65521;
		s %= 65521;
	}
	(s << 16) | a
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn adler32_known() {
		assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
	}

	#[test]
	fn v1_signature_names() {
		assert!(is_v1_signature("META-INF/MANIFEST.MF"));
		assert!(is_v1_signature("META-INF/BNDLTOOL.RSA"));
		assert!(is_v1_signature("META-INF/BNDLTOOL.SF"));
		assert!(!is_v1_signature("META-INF/androidx/core/LICENSE.txt"));
		assert!(!is_v1_signature("META-INF/services/x.SF"));
	}

	#[test]
	fn dex_names() {
		assert!(is_dex("classes.dex") && is_dex("classes12.dex"));
		assert!(!is_dex("classes.dex.bak") && !is_dex("assets/classes.dex"));
	}
}
