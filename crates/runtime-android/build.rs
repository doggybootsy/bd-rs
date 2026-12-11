//! The Java half (`java/`, compiled to dex by `bd android-patch`, which
//! passes its path as `BD_ANDROID_DEX`) is embedded in the library. Without
//! it (a plain `cargo build`) the library builds with no dex: the inspector's
//! picker is then unavailable.

fn main() {
	println!("cargo:rerun-if-env-changed=BD_ANDROID_DEX");
	let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("bd.dex");
	match std::env::var_os("BD_ANDROID_DEX") {
		Some(p) => {
			println!("cargo:rerun-if-changed={}", std::path::Path::new(&p).display());
			std::fs::copy(&p, &out).expect("copy BD_ANDROID_DEX");
		}
		None => std::fs::write(&out, b"").unwrap(),
	}
}
