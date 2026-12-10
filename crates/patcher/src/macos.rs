//! macOS bundle patching.

use anyhow::{Context, Result, bail};
use plist::{Dictionary, Value};
use serde::Serialize;
use std::collections::BTreeMap;
use std::ffi::CString;
use std::hash::{DefaultHasher, Hasher};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const DYLIB_NAME: &str = "libbetterdiscord_desktop.dylib";

/// Entitlements we cannot keep on an ad-hoc signature (they need a
/// provisioning profile / Discord's team id). Prefix match.
const DROP_ENTITLEMENTS: &[&str] = &[
	"com.apple.application-identifier",
	"application-identifier",
	"com.apple.developer.",
	"keychain-access-groups",
	"com.apple.security.application-groups",
];

#[derive(Debug, Clone)]
pub struct PatchOptions {
	/// Stock `Discord Phoenix.app`
	pub source_app: PathBuf,
	/// Directory holding `<build>/BetterDiscord.app` clones
	pub out_root: PathBuf,
	/// Built runtime dylib
	pub dylib: PathBuf,
	/// Directory with compiled `Assets.car` + `<icon_name>.icns`
	pub icon_dir: Option<PathBuf>,
	pub icon_name: String,
	pub bundle_id: String,
	pub display_name: String,
	/// Added to Info.plist `LSEnvironment`
	pub env: BTreeMap<String, String>,
	/// Add `get-task-allow` so lldb can attach (dev builds)
	pub debuggable: bool,
	/// Directory of `<build>.symbols` (function names for builds shipped
	/// without them, made by `bd symbols`); the source build's is copied in
	/// as `Contents/Resources/bd-symbols.trie`
	pub symbols_dir: Option<PathBuf>,
	/// Builds with names (their own, or a `.symbols` in `symbols_dir`) to name
	/// a stripped build from when it has none: `.app`s or folders of them.
	/// Builds patched earlier (`<out_root>/<build>/reference`) are used too.
	pub references: Vec<PathBuf>,
}

#[derive(Serialize, PartialEq)]
struct Stamp {
	patcher: u32,
	source: String,
	build: String,
	dylib_hash: String,
	icon_hash: String,
	symbols_hash: String,
	bundle_id: String,
	env: BTreeMap<String, String>,
	debuggable: bool,
}

fn hash_file(p: &Path) -> Result<String> {
	let bytes = std::fs::read(p).with_context(|| format!("read {p:?}"))?;
	let mut h = DefaultHasher::new();
	h.write(&bytes);
	Ok(format!("{:016x}", h.finish()))
}

pub fn read_plist(p: &Path) -> Result<Dictionary> {
	Value::from_file(p)
		.with_context(|| format!("read plist {p:?}"))?
		.into_dictionary()
		.context("Info.plist is not a dict")
}

/// `CFBundleVersion` of a Phoenix bundle (e.g. "2233").
pub fn bundle_build(app: &Path) -> Result<String> {
	let d = read_plist(&app.join("Contents/Info.plist"))?;
	d.get("CFBundleVersion")
		.and_then(Value::as_string)
		.map(str::to_owned)
		.context("no CFBundleVersion")
}

pub fn bundle_id(app: &Path) -> Option<String> {
	let d = read_plist(&app.join("Contents/Info.plist")).ok()?;
	d.get("CFBundleIdentifier").and_then(Value::as_string).map(str::to_owned)
}

