//! TEMPORARY development keychain shim.
//!
//! Why: Phoenix stores its session in the data-protection keychain under
//! Discord's team access group. Our ad-hoc re-signed copy cannot carry
//! `keychain-access-groups`, so every real `SecItem*` call would fail with
//! `errSecMissingEntitlement` and you'd be logged out on every launch.
//!
//! What: when `BD_KEYCHAIN_SHIM=<path>` is set, the platform runtime routes
//! `SecItemAdd/CopyMatching/Update/Delete` here and items are kept in a JSON
//! file (chmod 600, **plaintext**, dev only). Only items written by the
//! BetterDiscord copy itself end up here; the real keychain is never read.
//!
//! Supported: generic/internet passwords (`genp`/`inet`). Key items (`keys`)
//! are accepted and dropped (callers regenerate them). `SecKeyCreateRandomKey`
//! is made non-permanent via [`sanitize_key_params`].
//!
//! Remove once BetterDiscord is signed with a real identity.

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use core_foundation_sys::array::*;
use core_foundation_sys::base::*;
use core_foundation_sys::data::*;
use core_foundation_sys::dictionary::*;
use core_foundation_sys::number::*;
use core_foundation_sys::string::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub type OSStatus = i32;
pub const ERR_SUCCESS: OSStatus = 0;
pub const ERR_PARAM: OSStatus = -50;
pub const ERR_DUPLICATE: OSStatus = -25299;
pub const ERR_NOT_FOUND: OSStatus = -25300;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
enum V {
    S(String),
    D(String), // base64
    I(i64),
    F(f64),
    B(bool),
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
struct Item {
    attrs: BTreeMap<String, V>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data: Option<String>, // base64
}

#[derive(Serialize, Deserialize, Default)]
struct Store {
    version: u32,
    items: Vec<Item>,
}

struct Shim {
    path: PathBuf,
    store: Mutex<Store>,
}

static SHIM: OnceLock<Option<Shim>> = OnceLock::new();

fn shim() -> Option<&'static Shim> {
    SHIM.get_or_init(|| {
        let path = PathBuf::from(std::env::var_os("BD_KEYCHAIN_SHIM")?);

        let store = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(Store { version: 1, items: vec![] });

        tracing::warn!(target: "bd::keychain", path = %path.display(), items = store.items.len(),
            "keychain shim ACTIVE (plaintext dev store)");

        crate::status::set("keychain.shim", true, format!("{} ({} items, plaintext dev store)", path.display(), store.items.len()));
        
        Some(Shim { path, store: Mutex::new(store) })
    })
    .as_ref()
}

/// True when the shim is configured (`BD_KEYCHAIN_SHIM` set).
pub fn enabled() -> bool {
    shim().is_some()
}

fn save(s: &Shim, store: &Store) {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = s.path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = s.path.with_extension("tmp");
    let ok = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| {
            use std::io::Write;
            f.write_all(&serde_json::to_vec_pretty(store).unwrap())
        })
        .and_then(|_| std::fs::rename(&tmp, &s.path));
    if let Err(e) = ok {
        tracing::error!(target: "bd::keychain", "failed to persist shim store: {e}");
    }
}

// ------------------------------------------------------------------ CF glue

unsafe fn cfstr_to_string(s: CFStringRef) -> String {
    unsafe {
        let len = CFStringGetLength(s);
        let max = CFStringGetMaximumSizeForEncoding(len, kCFStringEncodingUTF8) + 1;
        let mut buf = vec![0u8; max as usize];
        if CFStringGetCString(s, buf.as_mut_ptr() as *mut _, max, kCFStringEncodingUTF8) == 0 {
            return String::new();
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[..end]).into_owned()
    }
}

fn string_to_cf(s: &str) -> CFStringRef {
    unsafe {
        CFStringCreateWithBytes(kCFAllocatorDefault, s.as_ptr(), s.len() as CFIndex, kCFStringEncodingUTF8, 0)
    }
}

unsafe fn cf_bytes(d: CFDataRef) -> Vec<u8> {
    unsafe {
        let p = CFDataGetBytePtr(d);
        let n = CFDataGetLength(d) as usize;
        if p.is_null() { vec![] } else { std::slice::from_raw_parts(p, n).to_vec() }
    }
}

fn bytes_to_cf(b: &[u8]) -> CFDataRef {
    unsafe { CFDataCreate(kCFAllocatorDefault, b.as_ptr(), b.len() as CFIndex) }
}

