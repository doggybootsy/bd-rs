//! Keeping Phoenix after a quick restart.
//!
//! Discord's `PhoenixLaunch` counts every Phoenix start in
//! `unhealthy_phoenix_launches` (prefs `discord_fat_client`) and clears it
//! only when Phoenix's activity is *paused* after 5 s. Three uncleared starts
//! and Discord writes `launch_client = legacy`: React Native from then on.
//! A process killed while Phoenix is in front (an update or a reinstall, or
//! Android reclaiming it) never pauses, so it counts as a crash.
//!
//! So once Phoenix has stayed up for [`HEALTHY`] in this process, BD clears
//! the counter as Discord would have. A start that dies sooner (a real crash
//! loop, BD's included) still counts, and Discord still falls back. BD never
//! writes `launch_client`: which app runs stays Discord's choice.

use std::time::Duration;

use jni::JNIEnv;
use jni::objects::{JObject, JValue};

use crate::java::{self, Java};

const HEALTHY: Duration = Duration::from_secs(8);
const PREFS: &str = "discord_fat_client";
const COUNTER: &str = "unhealthy_phoenix_launches";

pub fn start() {
	let spawned = std::thread::Builder::new().name("bd-launch".into()).spawn(|| {
		std::thread::sleep(HEALTHY);
		crate::main_thread::run(|| match java::with_env(clear_if_phoenix) {
			Ok(Some(n)) => crate::log(&format!("launch: Phoenix stayed up; cleared {n} unhealthy launch(es)")),
			Ok(None) => {}
			Err(e) => crate::log(&format!("launch: {e}")),
		});
	});
	if let Err(e) = spawned {
		crate::log(&format!("launch: no thread: {e}"));
	}
}

/// Main thread. Clears the counter when this process runs Phoenix and it's
/// above zero; returns what it was.
fn clear_if_phoenix(env: &mut JNIEnv, j: &'static Java) -> java::Result<Option<i32>> {
	// (Phoenix's activity: the app has a window and this launch chose Phoenix)
	let views =
		unsafe { env.call_static_method_unchecked(java::class(&j.inspector), j.window_views, jni::signature::ReturnType::Object, &[]) }?.l()?;
	if views.is_null() || env.call_method(&views, "size", "()I", &[])?.i()? == 0 {
		return Ok(None);
	}
	let view = env.call_method(&views, "get", "(I)Ljava/lang/Object;", &[JValue::Int(0)])?.l()?;
	let ctx = env.call_method(&view, "getContext", "()Landroid/content/Context;", &[])?.l()?;
	let app = env.call_method(&ctx, "getApplicationContext", "()Landroid/content/Context;", &[])?.l()?;
	let name = env.new_string(PREFS)?;
	let prefs = env
		.call_method(
			&app,
			"getSharedPreferences",
			"(Ljava/lang/String;I)Landroid/content/SharedPreferences;",
			&[JValue::Object(&name), JValue::Int(0)],
		)?
		.l()?;
	if get_string(env, &prefs, "last_launch_client")?.as_deref() != Some("phoenix") {
		return Ok(None);
	}
	let key = env.new_string(COUNTER)?;
	let n = env
		.call_method(&prefs, "getInt", "(Ljava/lang/String;I)I", &[JValue::Object(&key), JValue::Int(0)])?
		.i()?;
	if n <= 0 {
		return Ok(None);
	}
	let edit = env
		.call_method(&prefs, "edit", "()Landroid/content/SharedPreferences$Editor;", &[])?
		.l()?;
	let edit = env
		.call_method(
			&edit,
			"remove",
			"(Ljava/lang/String;)Landroid/content/SharedPreferences$Editor;",
			&[JValue::Object(&key)],
		)?
		.l()?;
	env.call_method(&edit, "commit", "()Z", &[])?;
	Ok(Some(n))
}

fn get_string(env: &mut JNIEnv, prefs: &JObject, key: &str) -> java::Result<Option<String>> {
	let k = env.new_string(key)?;
	let v = env
		.call_method(
			prefs,
			"getString",
			"(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
			&[JValue::Object(&k), JValue::Object(&JObject::null())],
		)?
		.l()?;
	java::string(env, v)
}
