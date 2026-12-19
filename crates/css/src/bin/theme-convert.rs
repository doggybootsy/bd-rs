//! `theme-convert <web-theme.theme.css> [-o out.css] [--fetch] [--radius PX] [--panels]`
//!
//! Turns a web BetterDiscord theme into a native Phoenix theme (see `bd_css::convert`).
//! `--fetch` (needs the `fetch` feature) downloads the theme's remote `@import`s first,
//! since most themes keep their variables there.

use std::path::{Path, PathBuf};

#[cfg(feature = "fetch")]
fn inline_imports(css: &str, depth: u32) -> String {
	let mut out = String::new();
	for line in css.lines() {
		let url = line.trim().strip_prefix("@import").and_then(|r| {
			let r = r.trim().trim_start_matches("url(").trim_start_matches(['\'', '"']);
			Some(r[..r.find(['\'', '"', ')', ';', ' '])?].to_owned())
		});
		match url {
			Some(u) if u.starts_with("http") && !u.contains("fonts.googleapis.com") && depth > 0 => {
				match ureq::get(&u).call().ok().and_then(|r| r.into_string().ok()) {
					Some(body) => {
						eprintln!("fetched {u} ({} bytes)", body.len());
						out.push_str(&inline_imports(&body, depth - 1));
					}
					None => eprintln!("could not fetch {u}"),
				}
			}
			Some(_) => {}
			None => {
				out.push_str(line);
				out.push('\n');
			}
		}
	}
	out
}

#[cfg(not(feature = "fetch"))]
fn inline_imports(css: &str, _: u32) -> String {
	eprintln!("built without the `fetch` feature: remote @imports are not downloaded");
	css.to_owned()
}

fn main() {
	let mut input: Option<PathBuf> = None;
	let mut out: Option<PathBuf> = None;
	let mut fetch = false;
	let mut panels = false;
	let mut radius: Option<f32> = None;
	let mut args = std::env::args().skip(1);
	while let Some(a) = args.next() {
		match a.as_str() {
			"-o" | "--out" => out = args.next().map(PathBuf::from),
			"--radius" => radius = args.next().and_then(|v| v.parse().ok()),
			"--fetch" => fetch = true,
			"--panels" => panels = true,
			_ => input = Some(PathBuf::from(a)),
		}
	}
	let Some(input) = input else {
		eprintln!("usage: theme-convert <theme.css> [-o out.css] [--fetch] [--radius PX] [--panels]");
		std::process::exit(2);
	};
	let mut css = std::fs::read_to_string(&input).unwrap_or_else(|e| {
		eprintln!("{}: {e}", input.display());
		std::process::exit(1)
	});
	if fetch {
		css = inline_imports(&css, 3);
	}
	let stem = input.file_name().map(|s| s.to_string_lossy().replace(".theme.css", "")).unwrap_or_default();
	let name = css
		.lines()
		.find_map(|l| l.split("@name").nth(1))
		.map(|n| n.trim().to_owned())
		.unwrap_or_else(|| stem.clone());
	let converted = bd_css::convert::convert_theme(&css, &name, radius, panels);
	let target = out.unwrap_or_else(|| input.with_file_name(format!("{stem}.native.theme.css")));
	if let Err(e) = std::fs::write(&target, &converted.css) {
		eprintln!("{}: {e}", Path::new(&target).display());
		std::process::exit(1);
	}
	for line in &converted.report {
		eprintln!("  {line}");
	}
	println!("{}", target.display());
}