unsafe fn cf_to_v(v: CFTypeRef) -> Option<V> {
    unsafe {
        let t = CFGetTypeID(v);
        if t == CFStringGetTypeID() {
            Some(V::S(cfstr_to_string(v as CFStringRef)))
        } else if t == CFDataGetTypeID() {
            Some(V::D(B64.encode(cf_bytes(v as CFDataRef))))
        } else if t == CFBooleanGetTypeID() {
            Some(V::B(CFBooleanGetValue(v as CFBooleanRef)))
        } else if t == CFNumberGetTypeID() {
            let n = v as CFNumberRef;
            if CFNumberIsFloatType(n) != 0 {
                let mut f = 0f64;
                CFNumberGetValue(n, kCFNumberFloat64Type, &mut f as *mut f64 as *mut _);
                Some(V::F(f))
            } else {
                let mut i = 0i64;
                CFNumberGetValue(n, kCFNumberSInt64Type, &mut i as *mut i64 as *mut _);
                Some(V::I(i))
            }
        } else {
            None
        }
    }
}

/// Returns a +1 retained CF object.
fn v_to_cf(v: &V) -> CFTypeRef {
    unsafe {
        match v {
            V::S(s) => string_to_cf(s) as CFTypeRef,
            V::D(d) => bytes_to_cf(&B64.decode(d).unwrap_or_default()) as CFTypeRef,
            V::I(i) => CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt64Type, i as *const i64 as *const _)
                as CFTypeRef,
            V::F(f) => CFNumberCreate(kCFAllocatorDefault, kCFNumberFloat64Type, f as *const f64 as *const _)
                as CFTypeRef,
            V::B(b) => CFRetain(if *b { kCFBooleanTrue } else { kCFBooleanFalse } as CFTypeRef),
        }
    }
}

/// Dictionary -> (key, raw value) pairs with string keys.
unsafe fn dict_entries(d: CFDictionaryRef) -> Vec<(String, CFTypeRef)> {
    if d.is_null() {
        return vec![];
    }
    unsafe {
        let n = CFDictionaryGetCount(d) as usize;
        let mut ks = vec![std::ptr::null(); n];
        let mut vs = vec![std::ptr::null(); n];
        CFDictionaryGetKeysAndValues(d, ks.as_mut_ptr(), vs.as_mut_ptr());
        ks.into_iter()
            .zip(vs)
            .filter(|(k, _)| CFGetTypeID(*k) == CFStringGetTypeID())
            .map(|(k, v)| (cfstr_to_string(k as CFStringRef), v as CFTypeRef))
            .collect()
    }
}

fn new_dict() -> CFMutableDictionaryRef {
    unsafe {
        CFDictionaryCreateMutable(kCFAllocatorDefault, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks)
    }
}

unsafe fn dict_set(d: CFMutableDictionaryRef, k: &str, v: CFTypeRef) {
    unsafe {
        let ks = string_to_cf(k);
        CFDictionarySetValue(d, ks as *const _, v as *const _);
        CFRelease(ks as CFTypeRef);
        CFRelease(v);
    }
}

// ------------------------------------------------------------------ model

/// Keys that control the query/operation rather than describe the item
/// (never stored).
fn is_control_key(k: &str) -> bool {
    k.starts_with("r_")
        || k.starts_with("m_")
        || k.starts_with("u_")
        || matches!(k, "nleg" | "accc" | "v_Data" | "v_Ref" | "v_PersistentRef" | "musr")
}

/// Stored attributes that we don't filter on: access group (we can't have
/// Discord's), accessibility and sync flags (queries often pass `syna`).
fn is_unmatched_attr(k: &str) -> bool {
    matches!(k, "agrp" | "pdmn" | "sync")
}

const PASSWORD_CLASSES: &[&str] = &["genp", "inet"];

fn primary_keys(class: &str) -> &'static [&'static str] {
    match class {
        "inet" => &["acct", "sdmn", "srvr", "ptcl", "atyp", "port", "path"],
        _ => &["acct", "svce"],
    }
}

struct Query {
    class: String,
    attrs: BTreeMap<String, V>,
    data: Option<Vec<u8>>,
    want_data: bool,
    want_attrs: bool,
    want_ref: bool,
    limit_all: bool,
}

