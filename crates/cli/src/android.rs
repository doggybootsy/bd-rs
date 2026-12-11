//! `bd download-android`: fetch Discord's Android app (split APKs) from the
//! Vendetta tracker into `phoenix-builds/android-<version code>/`.
//!
//! The tracker mirrors Google Play: `/tracker/index` names the latest
//! version code of each channel (`{"latest":{"stable":…,"beta":…,"alpha":…}}`)
//! and `/tracker/download/<code>/<split>` serves one split APK (`base`,
//! `config.arm64_v8a`, `config.xxhdpi`, `config.en`, …). The splits go to a
//! temporary folder, are checked to be zip archives, and the folder is moved
//! into place. Existing builds are never touched without `--force`.

use anyhow::{Context, Result, bail};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

const TRACKER: &str = "https://tracker.vendetta.rocks/tracker";

/// What an arm64 emulator or phone needs: the app, its native code, one
/// screen density and English strings.
pub const DEFAULT_SPLITS: [&str; 4] = ["base", "config.arm64_v8a", "config.xxhdpi", "config.en"];

/// A version as the tracker names it: a version code ("359208"), or a
/// version name ("359.208" → major × 1000 + minor).
fn version_code(v: &str) -> Result<u64> {
	let v = v.trim();
	if let Some((major, minor)) = v.split_once('.') {
		let major: u64 = major.parse().with_context(|| format!("bad version {v:?}"))?;
		let minor: u64 = minor.parse().with_context(|| format!("bad version {v:?}"))?;
		if minor >= 1000 {
			bail!("bad version {v:?} (minor ≥ 1000)");
		}
		return Ok(major * 1000 + minor);
	}
	v.parse().with_context(|| format!("bad version {v:?} (want e.g. 359208 or 359.208)"))
}

/// The latest version code of `channel` (stable, beta or alpha).
fn latest(channel: &str) -> Result<u64> {
	let url = format!("{TRACKER}/index");
	let index: serde_json::Value = ureq::get(&url)
		.call()
		.with_context(|| format!("fetching {url}"))?
		.into_json()
		.context("tracker index isn't JSON")?;
	let latest = index.get("latest").context("tracker index has no `latest`")?;
	latest.get(channel).and_then(|v| v.as_u64()).with_context(|| {
		let known: Vec<&str> = latest.as_object().map(|o| o.keys().map(String::as_str).collect()).unwrap_or_default();
		format!("no channel {channel:?} on the tracker (it has: {})", known.join(", "))
	})
}

/// Download `splits` of `channel`'s latest build (or `version`) into
/// `dir/android-<code>/`. Returns that folder.
pub fn download(dir: &Path, channel: &str, version: Option<&str>, splits: &[String], force: bool) -> Result<PathBuf> {
	let code = match version {
		Some(v) => version_code(v)?,
		None => latest(channel)?,
	};
	eprintln!("Discord for Android {}.{} ({code})", code / 1000, code % 1000);
	let dest = dir.join(format!("android-{code}"));
	if dest.exists() && !force {
		bail!("{} already exists (pass --force to replace it)", dest.display());
	}

	std::fs::create_dir_all(dir)?;
	let tmp = dir.join(format!(".download-android-{}", std::process::id()));
	if tmp.exists() {
		std::fs::remove_dir_all(&tmp)?;
	}
	std::fs::create_dir_all(&tmp)?;
	let result = (|| -> Result<()> {
		for split in splits {
			if split.is_empty() || !split.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_') {
				bail!("bad split name {split:?}");
			}
			let url = format!("{TRACKER}/download/{code}/{split}");
			eprintln!("{split}: {url}");
			let resp = ureq::get(&url).call().with_context(|| format!("downloading {url}"))?;
			let total = resp.header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
			let mut body = crate::download::Progress::new(resp.into_reader(), total);
			let path = tmp.join(format!("{split}.apk"));
			let mut out = std::fs::File::create(&path)?;
			std::io::copy(&mut body, &mut out).with_context(|| format!("writing {}", path.display()))?;
			eprintln!();
			// (an APK is a zip: anything else is an error page)
			let mut magic = [0u8; 4];
			std::fs::File::open(&path)?.read_exact(&mut magic).ok();
			if magic != *b"PK\x03\x04" {
				bail!("{split} isn't an APK (the tracker may not have it for {code})");
			}
		}
		Ok(())
	})();
	if let Err(e) = result {
		let _ = std::fs::remove_dir_all(&tmp);
		return Err(e);
	}
	if dest.exists() {
		std::fs::remove_dir_all(&dest)?;
	}
	std::fs::rename(&tmp, &dest)?;
	Ok(dest)
}

#[cfg(test)]
mod tests {
	use super::version_code;

	#[test]
	fn version_names_and_codes() {
		assert_eq!(version_code("359208").unwrap(), 359208);
		assert_eq!(version_code("359.208").unwrap(), 359208);
		assert_eq!(version_code("357.17").unwrap(), 357017);
		assert!(version_code("357.1000").is_err());
		assert!(version_code("latest").is_err());
	}
}

