use betterdiscord::themes;

fn tmp(name: &str) -> std::path::PathBuf {
	let d = std::env::temp_dir().join(format!("bd-theme-test-{name}-{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&d);
	std::fs::create_dir_all(&d).unwrap();
	d
}

#[test]
fn reads_the_meta_header() {
	let m =
		themes::meta("/**\n * @name system24 (Phoenix port)\n * @author refact0r\n * @version 1.0\n * @description TUI-style theme\n */\n:root {}");
	assert_eq!(m.name, "system24 (Phoenix port)");
	assert_eq!(m.author, "refact0r");
	assert_eq!(m.version, "1.0");
	assert_eq!(m.description, "TUI-style theme");
	assert_eq!(themes::meta(":root {}"), themes::ThemeMeta::default());
}

#[test]
fn themes_start_off_and_switch_by_file() {
	let dir = tmp("toggle");
	std::fs::write(dir.join("a.theme.css"), "/** @name A */ #x {}").unwrap();
	std::fs::write(dir.join("plain.css"), "#y {}").unwrap();
	std::fs::write(dir.join("notes.txt"), "not a theme").unwrap();
	let t = themes::scan(&dir);
	assert_eq!(t.iter().map(|t| t.file.as_str()).collect::<Vec<_>>(), ["a.theme.css", "plain.css"]);
	assert!(t.iter().all(|t| !t.enabled), "new themes start off");
	assert_eq!(t[1].meta.name, "plain", "no @name: the file name");
	themes::set_enabled(&dir, "a.theme.css", true).unwrap();
	assert!(themes::scan(&dir)[0].enabled);
	themes::set_enabled(&dir, "a.theme.css", false).unwrap();
	assert!(!themes::scan(&dir)[0].enabled);
	assert!(themes::set_enabled(&dir, "../a.theme.css", true).is_err());
	assert!(themes::set_enabled(&dir, "missing.css", true).is_err());
}
