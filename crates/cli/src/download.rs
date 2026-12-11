//! `bd download`: fetch a Phoenix build from Discord's update server into
//! `phoenix-builds/<build>.app`.
//!
//! The manifest (`…/manifests/latest?channel=…&platform=osx&arch=arm64`)
//! names the full package (`full.url`, `full.package_sha256`,
//! `full.package_size`): a brotli stream of a tar holding the app, called
//! "Discord Development.app" or "Discord Phoenix.app" depending on the
//! channel. It is streamed (download → SHA-256 → brotli → tar) into a
//! temporary folder, checked against the manifest's hash, and moved to
//! `<CFBundleVersion>.app`. Existing builds are never touched.

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

const MANIFEST: &str = "https://updates.discord.com/distributions/phoenix/manifests/latest";

/// The app names a package may hold (the channel decides which).
const APP_NAMES: [&str; 2] = ["Discord Development.app", "Discord Phoenix.app"];

/// A reader that shows how much has passed through it.
pub struct Progress<R> {
	inner: R,
	read: u64,
	total: u64,
	last_report: u64,
}

impl<R> Progress<R> {
	pub fn new(inner: R, total: u64) -> Self {
		Self {
			inner,
			read: 0,
			total,
			last_report: 0,
		}
	}
}

impl<R: Read> Read for Progress<R> {
	fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
		let n = self.inner.read(buf)?;
		self.read += n as u64;
		report(self.read, self.total, &mut self.last_report, n == 0);
		Ok(n)
	}
}

/// Progress every 16 MB (and at the end).
fn report(read: u64, total: u64, last_report: &mut u64, done: bool) {
	if read - *last_report >= 16 << 20 || (done && read != *last_report) {
		*last_report = read;
		if total > 0 {
			eprint!("\r  {:>4} / {} MB ({:.0}%)", read >> 20, total >> 20, read as f64 * 100.0 / total as f64);
		} else {
			eprint!("\r  {} MB", read >> 20);
		}
	}
}

/// A reader that hashes and counts what passes through it.
struct Hashing<R> {
	inner: R,
	hash: Sha256,
	read: u64,
	total: u64,
	last_report: u64,
}

impl<R: Read> Read for Hashing<R> {
	fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
		let n = self.inner.read(buf)?;
		self.hash.update(&buf[..n]);
		self.read += n as u64;
		report(self.read, self.total, &mut self.last_report, n == 0);
		Ok(n)
	}
}