unsafe fn parse(d: CFDictionaryRef) -> Query {
    let mut q = Query {
        class: String::new(),
        attrs: BTreeMap::new(),
        data: None,
        want_data: false,
        want_attrs: false,
        want_ref: false,
        limit_all: false,
    };
    for (k, v) in unsafe { dict_entries(d) } {
        let val = unsafe { cf_to_v(v) };
        match (k.as_str(), &val) {
            ("class", Some(V::S(c))) => q.class = c.clone(),
            ("r_Data", Some(V::B(b))) => q.want_data = *b,
            ("r_Attributes", Some(V::B(b))) => q.want_attrs = *b,
            ("r_Ref" | "r_PersistentRef", Some(V::B(b))) => q.want_ref |= *b,
            ("m_Limit", Some(V::S(s))) => q.limit_all = s == "m_LimitAll",
            ("v_Data", Some(V::D(b))) => q.data = B64.decode(b).ok(),
            _ => {}
        }
        if let Some(val) = val {
            if !is_control_key(&k) {
                q.attrs.insert(k, val);
            }
        }
    }
    q
}

fn matches(item: &Item, q: &Query) -> bool {
    q.attrs.iter().filter(|(k, _)| !is_unmatched_attr(k)).all(|(k, v)| item.attrs.get(k) == Some(v))
}

fn svc(q: &Query) -> String {
    match q.attrs.get("svce") {
        Some(V::S(s)) => s.clone(),
        _ => "-".into(),
    }
}

/// Build a +1 result object for `items` according to the query's return flags.
fn build_result(items: &[&Item], q: &Query) -> CFTypeRef {
    let one = |it: &Item| -> CFTypeRef {
        let data = it.data.as_deref().and_then(|d| B64.decode(d).ok()).unwrap_or_default();
        if q.want_data && !q.want_attrs && !q.want_ref {
            return bytes_to_cf(&data) as CFTypeRef;
        }
        let d = new_dict();
        unsafe {
            for (k, v) in &it.attrs {
                dict_set(d, k, v_to_cf(v));
            }
            if q.want_data {
                dict_set(d, "v_Data", bytes_to_cf(&data) as CFTypeRef);
            }
        }
        d as CFTypeRef
    };
    if q.limit_all {
        unsafe {
            let arr = CFArrayCreateMutable(kCFAllocatorDefault, 0, &kCFTypeArrayCallBacks);
            for it in items {
                let o = one(it);
                CFArrayAppendValue(arr, o as *const _);
                CFRelease(o);
            }
            arr as CFTypeRef
        }
    } else {
        one(items[0])
    }
}

// ------------------------------------------------------------------ API
//
// Each returns `None` when the shim is disabled (caller should forward to the
// real Security.framework function).

/// # Safety
/// CF arguments must be valid as for the real `SecItemAdd`.
pub unsafe fn item_add(attrs: CFDictionaryRef, result: *mut CFTypeRef) -> Option<OSStatus> {
    let s = shim()?;
    let q = unsafe { parse(attrs) };
    if !PASSWORD_CLASSES.contains(&q.class.as_str()) {
        tracing::info!(target: "bd::keychain", class = %q.class, "SecItemAdd (dropped, unsupported class)");
        return Some(ERR_SUCCESS);
    }
    let mut store = s.store.lock().unwrap();
    let pk = primary_keys(&q.class);
    let dup = store.items.iter().any(|it| {
        it.attrs.get("class") == q.attrs.get("class") && pk.iter().all(|k| it.attrs.get(*k) == q.attrs.get(*k))
    });
    if dup {
        tracing::info!(target: "bd::keychain", class = %q.class, service = %svc(&q), "SecItemAdd -> duplicate");
        return Some(ERR_DUPLICATE);
    }
    let item = Item { attrs: q.attrs.clone(), data: q.data.as_deref().map(|d| B64.encode(d)) };
    if !result.is_null() {
        unsafe { *result = build_result(&[&item], &q) };
    }
    store.items.push(item);
    save(s, &store);
    tracing::info!(target: "bd::keychain", class = %q.class, service = %svc(&q), "SecItemAdd -> ok");
    Some(ERR_SUCCESS)
}