/// Patch (or reuse a cached patch of) `opts.source_app`. Returns the app path.
pub fn prepare(opts: &PatchOptions) -> Result<PathBuf> {
	let build = bundle_build(&opts.source_app)?;
	let source_exe = exe_of(&opts.source_app)?;
	let symbols = names_for(opts, &build, &source_exe);
	let stamp = Stamp {
		patcher: crate::PATCHER_VERSION,
		source: opts.source_app.display().to_string(),
		build: build.clone(),
		dylib_hash: hash_file(&opts.dylib)?,
		icon_hash: match &opts.icon_dir {
			Some(d) => hash_file(&d.join("Assets.car"))?,
			None => String::new(),
		},
		symbols_hash: match &symbols {
			Some(p) => hash_file(p)?,
			None => String::new(),
		},
		bundle_id: opts.bundle_id.clone(),
		env: opts.env.clone(),
		debuggable: opts.debuggable,
	};
	let stamp_json = serde_json::to_string_pretty(&stamp)?;
	let dest = opts.out_root.join(&build).join(format!("{}.app", opts.display_name));
	let stamp_path = dest.join("Contents/Resources/bd-stamp.json");
	if std::fs::read_to_string(&stamp_path).ok().as_deref() == Some(stamp_json.as_str()) {
		tracing::info!(target: "patcher", path = %dest.display(), "patched copy is up to date");
		return Ok(dest);
	}

	tracing::info!(target: "patcher", from = %opts.source_app.display(), to = %dest.display(), build, "patching");
	// replacing the bundle under a running instance crashes it
	let running = pids_running_from(&dest);
	if !running.is_empty() {
		anyhow::bail!(
			"{} is in use by pid(s) {running:?}; quit that instance before re-patching",
			dest.display()
		);
	}
	if dest.exists() {
		std::fs::remove_dir_all(&dest).with_context(|| format!("remove stale {dest:?}"))?;
	}
	std::fs::create_dir_all(dest.parent().unwrap())?;
	clone_tree(&opts.source_app, &dest)?;
	run(Command::new("xattr").arg("-cr").arg(&dest))?;

	let contents = dest.join("Contents");
	let _ = std::fs::remove_file(contents.join("embedded.provisionprofile"));

	// 1. runtime dylib
	let fw = contents.join("Frameworks");
	std::fs::copy(&opts.dylib, fw.join(DYLIB_NAME)).context("copy dylib")?;

	// 2. LC_LOAD_DYLIB
	let info_path = contents.join("Info.plist");
	let mut info = read_plist(&info_path)?;
	let exe = info
		.get("CFBundleExecutable")
		.and_then(Value::as_string)
		.context("no CFBundleExecutable")?
		.to_owned();
	let exe_path = contents.join("MacOS").join(&exe);
	// break the clone's block sharing for the exe before editing (CoW does this anyway)
	crate::macho::insert_load_dylib(&exe_path, &format!("@executable_path/../Frameworks/{DYLIB_NAME}"))?;
	// force the app-access experiment on (found by its name, no offsets)
	let patched = crate::experiment::patch_file(&exe_path)?;
	tracing::info!(target: "patcher", offset = patched.offset, address = format_args!("{:#x}", patched.address), "forced {}", crate::experiment::EXPERIMENT);
	// open the developer / staff gates (Developer settings, Experiments, DevTools), found by name
	match crate::gates::patch_file(&exe_path, symbols.as_deref()) {
		Ok(r) => {
			for f in &r.forced {
				tracing::info!(target: "patcher", gate = f.gate, address = format_args!("{:#x}", f.address), "forced open");
			}
			for (gate, why) in &r.skipped {
				tracing::warn!(target: "patcher", gate, "not forced: {why}");
			}
		}
		Err(e) => tracing::warn!(target: "patcher", "developer gates not patched: {e:#}"),
	}

	// no crash reports to Discord's Sentry (its DSN is compiled in)
	match crate::sentry::disable_file(&exe_path) {
		Ok(n) => tracing::info!(target: "patcher", dsns = n, "crash reports off"),
		Err(e) => tracing::warn!(target: "patcher", "crash reports left on: {e:#}"),
	}

	// 3. branding + isolation
	info.insert("CFBundleIdentifier".into(), opts.bundle_id.clone().into());
	info.insert("CFBundleName".into(), opts.display_name.clone().into());
	info.insert("CFBundleDisplayName".into(), opts.display_name.clone().into());
	info.insert("BDPhoenixBuild".into(), build.clone().into());
	for k in ["CFBundleURLTypes", "NSServices"] {
		info.remove(k); // don't steal discord:// or "Send to Discord" from stock Phoenix
	}
	if let Some(icon_dir) = &opts.icon_dir {
		let res = contents.join("Resources");
		std::fs::copy(icon_dir.join("Assets.car"), res.join("Assets.car")).context("copy Assets.car")?;
		let icns = format!("{}.icns", opts.icon_name);
		std::fs::copy(icon_dir.join(&icns), res.join(&icns)).context("copy icns")?;
		let _ = std::fs::remove_file(res.join("Discord.icns"));
		info.insert("CFBundleIconFile".into(), opts.icon_name.clone().into());
		info.insert("CFBundleIconName".into(), opts.icon_name.clone().into());
	}
	if let Some(p) = &symbols {
		std::fs::copy(p, contents.join("Resources/bd-symbols.trie")).with_context(|| format!("copy {p:?}"))?;
		tracing::info!(target: "patcher", from = %p.display(), "function names for this build");
	}
	let mut env = info.get("LSEnvironment").and_then(Value::as_dictionary).cloned().unwrap_or_default();
	for (k, v) in &opts.env {
		env.insert(k.clone(), v.clone().into());
	}
	info.insert("LSEnvironment".into(), Value::Dictionary(env));
	Value::Dictionary(info).to_file_xml(&info_path)?;

	// 4. re-sign inside-out
	sign_bundle_tree(&dest, opts.debuggable)?;

	// 5. hook sites: run the clone once to learn what the runtime hooks, then
	// bake those sites into the executable (the outer signing below covers it)
	match plan_hooks(&exe_path, &opts.env) {
		Ok(targets) => {
			let r = crate::bake::bake_file(&exe_path, &targets)?;
			tracing::info!(target: "patcher", planned = targets.len(), baked = r.baked, skipped = r.skipped.len(), "hook sites baked");
			for (t, why) in r.skipped.iter().take(20) {
				tracing::info!(target: "patcher", at = format_args!("{t:#x}"), "left to the runtime: {why}");
			}
		}
		Err(e) => tracing::warn!(target: "patcher", "no hook plan ({e:#}): every hook will patch code at runtime"),
	}

	// the stock executable, to name the next build from when Discord updates
	keep_reference(&opts.out_root.join(&build), &source_exe);

	std::fs::write(&stamp_path, stamp_json)?;
	// stamp lives inside the sealed bundle: re-sign the outer bundle once more
	sign_one(&dest, Some(&sanitized_entitlements(&dest, opts.debuggable)?))?;
	run(
		Command::new("/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister")
			.arg("-f")
			.arg(&dest),
	)
	.ok();
	tracing::info!(target: "patcher", path = %dest.display(), "patched");
	Ok(dest)
}

