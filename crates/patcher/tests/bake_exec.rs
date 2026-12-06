//! Bake sites into a real executable and run it: with every slot 0 the
//! dispatchers must run each function exactly as before (plain prologue,
//! PC-relative `adrp`, early `bl`).

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::Path;
use std::process::Command;

const PROGRAM: &str = r#"
#include <stdio.h>
int g = 40;
__attribute__((noinline)) int plain(int a, int b) { volatile int x[8]; x[a&7]=b; return x[a&7] + a * 3; }
__attribute__((noinline)) int glob(int a) { return g + a; }
__attribute__((noinline)) int leaf2(int a) { return a ^ 0x55; }
__attribute__((noinline)) int calls(int a) { return leaf2(a) + 1; }
#include <stdint.h>
#include <string.h>
#include <mach-o/getsect.h>
#include <mach-o/dyld.h>
extern const struct mach_header_64 _mh_execute_header;
int alt(int a) { return -a; }
/* point glob's slot at alt, as the runtime does with its stubs */
int hook_glob(void) {
	unsigned long n = 0;
	uint8_t *t = getsectiondata(&_mh_execute_header, "__BD_TEXT", "__bd_sites", &n);
	if (!t || memcmp(t, "BDSITES1", 8)) return 0;
	uint32_t count, size; memcpy(&count, t + 8, 4); memcpy(&size, t + 12, 4);
	intptr_t slide = _dyld_get_image_vmaddr_slide(0);
	for (uint32_t i = 0; i < count; i++) {
		uint64_t target, slot; memcpy(&target, t + 16 + i * size, 8); memcpy(&slot, t + 16 + i * size + 16, 8);
		if (target + slide == (uint64_t)(uintptr_t)&glob) { *(volatile uint64_t *)(slot + slide) = (uint64_t)(uintptr_t)&alt; return 1; }
	}
	return 0;
}
int main(void) {
	printf("%d %d %d\n", plain(5, 7), glob(2), calls(9));
	if (hook_glob()) printf("hooked %d %d\n", glob(2), plain(5, 7));
	return 0;
}
"#;

fn symbol(exe: &Path, name: &str) -> u64 {
	let out = Command::new("nm").arg(exe).output().unwrap();
	let text = String::from_utf8_lossy(&out.stdout);
	let line = text
		.lines()
		.find(|l| l.ends_with(&format!(" _{name}")))
		.unwrap_or_else(|| panic!("no _{name}"));
	u64::from_str_radix(line.split(' ').next().unwrap(), 16).unwrap()
}

fn run(exe: &Path) -> String {
	let out = Command::new(exe).output().unwrap();
	assert!(out.status.success(), "{exe:?} failed: {:?}", out.status);
	String::from_utf8(out.stdout).unwrap()
}

#[test]
fn baked_sites_run_the_original() {
	let dir = std::env::temp_dir().join(format!("bd-bake-exec-{}", std::process::id()));
	std::fs::create_dir_all(&dir).unwrap();
	let src = dir.join("t.c");
	let exe = dir.join("t");
	std::fs::write(&src, PROGRAM).unwrap();
	let cc = Command::new("clang")
		.args(["-O1", "-Wl,-headerpad,0x1000", "-o"])
		.arg(&exe)
		.arg(&src)
		.status();
	let Ok(cc) = cc else {
		eprintln!("no clang: skipped");
		return;
	};
	assert!(cc.success());
	let before = run(&exe);
	assert_eq!(before.trim(), "22 42 93");

	let targets: Vec<u64> = ["plain", "glob", "calls"].iter().map(|n| symbol(&exe, n)).collect();
	let report = patcher::bake::bake_file(&exe, &targets).unwrap();
	assert_eq!(report.baked, 3, "skipped: {:?}", report.skipped);
	let s = Command::new("codesign").args(["--force", "--sign", "-"]).arg(&exe).status().unwrap();
	assert!(s.success());
	assert_eq!(run(&exe), format!("{before}hooked -2 22\n"));

	// the site table names every site, and each target now jumps away
	let file = std::fs::read(&exe).unwrap();
	assert!(file.windows(8).any(|w| w == b"BDSITES1"));
	let again = patcher::bake::bake(&file, &targets);
	assert!(again.is_err(), "baking twice must be refused");
	let _ = std::fs::remove_dir_all(&dir);
}
