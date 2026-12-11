//! Acquire an unmodified Windows build from the same Phoenix distribution used by bd download.
//! Builds are published once, after checking the entire compressed download and its package metadata.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::Path;

#[derive(Deserialize)]
struct Manifest {
	full: Package,
}

#[derive(Deserialize)]
struct Package {
	host_version: Vec<u32>,
	package_sha256: String,
	package_size: u64,
	url: String,
}

pub const EXE: &str = "Discord.exe";

/// Published directories have a version and a full digest. Staging folders and incomplete copies are skipped.
pub fn cached(cache: &Path, arch: &str) -> Option<std::path::PathBuf> {
	fs::read_dir(cache.join(arch))
		.ok()?
		.flatten()
		.filter_map(|e| {
			let name = e.file_name().into_string().ok()?;
			let (version, hash) = name.split_once('-')?;
			if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
				return None;
			}
			let version = version.split('.').map(str::parse::<u32>).collect::<Result<Vec<_>, _>>().ok()?;
			let exe = e.path().join(EXE);
			is_phoenix_exe(&exe).then_some((version, e.metadata().ok()?.modified().ok()?, exe))
		})
		.max()
		.map(|(_, _, exe)| exe)
}

#[cfg(windows)]
pub fn prepare(cache: &Path, arch: &str) -> Result<std::path::PathBuf> {
	let endpoint = format!("https://updates.discord.com/distributions/phoenix/manifests/latest?channel=stable&platform=win&arch={arch}");
	let package = ureq::get(&endpoint)
		.call()
		.context("fetching the Windows Phoenix manifest")?
		.into_json::<Manifest>()?
		.full;
	package.install(cache, arch, || {
		Ok(ureq::get(&package.url).call().context("downloading Windows Phoenix")?.into_reader())
	})
}

impl Package {
	fn install(&self, cache: &Path, arch: &str, download: impl FnOnce() -> Result<Box<dyn Read>>) -> Result<std::path::PathBuf> {
		ensure!(matches!(arch, "x64" | "arm64"), "unknown Windows architecture {arch}");
		ensure!(!self.host_version.is_empty() && self.package_size > 0, "incomplete Phoenix manifest");
		ensure!(
			self.package_sha256.len() == 64 && self.package_sha256.bytes().all(|b| b.is_ascii_hexdigit()),
			"invalid package SHA-256"
		);
		let version = self.host_version.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
		let digest = self.package_sha256.to_ascii_lowercase();
		let expected_url = format!("https://stable.dl2.discordapp.net/distro/phoenix/stable/win/{arch}/{version}/full.distro");
		ensure!(self.url == expected_url, "unexpected Windows Phoenix package URL");
		let cache = cache.join(arch);
		let dest = cache.join(format!("{version}-{digest}"));
		let exe = dest.join(EXE);
		if is_phoenix_exe(&exe) {
			return Ok(exe);
		}
		fs::create_dir_all(&cache)?;
		let stage = tempfile::Builder::new().prefix(".prepare-").tempdir_in(&cache)?;
		let mut archive = tempfile::tempfile_in(stage.path())?;
		eprintln!("Downloading Phoenix {version} for Windows {arch} ({} MiB)", self.package_size >> 20);
		let mut reader = download()?.take(self.package_size.saturating_add(1));
		let mut hash = Sha256::new();
		let mut buf = [0u8; 65536];
		let mut size = 0u64;
		loop {
			let n = reader.read(&mut buf)?;
			if n == 0 {
				break;
			}
			size += n as u64;
			archive.write_all(&buf[..n])?;
			hash.update(&buf[..n]);
		}
		ensure!(
			size == self.package_size && format!("{:x}", hash.finalize()) == digest,
			"package size or SHA-256 differs from Discord's manifest"
		);
		archive.rewind()?;
		let files = stage.path().join("files");
		unpack(brotli_decompressor::Decompressor::new(archive, 65536), &files)?;
		match fs::rename(&files, &dest) {
			Ok(()) => (),
			Err(_) if is_phoenix_exe(&exe) => (), // another launcher published the same complete build
			Err(e) => return Err(e).context("publishing verified Windows Phoenix package"),
		}
		Ok(exe)
	}
}

fn unpack(reader: impl Read, files: &Path) -> Result<()> {
	let mut archive = tar::Archive::new(reader);
	for entry in archive.entries()? {
		let mut entry = entry?;
		let path = entry.path()?;
		let Ok(relative) = path.strip_prefix("files") else { continue };
		// Accept only ordinary package files, with the same filename semantics on both hosts.
		for part in relative.components() {
			let std::path::Component::Normal(name) = part else {
				anyhow::bail!("invalid package path {path:?}")
			};
			let name = name.to_str().context("non-Unicode package path")?;
			ensure!(
				!name.contains([':', '\\']) && !name.ends_with(['.', ' ']),
				"invalid Windows filename {name}"
			);
		}
		let out = files.join(relative);
		if entry.header().entry_type().is_dir() {
			fs::create_dir_all(out)?;
			continue;
		}
		ensure!(entry.header().entry_type().is_file(), "unexpected package entry {path:?}");
		fs::create_dir_all(out.parent().context("missing package directory")?)?;
		io::copy(&mut entry, &mut File::create_new(out)?)?;
	}
	ensure!(is_phoenix_exe(&files.join(EXE)), "incomplete or unrecognized Windows Phoenix package");
	Ok(())
}