fn exe_of(app: &Path) -> Result<PathBuf> {
	let info = read_plist(&app.join("Contents/Info.plist"))?;
	let exe = info
		.get("CFBundleExecutable")
		.and_then(Value::as_string)
		.context("no CFBundleExecutable")?;
	Ok(app.join("Contents/MacOS").join(exe))
}

/// Generated names for a build live beside its clone (re-patching replaces
/// only the `.app`).
fn generated_names(out_root: &Path, build: &str) -> PathBuf {
	out_root.join(build).join("names.symbols")
}

fn has_own_names(exe: &Path) -> bool {
	crate::macho_file::MachO::open(exe)
		.ok()
		.and_then(|m| {
			m.exports_trie_bytes()
				.map(|t| betterdiscord::apple::symbols::find_orphan_root(t).is_some())
		})
		.unwrap_or(false)
}

/// Function names for `build` when its executable has none of its own: a
/// shipped `<build>.symbols`, ones generated earlier, or (first launch after
/// a Discord update) new ones matched from the nearest build that has names.
fn names_for(opts: &PatchOptions, build: &str, exe: &Path) -> Option<PathBuf> {
	let shipped = opts.symbols_dir.as_ref().map(|d| d.join(format!("{build}.symbols")));
	let generated = generated_names(&opts.out_root, build);
	if let Some(p) = shipped.into_iter().chain([generated.clone()]).find(|p| p.is_file()) {
		return Some(p);
	}
	if has_own_names(exe) {
		return None;
	}
	let Some((reference, names)) = pick_reference(opts, build) else {
		tracing::warn!(target: "patcher", build, "no function names and no named build to match them from: most hooks will be off");
		return None;
	};
	tracing::info!(target: "patcher", build, reference = %reference.display(), "naming functions from an earlier build");
	let tmp = generated.with_extension("tmp");
	let _ = std::fs::create_dir_all(generated.parent()?);
	match crate::symbols::generate(&reference, names.as_deref(), exe, &tmp).and_then(|()| Ok(std::fs::rename(&tmp, &generated)?)) {
		Ok(()) => Some(generated),
		Err(e) => {
			let _ = std::fs::remove_file(&tmp);
			tracing::warn!(target: "patcher", build, "naming functions failed: {e:#}");
			None
		}
	}
}

