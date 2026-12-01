use betterdiscord::addons::*;

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("bd-addons-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn ids_are_assigned_not_claimed() {
    let d = tmp("ids");
    let (a, b) = (d.join("a.wasm"), d.join("b.wasm"));
    std::fs::write(&a, b"v1").unwrap();
    std::fs::write(&b, b"evil").unwrap();
    let mut reg = Registry::default();
    let (ida, r) = reg.resolve(AddonKind::Plugin, &a, "weather", b"v1");
    assert_eq!(r, Resolution::New);
    // a second addon claiming the same name gets its own id
    let (idb, _) = reg.resolve(AddonKind::Plugin, &b, "weather", b"evil");
    assert_ne!(ida, idb, "same declared name, different identity");

    // update in place keeps the id
    assert_eq!(reg.resolve(AddonKind::Plugin, &a, "weather", b"v1"), (ida.clone(), Resolution::Unchanged));
    assert_eq!(reg.resolve(AddonKind::Plugin, &a, "weather", b"v2"), (ida.clone(), Resolution::Updated));

    // a different addon dropped at the same path is a new identity
    let (idc, r) = reg.resolve(AddonKind::Plugin, &a, "notes", b"x");
    assert_ne!(idc, ida);
    assert_eq!(r, Resolution::Replaced { previous: "weather".into() });

    // themes and plugins never share ids even at the same path
    let (idt, _) = reg.resolve(AddonKind::Theme, &a, "notes", b"x");
    assert_ne!(idt, idc);

    // persists
    let path = d.join("addons.json");
    reg.save(&path).unwrap();
    let mut back = Registry::load(&path);
    assert_eq!(back.resolve(AddonKind::Plugin, &a, "notes", b"x").0, idc);
    assert_eq!(AddonId::from_stored(idc.as_str()), Some(idc.clone()));
    assert_eq!(AddonId::from_stored("weather"), None);
}
