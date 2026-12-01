use anyhow::{Context, Result};
use patcher::macos::{DYLIB_NAME, PatchOptions};
use patcher::profile::{self, Config};
use std::path::PathBuf;
use std::process::Command;

fn main() {
    betterdiscord::log::init_with_file(Some(profile::log_dir().join("launcher.log")));
    if let Err(e) = run() {
        tracing::error!(target: "launcher", "{e:#}");
        let msg = format!("{e:#}").replace('"', "'");
        let _ = Command::new("osascript")
            .args(["-e", &format!("display alert \"BetterDiscord failed to start\" message \"{msg}\" as critical")])
            .status();
        std::process::exit(1);
    }
}

fn resources() -> Result<PathBuf> {
    let exe = std::env::current_exe()?.canonicalize()?;
    Ok(exe.parent().and_then(|p| p.parent()).context("bad exe location")?.join("Resources"))
}

fn run() -> Result<()> {
    let res = resources()?;
    let cfg: Config = serde_json::from_slice(&std::fs::read(res.join("bd-config.json")).context("read bd-config.json")?)?;
    let source = profile::find_phoenix(&cfg)?;
    tracing::info!(target: "launcher", source = %source.display(), "using Phoenix");
    let opts = PatchOptions {
        source_app: source,
        out_root: profile::clones_dir(),
        dylib: res.join(DYLIB_NAME),
        icon_dir: Some(res.clone()),
        icon_name: profile::ICON_NAME.into(),
        bundle_id: profile::BD_BUNDLE_ID.into(),
        display_name: profile::BD_NAME.into(),
        env: profile::phoenix_env(&cfg),
        debuggable: cfg.debuggable,
    };
    let app = patcher::macos::prepare(&opts)?;
    let st = Command::new("/usr/bin/open").arg(&app).status()?;
    anyhow::ensure!(st.success(), "open {app:?} failed");
    Ok(())
}