/// The named build to match `build`'s functions against: the closest older
/// build of the same version scheme first. Returns its executable and the
/// names for it (`None`: it has its own).
fn pick_reference(opts: &PatchOptions, build: &str) -> Option<(PathBuf, Option<PathBuf>)> {
	use crate::profile::version_key;
	let mut found: Vec<(String, PathBuf)> = Vec::new();
	// earlier patches: <out_root>/<build>/reference/<exe>
	for e in std::fs::read_dir(&opts.out_root).into_iter().flatten().flatten() {
		let b = e.file_name().to_string_lossy().into_owned();
		if b == build {
			continue;
		}
		if let Some(f) = std::fs::read_dir(e.path().join("reference")).into_iter().flatten().flatten().next() {
			found.push((b, f.path()));
		}
	}
	let mut add_app = |app: &Path| {
		if let (Ok(b), Ok(exe)) = (bundle_build(app), exe_of(app))
			&& b != build
			&& exe.is_file()
		{
			found.push((b, exe));
		}
	};
	for r in &opts.references {
		if r.extension().is_some_and(|e| e == "app") {
			add_app(r);
		} else {
			for e in std::fs::read_dir(r).into_iter().flatten().flatten() {
				if e.path().extension().is_some_and(|x| x == "app") {
					add_app(&e.path());
				}
			}
		}
	}
	let want = version_key(build);
	// closest older build of the same scheme (`2498`, `2.0.101368`), then
	// closest newer, then other schemes newest first
	let rank = |b: &str| {
		let k = version_key(b);
		match (k.len() == want.len(), k < want) {
			(true, true) => (0, std::cmp::Reverse(k)),
			(true, false) => (1, std::cmp::Reverse(k.iter().map(|v| u64::MAX - v).collect())),
			(false, _) => (2, std::cmp::Reverse(k)),
		}
	};
	found.sort_by_key(|(b, _)| rank(b));
	found.dedup_by(|a, b| a.0 == b.0);
	for (b, exe) in found {
		let shipped = opts.symbols_dir.as_ref().map(|d| d.join(format!("{b}.symbols")));
		if let Some(p) = shipped.into_iter().chain([generated_names(&opts.out_root, &b)]).find(|p| p.is_file()) {
			return Some((exe, Some(p)));
		}
		if has_own_names(&exe) {
			return Some((exe, None));
		}
	}
	None
}

/// Keep a copy-on-write clone of the stock executable beside the clone, as
/// the reference for naming the next build.
fn keep_reference(build_dir: &Path, exe: &Path) {
	let dir = build_dir.join("reference");
	let Some(name) = exe.file_name() else { return };
	if dir.join(name).is_file() {
		return;
	}
	let _ = std::fs::create_dir_all(&dir);
	if let Err(e) = run(Command::new("cp").arg("-c").arg(exe).arg(dir.join(name))) {
		tracing::warn!(target: "patcher", "no reference kept for the next update: {e:#}");
	}
}

