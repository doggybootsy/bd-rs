//! The patcher must see processes running from a bundle before replacing it.
#![cfg(target_os = "macos")]

#[test]
fn detects_processes_running_from_a_bundle() {
    let dir = std::env::temp_dir().join(format!("bd-in-use-{}", std::process::id()));
    let macos = dir.join("Fake.app/Contents/MacOS");
    std::fs::create_dir_all(&macos).unwrap();
    // a fresh binary (a copied Apple platform binary is killed at launch)
    let exe = macos.join("sleeper");
    let src = dir.join("s.c");
    std::fs::write(&src, "#include <unistd.h>\nint main(){ sleep(5); return 0; }\n").unwrap();
    assert!(std::process::Command::new("cc").arg("-o").arg(&exe).arg(&src).status().unwrap().success());
    let mut child = std::process::Command::new(&exe).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(200));
    let found = patcher::macos::pids_running_from(&dir.join("Fake.app"));
    child.kill().unwrap();
    let _ = child.wait();
    assert_eq!(found, vec![child.id() as i32]);
    assert!(patcher::macos::pids_running_from(&dir.join("Other.app")).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