// ------------------------------------------------------------------ bd android-patch

/// The Android SDK: `$ANDROID_HOME`, `$ANDROID_SDK_ROOT`, or Android Studio's
/// default place.
fn sdk() -> Result<PathBuf> {
	let p = std::env::var_os("ANDROID_HOME")
		.or_else(|| std::env::var_os("ANDROID_SDK_ROOT"))
		.map(PathBuf::from)
		.or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join("Library/Android/sdk")))
		.context("no Android SDK: set ANDROID_HOME")?;
	if !p.is_dir() {
		bail!("no Android SDK at {} (install Android Studio, or set ANDROID_HOME)", p.display());
	}
	Ok(p)
}

/// The newest version folder in `dir` (`ndk/29.0.…`, `build-tools/36.0.0`).
fn newest(dir: &Path) -> Result<PathBuf> {
	let key = |p: &PathBuf| -> Vec<u64> {
		p.file_name()
			.and_then(|n| n.to_str())
			.map(|n| n.split(|c: char| !c.is_ascii_digit()).filter_map(|x| x.parse().ok()).collect())
			.unwrap_or_default()
	};
	std::fs::read_dir(dir)
		.with_context(|| format!("no {} (install it with Android Studio's SDK Manager)", dir.display()))?
		.flatten()
		.map(|e| e.path())
		.filter(|p| p.is_dir())
		.max_by_key(key)
		.with_context(|| format!("nothing in {}", dir.display()))
}

/// A JDK for the SDK's Java tools (apksigner, keytool): `$JAVA_HOME`, else
/// Android Studio's own.
fn java_home() -> Option<PathBuf> {
	std::env::var_os("JAVA_HOME").map(PathBuf::from).or_else(|| {
		let jbr = PathBuf::from("/Applications/Android Studio.app/Contents/jbr/Contents/Home");
		jbr.is_dir().then_some(jbr)
	})
}

fn run(cmd: &mut Command) -> Result<String> {
	let out = cmd.output().with_context(|| format!("spawn {cmd:?}"))?;
	let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
	if !out.status.success() {
		bail!("{cmd:?} failed ({}):\n{}", out.status, text.trim());
	}
	Ok(text)
}

/// The dev signing key (made on first use). Every build is signed with it, so
/// a new build installs over the last one and keeps the app's data (login).
fn keystore(repo: &Path) -> Result<PathBuf> {
	let ks = repo.join(".dev/android.keystore");
	if !ks.exists() {
		std::fs::create_dir_all(ks.parent().unwrap())?;
		let keytool = java_home().map(|j| j.join("bin/keytool")).unwrap_or_else(|| "keytool".into());
		run(Command::new(keytool).args(["-genkeypair", "-keystore"]).arg(&ks).args([
			"-storepass",
			KEY_PASS,
			"-keypass",
			KEY_PASS,
			"-alias",
			KEY_ALIAS,
			"-keyalg",
			"RSA",
			"-keysize",
			"2048",
			"-validity",
			"10000",
			"-dname",
			"CN=BetterDiscord dev",
		]))?;
		eprintln!("made the signing key {}", ks.display());
	}
	Ok(ks)
}
const KEY_PASS: &str = "bdandroid";
const KEY_ALIAS: &str = "bd";

/// The newest `phoenix-builds/android-*` download.
fn newest_download(builds: &Path) -> Result<PathBuf> {
	std::fs::read_dir(builds)?
		.flatten()
		.map(|e| e.path())
		.filter(|p| p.is_dir() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("android-")))
		.max_by_key(|p| {
			p.file_name()
				.and_then(|n| n.to_str())
				.and_then(|n| n["android-".len()..].parse::<u64>().ok())
		})
		.context("no phoenix-builds/android-* (fetch one with `bd download-android`)")
}

/// The runtime's Java half (`crates/runtime-android/java`) compiled and
/// dexed: javac against the newest platform's `android.jar`, then the
/// build-tools' `d8`. Returns the `classes.dex`.
fn java_dex(repo: &Path, sdk: &Path, tools: &Path) -> Result<PathBuf> {
	let android_jar = newest(&sdk.join("platforms"))?.join("android.jar");
	let src = repo.join("crates/runtime-android/java");
	let out = repo.join("target/android-java");
	let classes = out.join("classes");
	let _ = std::fs::remove_dir_all(&out);
	std::fs::create_dir_all(&classes)?;
	let mut sources = vec![];
	let mut stack = vec![src.clone()];
	while let Some(d) = stack.pop() {
		for e in std::fs::read_dir(&d).with_context(|| format!("read {}", d.display()))?.flatten() {
			let p = e.path();
			if p.is_dir() {
				stack.push(p);
			} else if p.extension().is_some_and(|x| x == "java") {
				sources.push(p);
			}
		}
	}
	let jdk = java_home();
	let javac = jdk.as_ref().map(|j| j.join("bin/javac")).unwrap_or_else(|| "javac".into());
	eprintln!("compiling the runtime's Java ({} files)", sources.len());
	run(Command::new(javac)
		.args(["--release", "11", "-Xlint:-options", "-classpath"])
		.arg(&android_jar)
		.arg("-d")
		.arg(&classes)
		.args(&sources))?;
	let mut class_files = vec![];
	let mut stack = vec![classes.clone()];
	while let Some(d) = stack.pop() {
		for e in std::fs::read_dir(&d)?.flatten() {
			let p = e.path();
			if p.is_dir() {
				stack.push(p);
			} else if p.extension().is_some_and(|x| x == "class") {
				class_files.push(p);
			}
		}
	}
	let mut d8 = Command::new(tools.join("d8"));
	if let Some(j) = &jdk {
		d8.env("JAVA_HOME", j);
	}
	run(d8
		.args(["--release", "--min-api", "26", "--lib"])
		.arg(&android_jar)
		.arg("--output")
		.arg(&out)
		.args(&class_files))?;
	Ok(out.join("classes.dex"))
}