/// Run the patched executable in plan mode (`BD_HOOK_PLAN`): the runtime
/// finds every function it hooks at startup, writes them out and exits
/// before Phoenix's `main`. Returns their vmaddrs.
fn plan_hooks(exe: &Path, env: &BTreeMap<String, String>) -> Result<Vec<u64>> {
	let out = std::env::temp_dir().join(format!("bd-hook-plan-{}-{}.json", std::process::id(), fastrand_id()));
	let mut child = Command::new(exe)
		.envs(env)
		// (not the log of an instance that may be running)
		.env_remove("BD_LOG_FILE")
		.env("BD_HOOK_PLAN", &out)
		.stdin(std::process::Stdio::null())
		.stdout(std::process::Stdio::null())
		.stderr(std::process::Stdio::null())
		.spawn()
		.with_context(|| format!("spawn {exe:?}"))?;
	let start = std::time::Instant::now();
	let status = loop {
		if let Some(s) = child.try_wait()? {
			break s;
		}
		if start.elapsed() > std::time::Duration::from_secs(120) {
			let _ = child.kill();
			let _ = child.wait();
			let _ = std::fs::remove_file(&out);
			bail!("the plan run didn't finish in 120 s");
		}
		std::thread::sleep(std::time::Duration::from_millis(50));
	};
	let text = std::fs::read_to_string(&out);
	let _ = std::fs::remove_file(&out);
	let text = text.with_context(|| format!("the plan run ({status}) wrote no plan"))?;
	let v: serde_json::Value = serde_json::from_str(&text).context("plan isn't JSON")?;
	if let Some(e) = v.get("error") {
		bail!("plan run: {e}");
	}
	let targets: Vec<u64> = v
		.get("targets")
		.and_then(|t| t.as_array())
		.context("plan has no targets")?
		.iter()
		.filter_map(|t| t.as_u64())
		.collect();
	tracing::info!(target: "patcher", targets = targets.len(), ms = start.elapsed().as_millis() as u64, "hook plan");
	Ok(targets)
}

fn clone_tree(src: &Path, dst: &Path) -> Result<()> {
	let s = CString::new(src.as_os_str().as_bytes())?;
	let d = CString::new(dst.as_os_str().as_bytes())?;
	if unsafe {
		libc::clonefile(s.as_ptr(), d.as_ptr(), 0x0001 /* CLONE_NOFOLLOW */)
	} == 0
	{
		return Ok(());
	}
	tracing::warn!(target: "patcher", "clonefile failed ({}), falling back to cp", std::io::Error::last_os_error());
	run(Command::new("cp").arg("-R").arg(src).arg(dst))
}

fn run(cmd: &mut Command) -> Result<()> {
	let out = cmd.output().with_context(|| format!("spawn {cmd:?}"))?;
	if !out.status.success() {
		bail!("{cmd:?} failed: {}", String::from_utf8_lossy(&out.stderr).trim());
	}
	Ok(())
}

fn is_macho(p: &Path) -> bool {
	use std::io::Read;
	let mut m = [0u8; 4];
	std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut m)).is_ok() && matches!(u32::from_le_bytes(m), 0xfeed_facf | 0xbeba_feca | 0xcafe_babe)
}

/// Original entitlements of `code` minus team-bound ones.
fn sanitized_entitlements(code: &Path, debuggable: bool) -> Result<Dictionary> {
	let out = Command::new("codesign").args(["-d", "--entitlements", "-", "--xml"]).arg(code).output()?;
	let mut d = if out.stdout.is_empty() {
		Dictionary::new()
	} else {
		Value::from_reader_xml(&out.stdout[..])
			.ok()
			.and_then(Value::into_dictionary)
			.unwrap_or_default()
	};
	let drop: Vec<String> = d.keys().filter(|k| DROP_ENTITLEMENTS.iter().any(|p| k.starts_with(p))).cloned().collect();
	for k in drop {
		d.remove(&k);
	}
	if debuggable {
		d.insert("com.apple.security.get-task-allow".into(), true.into());
	}
	Ok(d)
}