pub fn is_phoenix_exe(exe: &Path) -> bool {
	let (Some(dir), Some(name)) = (exe.parent(), exe.file_name().and_then(|n| n.to_str())) else {
		return false;
	};
	if !name.to_ascii_lowercase().starts_with("discord") || !exe.is_file() {
		return false;
	}
	#[derive(Deserialize)]
	struct Metadata {
		platform: String,
		runtime_executable: String,
	}
	let meta = File::open(dir.join("discord-packaging.json"))
		.ok()
		.and_then(|f| serde_json::from_reader::<_, Metadata>(f).ok());
	meta.is_some_and(|m| m.platform == "win" && m.runtime_executable.eq_ignore_ascii_case(name)) && dir.join("discord_media_core.dll").is_file()
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::io::Cursor;

	fn pkg() -> Package {
		Package {
			host_version: vec![2, 0, 10],
			package_sha256: "0".repeat(64),
			package_size: 4,
			url: "https://stable.dl2.discordapp.net/distro/phoenix/stable/win/x64/2.0.10/full.distro".into(),
		}
	}

	fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
		let mut tar = tar::Builder::new(Vec::new());
		for &(path, bytes) in entries {
			let mut h = tar::Header::new_gnu();
			h.set_size(bytes.len() as u64);
			h.set_mode(0o644);
			tar.append_data(&mut h, path, bytes).unwrap();
		}
		tar.into_inner().unwrap()
	}

	const META: &[u8] = br#"{"platform":"win","runtime_executable":"Discord.exe"}"#;

	#[test]
	fn unpacks_only_windows_payload_and_preserves_companions() {
		let dir = tempfile::tempdir().unwrap();
		let bytes = archive(&[
			("delta_manifest.json", b"unused"),
			("files/Discord.exe", b"fixture"),
			("files/discord-packaging.json", META),
			("files/modules/clips/helper.dll", b"helper"),
			("files/discord_media_core.dll", b"media"),
		]);
		unpack(&bytes[..], dir.path()).unwrap();
		assert_eq!(fs::read(dir.path().join("modules/clips/helper.dll")).unwrap(), b"helper");
		assert!(!dir.path().join("delta_manifest.json").exists());
	}

	#[test]
	fn rejects_wrong_runtime_and_incomplete_or_corrupt_downloads() {
		let dir = tempfile::tempdir().unwrap();
		let invalid = archive(&[("files/Discord.exe", b"fixture"), ("files/discord-packaging.json", b"{}")]);
		assert!(unpack(&invalid[..], dir.path()).is_err());
		let p = pkg();
		assert!(p.install(dir.path(), "arm64", || panic!("wrong architecture contacted CDN")).is_err());
		for bytes in [b"x".as_slice(), b"four"] {
			let err = p.install(dir.path(), "x64", || Ok(Box::new(Cursor::new(bytes)))).unwrap_err();
			assert!(err.to_string().contains("SHA-256"));
		}
		assert!(cached(dir.path(), "x64").is_none());
		assert_eq!(fs::read_dir(dir.path().join("x64")).unwrap().count(), 0);
	}

	#[test]
	fn cache_selects_latest_complete_architecture_specific_build() {
		let dir = tempfile::tempdir().unwrap();
		let hash = "a".repeat(64);
		for version in ["2.0.9", "2.0.10", "2.0.11"] {
			let path = dir.path().join("x64").join(format!("{version}-{hash}"));
			fs::create_dir_all(&path).unwrap();
			fs::write(path.join(EXE), b"fixture").unwrap();
			if version != "2.0.11" {
				fs::write(path.join("discord-packaging.json"), META).unwrap();
				fs::write(path.join("discord_media_core.dll"), b"fixture").unwrap();
			}
		}
		assert_eq!(
			cached(dir.path(), "x64").unwrap(),
			dir.path().join("x64").join(format!("2.0.10-{hash}")).join(EXE)
		);
		assert_eq!(cached(dir.path(), "arm64"), None);
	}

	/// Exercise the production installer offline against a downloaded official manifest and package.
	#[test]
	#[ignore = "set BD_TEST_MANIFEST, BD_TEST_DISTRO and BD_TEST_ARCH to a matching official Windows package"]
	fn official_package() {
		let arch = std::env::var("BD_TEST_ARCH").unwrap();
		let m: Manifest = serde_json::from_reader(File::open(std::env::var_os("BD_TEST_MANIFEST").unwrap()).unwrap()).unwrap();
		let cache = tempfile::tempdir().unwrap();
		let exe = m
			.full
			.install(cache.path(), &arch, || {
				Ok(Box::new(File::open(std::env::var_os("BD_TEST_DISTRO").unwrap())?))
			})
			.unwrap();
		assert_eq!(cached(cache.path(), &arch), Some(exe.clone()));
		assert_eq!(
			m.full.install(cache.path(), &arch, || panic!("cache hit downloaded a package")).unwrap(),
			exe
		);
	}
}