/// Download a build of `channel` into `dir`: the latest (from the manifest,
/// SHA-256 checked), or the given host `version` (e.g. "2.0.1": the update
/// server keeps a few; no manifest, so no checksum). Returns the new app's path.
pub fn download(dir: &Path, channel: &str, version: Option<&str>, force: bool) -> Result<PathBuf> {
	let (pkg, want_sha, size, host) = match version {
		Some(v) => {
			let pkg = format!("https://{channel}.dl2.discordapp.net/distro/phoenix/{channel}/osx/arm64/{v}/full.distro");
			eprintln!("(a pinned version has no manifest: the download can't be checksummed)");
			(pkg, None, 0, v.to_owned())
		}
		None => {
			let url = format!("{MANIFEST}?channel={channel}&platform=osx&arch=arm64");
			eprintln!("manifest: {url}");
			let manifest: serde_json::Value = ureq::get(&url)
				.call()
				.with_context(|| format!("fetching {url}"))?
				.into_json()
				.context("manifest isn't JSON")?;
			let full = manifest.get("full").context("manifest has no `full` package")?;
			let pkg = full.get("url").and_then(|v| v.as_str()).context("manifest has no `full.url`")?.to_owned();
			let want_sha = full.get("package_sha256").and_then(|v| v.as_str()).map(str::to_ascii_lowercase);
			let size = full.get("package_size").and_then(|v| v.as_u64()).unwrap_or(0);
			let host = full
				.get("host_version")
				.and_then(|v| v.as_array())
				.map(|v| v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("."))
				.unwrap_or_default();
			(pkg, want_sha, size, host)
		}
	};
	let pkg = pkg.as_str();
	eprintln!("package {host} ({} MB): {pkg}", size >> 20);

	std::fs::create_dir_all(dir)?;
	let tmp = dir.join(format!(".download-{}", std::process::id()));
	if tmp.exists() {
		std::fs::remove_dir_all(&tmp)?;
	}
	std::fs::create_dir_all(&tmp)?;
	let result = (|| -> Result<PathBuf> {
		let body = ureq::get(pkg).call().with_context(|| format!("downloading {pkg}"))?.into_reader();
		let mut hashing = Hashing {
			inner: body,
			hash: Sha256::new(),
			read: 0,
			total: size,
			last_report: 0,
		};
		{
			let brotli = brotli_decompressor::Decompressor::new(&mut hashing, 1 << 16);
			let mut tar = tar::Archive::new(brotli);
			tar.set_preserve_permissions(true);
			tar.set_preserve_mtime(true);
			tar.unpack(&tmp).context("unpacking the package (brotli → tar)")?;
		}
		// (whatever the tar didn't read, so the hash covers the whole file)
		std::io::copy(&mut hashing, &mut std::io::sink())?;
		eprintln!();
		let got = format!("{:x}", hashing.hash.finalize());
		match &want_sha {
			Some(w) if *w != got => bail!("SHA-256 mismatch: manifest says {w}, download is {got}"),
			Some(_) => eprintln!("SHA-256 ok ({got})"),
			None => eprintln!("(manifest gives no SHA-256; download is {got})"),
		}
		let app = find_app(&tmp).with_context(|| format!("no {} in the package", APP_NAMES.join(" or ")))?;
		let build = bundle_version(&app)?;
		let dest = dir.join(format!("{build}.app"));
		if dest.exists() {
			if !force {
				bail!("{} already exists (pass --force to replace it)", dest.display());
			}
			std::fs::remove_dir_all(&dest)?;
		}
		std::fs::rename(&app, &dest)?;
		eprintln!("{} → {}", app.file_name().unwrap_or_default().to_string_lossy(), dest.display());
		Ok(dest)
	})();
	let _ = std::fs::remove_dir_all(&tmp);
	result
}

/// The app in an unpacked package: one of the known names, at the top or one
/// folder down; else any single `.app` there.
fn find_app(root: &Path) -> Option<PathBuf> {
	let mut dirs = vec![root.to_path_buf()];
	if let Ok(rd) = std::fs::read_dir(root) {
		dirs.extend(
			rd.flatten()
				.map(|e| e.path())
				.filter(|p| p.is_dir() && p.extension().is_none_or(|e| e != "app")),
		);
	}
	for d in &dirs {
		for name in APP_NAMES {
			let p = d.join(name);
			if p.is_dir() {
				return Some(p);
			}
		}
	}
	let apps: Vec<PathBuf> = dirs
		.iter()
		.filter_map(|d| std::fs::read_dir(d).ok())
		.flat_map(|rd| rd.flatten().map(|e| e.path()))
		.filter(|p| p.extension().is_some_and(|e| e == "app"))
		.collect();
	(apps.len() == 1).then(|| apps[0].clone())
}

/// `CFBundleVersion` of an app (Phoenix's build number).
fn bundle_version(app: &Path) -> Result<String> {
	let plist = app.join("Contents/Info.plist");
	let v: plist::Value = plist::from_file(&plist).with_context(|| format!("reading {}", plist.display()))?;
	let build = v
		.as_dictionary()
		.and_then(|d| d.get("CFBundleVersion"))
		.and_then(|v| v.as_string())
		.context("no CFBundleVersion in Info.plist")?;
	if build.is_empty() || !build.chars().all(|c| c.is_ascii_alphanumeric() || c == '.') {
		bail!("unexpected CFBundleVersion {build:?}");
	}
	Ok(build.to_owned())
}