fn sign_one(path: &Path, ents: Option<&Dictionary>) -> Result<()> {
	let mut cmd = Command::new("codesign");
	cmd.args(["--force", "--sign", "-", "--timestamp=none", "--generate-entitlement-der"]);
	let tmp;
	if let Some(e) = ents.filter(|e| !e.is_empty()) {
		tmp = std::env::temp_dir().join(format!("bd-ents-{}-{}.plist", std::process::id(), fastrand_id()));
		Value::Dictionary(e.clone()).to_file_xml(&tmp)?;
		cmd.arg("--entitlements").arg(&tmp);
		let r = run(cmd.arg(path));
		let _ = std::fs::remove_file(&tmp);
		return r;
	}
	run(cmd.arg(path))
}

fn fastrand_id() -> u64 {
	use std::sync::atomic::{AtomicU64, Ordering};
	static N: AtomicU64 = AtomicU64::new(0);
	N.fetch_add(1, Ordering::Relaxed)
}

/// Sign every nested Mach-O / bundle deepest-first, then the app itself.
fn sign_bundle_tree(app: &Path, debuggable: bool) -> Result<()> {
	let mut bundles = Vec::new();
	let mut loose = Vec::new();
	walk(app, &mut |p| {
		let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
		if p != app && p.is_dir() && matches!(ext, "app" | "framework" | "appex" | "xpc") {
			bundles.push(p.to_path_buf());
		} else if p.is_file() && !p.is_symlink() && is_macho(p) {
			loose.push(p.to_path_buf());
		}
	})?;
	// loose binaries that are not the main executable of a bundle
	let is_bundle_main = |p: &Path| {
		p.parent().and_then(Path::file_name).is_some_and(|n| n == "MacOS")
			|| bundles
				.iter()
				.any(|b| b.extension().is_some_and(|e| e == "framework") && p.parent() == Some(b))
	};
	for f in loose.iter().filter(|f| !is_bundle_main(f)) {
		let ents = sanitized_entitlements(f, false)?;
		sign_one(f, Some(&ents))?;
	}
	bundles.sort_by_key(|b| std::cmp::Reverse(b.components().count()));
	for b in &bundles {
		let ents = sanitized_entitlements(b, false)?;
		sign_one(b, Some(&ents))?;
	}
	let ents = sanitized_entitlements(app, debuggable)?;
	sign_one(app, Some(&ents))
}

fn walk(p: &Path, f: &mut dyn FnMut(&Path)) -> Result<()> {
	f(p);
	if p.is_dir() && !p.is_symlink() {
		for e in std::fs::read_dir(p)? {
			let e = e?;
			if e.file_name() == "_CodeSignature" {
				continue;
			}
			walk(&e.path(), f)?;
		}
	}
	Ok(())
}

/// Processes whose executable lives inside `bundle` (via `ps`, which works
/// where `proc_pidpath` is denied, e.g. under sandboxes).
pub fn pids_running_from(bundle: &Path) -> Vec<i32> {
	let Ok(bundle) = bundle.canonicalize() else { return vec![] };
	let Ok(out) = Command::new("/bin/ps").args(["-axo", "pid=,comm="]).output() else {
		return vec![];
	};
	String::from_utf8_lossy(&out.stdout)
		.lines()
		.filter_map(|l| {
			let (pid, path) = l.trim_start().split_once(' ')?;
			let path = Path::new(path.trim());
			let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
			path.starts_with(&bundle).then(|| pid.parse().ok()).flatten()
		})
		.collect()
}
