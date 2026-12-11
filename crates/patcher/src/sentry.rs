//! Turn off Phoenix's crash reports: its Sentry DSN is compiled in and no
//! environment variable overrides it in release builds, so the DSN text is
//! overwritten (same length) with something that doesn't parse. Phoenix then
//! logs "crash reports: the DSN didn't parse" and sends nothing.

use anyhow::{Context, Result, bail};
use std::path::Path;

/// Replacement text; padded with `.` to the DSN's length.
const OFF: &[u8] = b"bd:sentry-off";

/// Byte ranges of every Sentry DSN in `bytes`: `https://<32 hex>@<host>.sentry.io/<digits>`.
pub fn find(bytes: &[u8]) -> Vec<std::ops::Range<usize>> {
	let mut out = Vec::new();
	for at in memchr::memmem::find_iter(bytes, b"sentry.io/") {
		let mut end = at + b"sentry.io/".len();
		let digits = end;
		while end < bytes.len() && bytes[end].is_ascii_digit() {
			end += 1;
		}
		if end == digits {
			continue;
		}
		// host: back to the `@`
		let mut i = at;
		while i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'.' || bytes[i - 1] == b'-') {
			i -= 1;
		}
		if i == 0 || bytes[i - 1] != b'@' {
			continue;
		}
		let key_end = i - 1;
		let mut k = key_end;
		while k > 0 && bytes[k - 1].is_ascii_hexdigit() {
			k -= 1;
		}
		if key_end - k < 16 || k < 8 || &bytes[k - 8..k] != b"https://" {
			continue;
		}
		out.push(k - 8..end);
	}
	out
}

/// Blank every DSN in `bytes`. Returns how many.
pub fn disable(bytes: &mut [u8]) -> usize {
	let found = find(bytes);
	for r in &found {
		let dst = &mut bytes[r.clone()];
		dst.fill(b'.');
		let n = OFF.len().min(dst.len());
		dst[..n].copy_from_slice(&OFF[..n]);
	}
	found.len()
}

pub fn disable_file(path: &Path) -> Result<usize> {
	let mut bytes = std::fs::read(path).with_context(|| format!("read {path:?}"))?;
	let n = disable(&mut bytes);
	if n == 0 {
		if memchr::memmem::find(&bytes, OFF).is_some() {
			return Ok(0); // already off
		}
		bail!("no Sentry DSN in {path:?}");
	}
	std::fs::write(path, bytes).with_context(|| format!("write {path:?}"))?;
	Ok(n)
}

/// Blank the DSNs in every file under `dir` (an iOS `.app`: the executable,
/// frameworks, extensions and the `Info.plist` keys holding a DSN, such as
/// PhoenixFatClient's `LDSentryDSN`). Same-length edits, so binary plists stay
/// valid. Returns the files changed and how many DSNs each had.
pub fn disable_tree(dir: &Path) -> Result<Vec<(std::path::PathBuf, usize)>> {
	let mut changed = Vec::new();
	let mut stack = vec![dir.to_path_buf()];
	while let Some(d) = stack.pop() {
		for e in std::fs::read_dir(&d).with_context(|| format!("read {d:?}"))? {
			let e = e?;
			let t = e.file_type()?;
			let p = e.path();
			if t.is_dir() {
				if p.file_name().is_some_and(|n| n != "_CodeSignature") {
					stack.push(p);
				}
			} else if t.is_file() {
				let mut bytes = std::fs::read(&p).with_context(|| format!("read {p:?}"))?;
				let n = disable(&mut bytes);
				if n > 0 {
					std::fs::write(&p, bytes).with_context(|| format!("write {p:?}"))?;
					changed.push((p, n));
				}
			}
		}
	}
	changed.sort();
	Ok(changed)
}

/// A host that never resolves (`.invalid` is reserved for that), `len` long.
fn dead_host(len: usize) -> Vec<u8> {
	let mut h: Vec<u8> = b"bdsentryoff"
		.iter()
		.copied()
		.chain(std::iter::repeat(b'x'))
		.take(len.saturating_sub(8))
		.collect();
	h.extend_from_slice(b".invalid");
	h
}

