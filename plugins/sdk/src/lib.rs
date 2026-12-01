//! Guest SDK for BetterDiscord WASM plugins (ABI v1, see
//! `crates/betterdiscord/src/plugins/mod.rs` for the host side).
//!
//! ```ignore
//! use bd_plugin_sdk::*;
//! #[derive(Default)]
//! struct Hello;
//! impl Plugin for Hello {
//!     fn start(&mut self) { info!("hi"); }
//! }
//! plugin!(Hello, name: "hello", version: "0.1.0", author: "me", description: "says hi");
//! ```

pub const ABI_VERSION: i32 = 1;

#[doc(hidden)]
pub mod sys {
    #[link(wasm_import_module = "bd")]
    unsafe extern "C" {
        pub fn log(level: i32, ptr: *const u8, len: usize);
        pub fn subscribe(ptr: *const u8, len: usize);
        pub fn storage_len(kp: *const u8, kl: usize) -> i32;
        pub fn storage_read(kp: *const u8, kl: usize, out: *mut u8) -> i32;
        pub fn storage_set(kp: *const u8, kl: usize, vp: *const u8, vl: usize);
        pub fn storage_delete(kp: *const u8, kl: usize);
        pub fn now_ms() -> i64;
    }
}

/// Lifecycle + events. All methods have no-op defaults.
pub trait Plugin {
    fn start(&mut self) {}
    fn stop(&mut self) {}
    /// `payload` is JSON. Only delivered for kinds passed to [`subscribe`].
    fn event(&mut self, _kind: &str, _payload: &str) {}
}

#[repr(i32)]
#[derive(Clone, Copy)]
pub enum Level {
    Trace = 0,
    Debug = 1,
    Info = 2,
    Warn = 3,
    Error = 4,
}

pub fn log(level: Level, msg: &str) {
    unsafe { sys::log(level as i32, msg.as_ptr(), msg.len()) }
}

#[macro_export]
macro_rules! info { ($($t:tt)*) => { $crate::log($crate::Level::Info, &format!($($t)*)) } }
#[macro_export]
macro_rules! warn { ($($t:tt)*) => { $crate::log($crate::Level::Warn, &format!($($t)*)) } }
#[macro_export]
macro_rules! error { ($($t:tt)*) => { $crate::log($crate::Level::Error, &format!($($t)*)) } }
#[macro_export]
macro_rules! debug { ($($t:tt)*) => { $crate::log($crate::Level::Debug, &format!($($t)*)) } }

/// Receive events of `kind` in [`Plugin::event`]. Known kinds:
/// - `"window"`: a Phoenix window appeared `{"id": u64}`
/// - `"frame"`: GPUI rendered a frame `{"n": u64}` (hot path, keep it cheap)
pub fn subscribe(kind: &str) {
    unsafe { sys::subscribe(kind.as_ptr(), kind.len()) }
}

pub fn now_ms() -> i64 {
    unsafe { sys::now_ms() }
}

/// Persistent per-plugin key/value storage (strings).
pub mod storage {
    use super::sys;

    pub fn get(key: &str) -> Option<String> {
        unsafe {
            let n = sys::storage_len(key.as_ptr(), key.len());
            if n < 0 {
                return None;
            }
            let mut buf = vec![0u8; n as usize];
            let r = sys::storage_read(key.as_ptr(), key.len(), buf.as_mut_ptr());
            if r < 0 {
                return None;
            }
            buf.truncate(r as usize);
            String::from_utf8(buf).ok()
        }
    }

    pub fn set(key: &str, value: &str) {
        unsafe { sys::storage_set(key.as_ptr(), key.len(), value.as_ptr(), value.len()) }
    }

    pub fn delete(key: &str) {
        unsafe { sys::storage_delete(key.as_ptr(), key.len()) }
    }
}

#[doc(hidden)]
pub mod rt {
    #[unsafe(no_mangle)]
    pub extern "C" fn bd_abi() -> i32 {
        super::ABI_VERSION
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn bd_alloc(len: i32) -> *mut u8 {
        let mut v = Vec::<u8>::with_capacity(len.max(1) as usize);
        let p = v.as_mut_ptr();
        core::mem::forget(v);
        p
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn bd_free(ptr: *mut u8, len: i32) {
        unsafe { drop(Vec::from_raw_parts(ptr, 0, len.max(1) as usize)) }
    }

    pub unsafe fn str_from<'a>(p: *const u8, l: i32) -> &'a str {
        unsafe { core::str::from_utf8(core::slice::from_raw_parts(p, l as usize)).unwrap_or("") }
    }

    pub fn json_escape(s: &str) -> String {
        let mut o = String::with_capacity(s.len());
        for c in s.chars() {
            match c {
                '"' => o.push_str("\\\""),
                '\\' => o.push_str("\\\\"),
                '\n' => o.push_str("\\n"),
                c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
                c => o.push(c),
            }
        }
        o
    }
}

/// Declare the plugin type and its manifest; generates the ABI exports.
#[macro_export]
macro_rules! plugin {
    ($ty:ty, name: $name:literal, version: $ver:literal $(, author: $author:literal)? $(, description: $desc:literal)? $(,)?) => {
        static mut __BD_PLUGIN: Option<$ty> = None;
        static mut __BD_MANIFEST: String = String::new();

        #[allow(static_mut_refs)]
        fn __bd_plugin() -> &'static mut $ty {
            // wasm32 plugins are single-threaded
            unsafe { __BD_PLUGIN.get_or_insert_with(<$ty as Default>::default) }
        }

        #[unsafe(no_mangle)]
        #[allow(static_mut_refs)]
        pub extern "C" fn bd_manifest() -> i64 {
            let esc = $crate::rt::json_escape;
            let author: &str = "" $(; let author: &str = $author)?;
            let desc: &str = "" $(; let desc: &str = $desc)?;
            unsafe {
                __BD_MANIFEST = format!(
                    "{{\"name\":\"{}\",\"version\":\"{}\",\"author\":\"{}\",\"description\":\"{}\"}}",
                    esc($name), esc($ver), esc(author), esc(desc)
                );
                ((__BD_MANIFEST.as_ptr() as i64) << 32) | (__BD_MANIFEST.len() as i64)
            }
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn bd_start() {
            $crate::Plugin::start(__bd_plugin())
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn bd_stop() {
            $crate::Plugin::stop(__bd_plugin())
        }

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn bd_event(kp: *const u8, kl: i32, pp: *const u8, pl: i32) {
            let (k, p) = unsafe { ($crate::rt::str_from(kp, kl), $crate::rt::str_from(pp, pl)) };
            $crate::Plugin::event(__bd_plugin(), k, p)
        }
    };
}