/// `bd android-patch`: build BD's Android runtime, patch Discord's splits
/// with it into `dist/android-<…>/`, align and sign them, and (`install`) put
/// them on the connected device or emulator. Returns the output folder.
pub fn patch(repo: &Path, src: Option<&Path>, debug: bool, install: bool) -> Result<PathBuf> {
	let src = match src {
		Some(s) => s.to_path_buf(),
		None => newest_download(&repo.join("phoenix-builds"))?,
	};
	let sdk = sdk()?;
	let ndk = newest(&sdk.join("ndk"))?;
	let host = if cfg!(target_os = "macos") { "darwin-x86_64" } else { "linux-x86_64" };
	let linker = ndk.join(format!("toolchains/llvm/prebuilt/{host}/bin/aarch64-linux-android24-clang"));
	if !linker.exists() {
		bail!("no {} in the NDK", linker.display());
	}
	let tools = newest(&sdk.join("build-tools"))?;

	// 1. BD's runtime for arm64 Android (with its Java half as dex)
	let dex = java_dex(repo, &sdk, &tools)?;
	eprintln!("building runtime-android ({})", if debug { "debug" } else { "release" });
	let mut c = Command::new(std::env::var("CARGO").unwrap_or("cargo".into()));
	c.current_dir(repo)
		.args(["build", "-p", "runtime-android", "--target", "aarch64-linux-android"])
		.env("CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER", &linker)
		.env("BD_ANDROID_DEX", &dex);
	if !debug {
		c.arg("--release");
	}
	let st = c.status().context("spawn cargo")?;
	if !st.success() {
		bail!("building runtime-android failed");
	}
	let so = repo.join(format!(
		"target/aarch64-linux-android/{}/{}",
		if debug { "debug" } else { "release" },
		patcher::android::RUNTIME_SO
	));
	let runtime = std::fs::read(&so).with_context(|| format!("read {}", so.display()))?;

	// 2. patched splits (unsigned), then aligned + signed
	let name = src.file_name().context("bad source folder")?.to_string_lossy().into_owned();
	let out = repo.join("dist").join(&name);
	let unsigned = out.join(".unsigned");
	if out.exists() {
		std::fs::remove_dir_all(&out)?;
	}
	eprintln!("patching {}", src.display());
	for line in patcher::android::patch(&src, &unsigned, &runtime)? {
		eprintln!("  {line}");
	}
	let ks = keystore(repo)?;
	let mut signed = vec![];
	for apk in patcher::android::splits(&unsigned)? {
		let dst = out.join(apk.file_name().unwrap());
		run(Command::new(tools.join("zipalign")).args(["-f", "-P", "16", "4"]).arg(&apk).arg(&dst))?;
		let mut sign = Command::new(tools.join("apksigner"));
		if let Some(j) = java_home() {
			sign.env("JAVA_HOME", j);
		}
		run(sign
			.args(["sign", "--ks"])
			.arg(&ks)
			.args(["--ks-pass", &format!("pass:{KEY_PASS}"), "--ks-key-alias", KEY_ALIAS])
			.arg(&dst))?;
		let _ = std::fs::remove_file(dst.with_extension("apk.idsig"));
		signed.push(dst);
	}
	std::fs::remove_dir_all(&unsigned)?;
	eprintln!("signed {} splits into {}", signed.len(), out.display());

	// 3. onto the device
	if install {
		let adb = sdk.join("platform-tools/adb");
		eprintln!("installing");
		let r = run(Command::new(&adb).args(["install-multiple", "-r"]).args(&signed));
		match r {
			Ok(_) => eprintln!("installed (the app restarts when you next open it)"),
			Err(e) if e.to_string().contains("INSTALL_FAILED_UPDATE_INCOMPATIBLE") => bail!(
				"the installed Discord is signed with a different key (the stock app, or a build from another machine). \
				 Android only replaces it after an uninstall, which erases its data (you'll be logged out): \
				 `{} uninstall com.discord`, then run this again",
				adb.display()
			),
			Err(e) => return Err(e),
		}
	}
	Ok(out)
}