/// Point every DSN in `bytes` at a host that never resolves, keeping it a
/// valid DSN: for Discord's Android (Java) Sentry, which throws on one that
/// doesn't parse. Same length, same text up to the host (a dex file keeps its
/// strings sorted, so the start mustn't change). Returns how many.
pub fn redirect(bytes: &mut [u8]) -> usize {
	let found = find(bytes);
	for r in &found {
		let at = r.start + bytes[r.clone()].iter().position(|&c| c == b'@').unwrap() + 1;
		let end = r.start + bytes[r.clone()].iter().rposition(|&c| c == b'/').unwrap();
		if end - at >= 9 {
			bytes[at..end].copy_from_slice(&dead_host(end - at));
		}
	}
	found.len()
}

/// [`redirect`] for UTF-16LE text (an Android binary manifest's strings).
pub fn redirect_utf16(bytes: &mut [u8]) -> usize {
	let mut n = 0;
	for parity in 0..2 {
		// the ASCII characters of the UTF-16 text, one byte each
		let units: Vec<usize> = (parity..bytes.len().saturating_sub(1)).step_by(2).collect();
		let mut narrow: Vec<u8> = units.iter().map(|&i| if bytes[i + 1] == 0 { bytes[i] } else { 0xff }).collect();
		let k = redirect(&mut narrow);
		if k > 0 {
			for (j, &i) in units.iter().enumerate() {
				if bytes[i + 1] == 0 {
					bytes[i] = narrow[j];
				}
			}
			n += k;
		}
	}
	n
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn redirects_dsn_keeping_its_start() {
		let dsn = b"https://bf46dfc4bf056a8290a99b9d2b0a93fe@o64374.ingest.us.sentry.io/4512273212899328";
		let mut b = [b"x\0".as_slice(), dsn, b"\0y"].concat();
		let len = b.len();
		assert_eq!(redirect(&mut b), 1);
		assert_eq!(b.len(), len);
		let s = String::from_utf8(b).unwrap();
		// (the host keeps its length: o64374.ingest.us.sentry.io is 26)
		assert!(
			s.contains("https://bf46dfc4bf056a8290a99b9d2b0a93fe@bdsentryoffxxxxxxx.invalid/4512273212899328"),
			"{s}"
		);
		assert!(find(s.as_bytes()).is_empty());
	}

	#[test]
	fn redirects_utf16() {
		let dsn = "https://bf46dfc4bf056a8290a99b9d2b0a93fe@o64374.ingest.us.sentry.io/45";
		let mut b: Vec<u8> = [0u8, 0].into_iter().chain(dsn.encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
		assert_eq!(redirect_utf16(&mut b), 1);
		let s = String::from_utf16(&b[2..].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).unwrap();
		assert!(s.ends_with(".invalid/45") && s.starts_with("https://bf46"), "{s}");
	}

	#[test]
	fn blanks_dsn_same_length() {
		let dsn = b"https://bf46dfc4bf056a8290a99b9d2b0a93fe@o64374.ingest.us.sentry.io/4512273212899328";
		let mut b = [b"}[{,:".as_slice(), dsn, b"discord-desktop-phoenix@0.1.0"].concat();
		let len = b.len();
		assert_eq!(disable(&mut b), 1);
		assert_eq!(b.len(), len);
		assert!(b.starts_with(b"}[{,:bd:sentry-off...."));
		assert!(b.ends_with(b".discord-desktop-phoenix@0.1.0"));
		assert!(find(&b).is_empty());
	}

	#[test]
	fn ignores_non_dsns() {
		let mut b = b"see https://docs.sentry.io/123 and https://x@sentry.io/ and user@o1.sentry.io/5".to_vec();
		assert_eq!(disable(&mut b), 0);
	}
}
