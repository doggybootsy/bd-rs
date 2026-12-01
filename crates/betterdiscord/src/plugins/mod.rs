//! WASM plugin host (sandboxed, interpreter-based so it also runs on iOS).
//!
//! # Plugin ABI v1
//! Exports (guest):
//! - `memory`
//! - `bd_abi() -> i32`                         must return [`ABI_VERSION`]
//! - `bd_alloc(len: i32) -> i32`               allocate `len` bytes for the host
//! - `bd_free(ptr: i32, len: i32)`             free a `bd_alloc` block
//! - `bd_manifest() -> i64`                    `(ptr << 32) | len` of a JSON [`Manifest`]
//! - `bd_start()`, `bd_stop()`                 optional lifecycle
//! - `bd_event(kp, kl, pp, pl)`                optional, event kind + JSON payload
//!
//! Imports (module `"bd"`):
//! - `log(level, ptr, len)`                    0=trace 1=debug 2=info 3=warn 4=error
//! - `subscribe(ptr, len)`                     receive events of this kind
//! - `storage_len(kp, kl) -> i32`              -1 if missing (storage is keyed by
//!                                              the BD-assigned addon id, not the name)
//! - `storage_read(kp, kl, out_ptr) -> i32`    copies value, returns length or -1
//! - `storage_set(kp, kl, vp, vl)`
//! - `storage_delete(kp, kl)`
//! - `now_ms() -> i64`                         unix time in ms
//!
//! Sandbox: no WASI, no host access beyond the imports above, per-call fuel
//! budget ([`FUEL_PER_CALL`]) and a linear-memory cap ([`MEMORY_LIMIT`]).
//! A plugin that traps or runs out of fuel is disabled for the session.

use crate::addons::{AddonId, AddonKind, Registry, Resolution};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use wasmi::{Caller, Config, Engine, Instance, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

pub const ABI_VERSION: i32 = 1;
pub const FUEL_PER_CALL: u64 = 50_000_000;
pub const MEMORY_LIMIT: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
}

/// `<plugins dir>/plugins.json`
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct PluginsConfig {
    #[serde(default)]
    pub disabled: Vec<String>,
}

struct State {
    name: String,
    limits: StoreLimits,
    subscriptions: HashSet<String>,
    storage: BTreeMap<String, String>,
    storage_path: PathBuf,
}

impl State {
    fn persist(&self) {
        if let Some(d) = self.storage_path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Err(e) = std::fs::write(&self.storage_path, serde_json::to_vec_pretty(&self.storage).unwrap()) {
            tracing::warn!(target: "bd::plugins", plugin = %self.name, "storage write failed: {e}");
        }
    }
}

struct Exports {
    memory: Memory,
    alloc: TypedFunc<i32, i32>,
    free: TypedFunc<(i32, i32), ()>,
    start: Option<TypedFunc<(), ()>>,
    stop: Option<TypedFunc<(), ()>>,
    event: Option<TypedFunc<(i32, i32, i32, i32), ()>>,
}

pub struct Plugin {
    pub id: AddonId,
    pub manifest: Manifest,
    pub file: PathBuf,
    store: Store<State>,
    exports: Exports,
    _instance: Instance,
    failed: bool,
}

/// Info for UIs / logs.
#[derive(Debug, Clone, Serialize)]
pub struct PluginInfo {
    /// BD-assigned identity (the manifest name is display only).
    pub id: AddonId,
    pub manifest: Manifest,
    pub file: PathBuf,
    pub failed: bool,
}

pub struct PluginHost {
    engine: Engine,
    data_dir: PathBuf,
    registry_path: PathBuf,
    registry: Registry,
    plugins: Vec<Plugin>,
}

fn mem_slice(caller: &Caller<'_, State>, ptr: i32, len: i32) -> Option<Vec<u8>> {
    let mem = caller.get_export("memory")?.into_memory()?;
    let data = mem.data(caller);
    let (p, l) = (ptr as u32 as usize, len as u32 as usize);
    data.get(p..p.checked_add(l)?).map(<[u8]>::to_vec)
}

fn mem_str(caller: &Caller<'_, State>, ptr: i32, len: i32) -> Option<String> {
    mem_slice(caller, ptr, len).and_then(|b| String::from_utf8(b).ok())
}