/// # Safety
/// As for `SecItemCopyMatching`.
pub unsafe fn copy_matching(query: CFDictionaryRef, result: *mut CFTypeRef) -> Option<OSStatus> {
    let s = shim()?;
    let q = unsafe { parse(query) };
    if !PASSWORD_CLASSES.contains(&q.class.as_str()) {
        tracing::debug!(target: "bd::keychain", class = %q.class, "SecItemCopyMatching -> not found (unsupported class)");
        return Some(ERR_NOT_FOUND);
    }
    let store = s.store.lock().unwrap();
    let found: Vec<&Item> = store.items.iter().filter(|it| matches(it, &q)).collect();
    tracing::info!(target: "bd::keychain", class = %q.class, service = %svc(&q), hits = found.len(), "SecItemCopyMatching");
    if found.is_empty() {
        return Some(ERR_NOT_FOUND);
    }
    if !result.is_null() && (q.want_data || q.want_attrs || q.want_ref) {
        unsafe { *result = build_result(&found, &q) };
    }
    Some(ERR_SUCCESS)
}

/// # Safety
/// As for `SecItemUpdate`.
pub unsafe fn update(query: CFDictionaryRef, changes: CFDictionaryRef) -> Option<OSStatus> {
    let s = shim()?;
    let q = unsafe { parse(query) };
    if !PASSWORD_CLASSES.contains(&q.class.as_str()) {
        return Some(ERR_NOT_FOUND);
    }
    let c = unsafe { parse(changes) };
    let mut store = s.store.lock().unwrap();
    let mut n = 0;
    for it in store.items.iter_mut().filter(|it| matches(it, &q)) {
        for (k, v) in &c.attrs {
            it.attrs.insert(k.clone(), v.clone());
        }
        if let Some(d) = &c.data {
            it.data = Some(B64.encode(d));
        }
        n += 1;
    }
    tracing::info!(target: "bd::keychain", class = %q.class, service = %svc(&q), updated = n, "SecItemUpdate");
    if n == 0 {
        return Some(ERR_NOT_FOUND);
    }
    save(s, &store);
    Some(ERR_SUCCESS)
}

/// # Safety
/// As for `SecItemDelete`.
pub unsafe fn delete(query: CFDictionaryRef) -> Option<OSStatus> {
    let s = shim()?;
    let q = unsafe { parse(query) };
    if !PASSWORD_CLASSES.contains(&q.class.as_str()) {
        return Some(ERR_SUCCESS);
    }
    let mut store = s.store.lock().unwrap();
    let before = store.items.len();
    store.items.retain(|it| !matches(it, &q));
    let n = before - store.items.len();
    tracing::info!(target: "bd::keychain", class = %q.class, service = %svc(&q), deleted = n, "SecItemDelete");
    if n == 0 {
        return Some(ERR_NOT_FOUND);
    }
    save(s, &store);
    Some(ERR_SUCCESS)
}

/// For `SecKeyCreateRandomKey`: if the parameters ask for a permanent /
/// access-grouped / Secure-Enclave key (needs entitlements we don't have),
/// return a +1 copy that creates an ephemeral software key instead.
///
/// # Safety
/// `params` must be a valid CFDictionary.
pub unsafe fn sanitize_key_params(params: CFDictionaryRef) -> Option<CFDictionaryRef> {
    shim()?;
    const STRIP: &[&str] = &["nleg", "agrp", "tkid", "accc"];
    unsafe fn clean(d: CFDictionaryRef) -> (CFMutableDictionaryRef, bool) {
        unsafe {
            let m = CFDictionaryCreateMutableCopy(kCFAllocatorDefault, 0, d);
            let mut changed = false;
            for (k, v) in dict_entries(d) {
                let ks = string_to_cf(&k);
                if STRIP.contains(&k.as_str()) {
                    CFDictionaryRemoveValue(m, ks as *const _);
                    changed = true;
                } else if k == "perm" {
                    CFDictionarySetValue(m, ks as *const _, kCFBooleanFalse as *const _);
                    changed = true;
                } else if (k == "private" || k == "public") && CFGetTypeID(v) == CFDictionaryGetTypeID() {
                    let (sub, c) = clean(v as CFDictionaryRef);
                    if c {
                        CFDictionarySetValue(m, ks as *const _, sub as *const _);
                        changed = true;
                    }
                    CFRelease(sub as CFTypeRef);
                }
                CFRelease(ks as CFTypeRef);
            }
            (m, changed)
        }
    }
    let (m, changed) = unsafe { clean(params) };
    if changed {
        tracing::info!(target: "bd::keychain", "SecKeyCreateRandomKey: made key ephemeral (shim)");
        Some(m as CFDictionaryRef)
    } else {
        unsafe { CFRelease(m as CFTypeRef) };
        None
    }
}