impl PluginHost {
    /// `data_dir` holds per-plugin storage (`<addon id>.json`) and, unless
    /// [`PluginHost::with_registry`] is used, the addon registry `addons.json`.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let reg = data_dir.join("addons.json");
        Self::with_registry(data_dir, reg)
    }

    /// Use a shared addon registry (the runtime keeps one for plugins and themes).
    pub fn with_registry(data_dir: impl Into<PathBuf>, registry_path: impl Into<PathBuf>) -> Self {
        let mut cfg = Config::default();
        cfg.consume_fuel(true);
        let registry_path = registry_path.into();
        let registry = Registry::load(&registry_path);
        PluginHost { engine: Engine::new(&cfg), data_dir: data_dir.into(), registry_path, registry, plugins: Vec::new() }
    }

    fn linker(&self) -> Linker<State> {
        let mut l = Linker::<State>::new(&self.engine);
        l.func_wrap("bd", "log", |caller: Caller<'_, State>, level: i32, p: i32, n: i32| {
            let msg = mem_str(&caller, p, n).unwrap_or_else(|| "<invalid utf-8>".into());
            let name = &caller.data().name;
            match level {
                0 => tracing::trace!(target: "bd::plugin", plugin = %name, "{msg}"),
                1 => tracing::debug!(target: "bd::plugin", plugin = %name, "{msg}"),
                3 => tracing::warn!(target: "bd::plugin", plugin = %name, "{msg}"),
                4 => tracing::error!(target: "bd::plugin", plugin = %name, "{msg}"),
                _ => tracing::info!(target: "bd::plugin", plugin = %name, "{msg}"),
            }
        })
        .unwrap();
        l.func_wrap("bd", "subscribe", |mut caller: Caller<'_, State>, p: i32, n: i32| {
            if let Some(kind) = mem_str(&caller, p, n) {
                caller.data_mut().subscriptions.insert(kind);
            }
        })
        .unwrap();
        l.func_wrap("bd", "storage_len", |caller: Caller<'_, State>, kp: i32, kl: i32| -> i32 {
            mem_str(&caller, kp, kl)
                .and_then(|k| caller.data().storage.get(&k).map(|v| v.len() as i32))
                .unwrap_or(-1)
        })
        .unwrap();
        l.func_wrap("bd", "storage_read", |mut caller: Caller<'_, State>, kp: i32, kl: i32, out: i32| -> i32 {
            let Some(v) = mem_str(&caller, kp, kl).and_then(|k| caller.data().storage.get(&k).cloned()) else {
                return -1;
            };
            let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else { return -1 };
            match mem.write(&mut caller, out as u32 as usize, v.as_bytes()) {
                Ok(()) => v.len() as i32,
                Err(_) => -1,
            }
        })
        .unwrap();
        l.func_wrap("bd", "storage_set", |mut caller: Caller<'_, State>, kp: i32, kl: i32, vp: i32, vl: i32| {
            if let (Some(k), Some(v)) = (mem_str(&caller, kp, kl), mem_str(&caller, vp, vl)) {
                let st = caller.data_mut();
                st.storage.insert(k, v);
                st.persist();
            }
        })
        .unwrap();
        l.func_wrap("bd", "storage_delete", |mut caller: Caller<'_, State>, kp: i32, kl: i32| {
            if let Some(k) = mem_str(&caller, kp, kl) {
                let st = caller.data_mut();
                if st.storage.remove(&k).is_some() {
                    st.persist();
                }
            }
        })
        .unwrap();
        l.func_wrap("bd", "now_ms", || -> i64 {
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
        })
        .unwrap();
        l
    }

    /// Load every `*.wasm` in `dir` not listed in `plugins.json` `disabled`.
    pub fn load_dir(&mut self, dir: &Path) -> usize {
        let cfg: PluginsConfig = std::fs::read(dir.join("plugins.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "wasm")).collect())
            .unwrap_or_default();
        files.sort();
        let mut n = 0;
        for f in files {
            match std::fs::read(&f).map_err(|e| e.to_string()).and_then(|b| self.load(&f, &b)) {
                Ok(m) if cfg.disabled.contains(&m.name) => {
                    self.plugins.pop();
                    tracing::info!(target: "bd::plugins", plugin = %m.name, "disabled in plugins.json");
                }
                Ok(m) => {
                    n += 1;
                    tracing::info!(target: "bd::plugins", plugin = %m.name, version = %m.version, file = %f.display(), "loaded");
                }
                Err(e) => tracing::error!(target: "bd::plugins", file = %f.display(), "failed to load: {e}"),
            }
        }
        n
    }

    /// Instantiate one plugin from bytes. Does not call `bd_start`.
    pub fn load(&mut self, file: &Path, wasm: &[u8]) -> Result<Manifest, String> {
        let module = Module::new(&self.engine, wasm).map_err(|e| format!("invalid module: {e}"))?;
        let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("plugin").to_owned();
        let state = State {
            name: stem.clone(),
            limits: StoreLimitsBuilder::new().memory_size(MEMORY_LIMIT).instances(1).build(),
            subscriptions: HashSet::new(),
            storage: BTreeMap::new(),
            storage_path: PathBuf::new(),
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|s| &mut s.limits);
        store.set_fuel(FUEL_PER_CALL).map_err(|e| e.to_string())?;
        let instance = self.linker().instantiate_and_start(&mut store, &module).map_err(|e| format!("instantiate: {e}"))?;

        let abi = instance
            .get_typed_func::<(), i32>(&store, "bd_abi")
            .map_err(|_| "missing export bd_abi (not a BetterDiscord plugin?)".to_string())?
            .call(&mut store, ())
            .map_err(|e| e.to_string())?;
        if abi != ABI_VERSION {
            return Err(format!("plugin ABI {abi}, host supports {ABI_VERSION}"));
        }
        let exports = Exports {
            memory: instance.get_memory(&store, "memory").ok_or("missing export memory")?,
            alloc: instance.get_typed_func(&store, "bd_alloc").map_err(|e| format!("bd_alloc: {e}"))?,
            free: instance.get_typed_func(&store, "bd_free").map_err(|e| format!("bd_free: {e}"))?,
            start: instance.get_typed_func(&store, "bd_start").ok(),
            stop: instance.get_typed_func(&store, "bd_stop").ok(),
            event: instance.get_typed_func(&store, "bd_event").ok(),
        };
        let packed = instance
            .get_typed_func::<(), i64>(&store, "bd_manifest")
            .map_err(|e| format!("bd_manifest: {e}"))?
            .call(&mut store, ())
            .map_err(|e| e.to_string())?;
        let (p, l) = ((packed as u64 >> 32) as usize, (packed as u64 & 0xffff_ffff) as usize);
        let raw = exports.memory.data(&store).get(p..p + l).ok_or("manifest out of bounds")?.to_vec();
        let manifest: Manifest = serde_json::from_slice(&raw).map_err(|e| format!("bad manifest: {e}"))?;
        if manifest.name.is_empty() || !manifest.name.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)) {
            return Err(format!("invalid plugin name {:?}", manifest.name));
        }
        if self.plugins.iter().any(|p| p.manifest.name == manifest.name) {
            return Err(format!("duplicate plugin name {:?}", manifest.name));
        }

        // identity is assigned by BD, never taken from the manifest name
        let (id, res) = self.registry.resolve(AddonKind::Plugin, file, &manifest.name, wasm);
        match &res {
            Resolution::Replaced { previous } => tracing::warn!(target: "bd::plugins", plugin = %manifest.name, %previous,
                "file now holds a different plugin: new identity, previous grants and storage not inherited"),
            Resolution::Updated => tracing::info!(target: "bd::plugins", plugin = %manifest.name, "plugin updated"),
            _ => {}
        }
        if let Err(e) = self.registry.save(&self.registry_path) {
            tracing::warn!(target: "bd::plugins", "addon registry not saved: {e}");
        }
        let st = store.data_mut();
        st.name = manifest.name.clone();
        st.storage_path = self.data_dir.join(format!("{id}.json"));
        st.storage = std::fs::read(&st.storage_path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();

        self.plugins.push(Plugin { id, manifest: manifest.clone(), file: file.to_owned(), store, exports, _instance: instance, failed: false });
        Ok(manifest)
    }

    pub fn list(&self) -> Vec<PluginInfo> {
        self.plugins.iter().map(|p| PluginInfo { id: p.id.clone(), manifest: p.manifest.clone(), file: p.file.clone(), failed: p.failed }).collect()
    }

    pub fn start_all(&mut self) {
        for p in &mut self.plugins {
            if let Some(f) = p.exports.start {
                p.guarded("bd_start", |s| f.call(s, ()));
            }
        }
    }

    pub fn stop_all(&mut self) {
        for p in &mut self.plugins {
            if let Some(f) = p.exports.stop {
                p.guarded("bd_stop", |s| f.call(s, ()));
            }
        }
    }

    /// True if any live plugin subscribed to `kind` (cheap pre-check for hot paths).
    pub fn wants(&self, kind: &str) -> bool {
        self.plugins.iter().any(|p| !p.failed && p.store.data().subscriptions.contains(kind))
    }

    /// Deliver an event to subscribed plugins. `payload` is JSON.
    pub fn emit(&mut self, kind: &str, payload: &str) {
        for p in &mut self.plugins {
            if p.failed || !p.store.data().subscriptions.contains(kind) {
                continue;
            }
            let Some(ev) = p.exports.event else { continue };
            let (alloc, free, mem) = (p.exports.alloc, p.exports.free, p.exports.memory);
            p.guarded("bd_event", |s| {
                let kl = kind.len() as i32;
                let pl = payload.len() as i32;
                let kp = alloc.call(&mut *s, kl.max(1))?;
                let pp = alloc.call(&mut *s, pl.max(1))?;
                let ok = mem.write(&mut *s, kp as u32 as usize, kind.as_bytes()).is_ok()
                    && mem.write(&mut *s, pp as u32 as usize, payload.as_bytes()).is_ok();
                let r = if ok { ev.call(&mut *s, (kp, kl, pp, pl)) } else { Ok(()) };
                free.call(&mut *s, (kp, kl.max(1)))?;
                free.call(&mut *s, (pp, pl.max(1)))?;
                r
            });
        }
    }
}

impl Plugin {
    fn guarded(&mut self, what: &str, f: impl FnOnce(&mut Store<State>) -> Result<(), wasmi::Error>) {
        if self.failed {
            return;
        }
        let _ = self.store.set_fuel(FUEL_PER_CALL);
        if let Err(e) = f(&mut self.store) {
            self.failed = true;
            tracing::error!(target: "bd::plugins", plugin = %self.manifest.name, "{what} trapped, plugin disabled: {e}");
        }
    }
}
