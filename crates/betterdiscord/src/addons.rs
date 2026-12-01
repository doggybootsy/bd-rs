//! Addon identity.
//!
//! An addon's name is self-declared (plugin manifest, theme `@name`) and NOT
//! an identity: any addon can claim any name. Everything that must not leak
//! between addons — network grants, plugin storage — is keyed by an
//! [`AddonId`] that BetterDiscord assigns and the addon never sees or chooses.
//!
//! The [`Registry`] (`addons.json`) maps an installed file to its id:
//! - new file                         → new id
//! - same file, same name, new bytes  → update: id kept (grants and storage carry over)
//! - same file, different name        → a different addon: new id, nothing inherited
//!
//! Local write access to the addon folder is out of scope (it already means
//! full compromise); this stops addons from impersonating each other.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// BetterDiscord-assigned addon identity: 128 random bits, hex.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AddonId(String);

impl AddonId {
    pub fn generate() -> AddonId {
        let mut b = [0u8; 16];
        getrandom::fill(&mut b).expect("system RNG unavailable");
        AddonId(b.iter().map(|x| format!("{x:02x}")).collect())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// Only for ids read back from BD's own files (registry, policy).
    pub fn from_stored(s: &str) -> Option<AddonId> {
        (s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit())).then(|| AddonId(s.to_ascii_lowercase()))
    }
}

impl std::fmt::Display for AddonId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AddonKind {
    Plugin,
    Theme,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub id: AddonId,
    pub kind: AddonKind,
    /// Display name as last declared by the addon (not identity).
    pub name: String,
    pub file: String,
    /// Change detection only (FNV-1a 64), not a security boundary.
    pub fingerprint: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolution {
    New,
    Unchanged,
    Updated,
    /// The file now holds a different addon (`previous` was its old name).
    Replaced { previous: String },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Registry {
    #[serde(default)]
    pub records: Vec<Record>,
}

fn fingerprint(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

impl Registry {
    pub fn load(path: &Path) -> Registry {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap())?;
        std::fs::rename(tmp, path)
    }

    /// Identify the addon in `file` that declares `name` with `content`.
    pub fn resolve(&mut self, kind: AddonKind, file: &Path, name: &str, content: &[u8]) -> (AddonId, Resolution) {
        let file_key = file.canonicalize().unwrap_or_else(|_| file.to_path_buf()).display().to_string();
        let fp = fingerprint(content);
        if let Some(r) = self.records.iter_mut().find(|r| r.kind == kind && r.file == file_key) {
            if r.name == name {
                let res = if r.fingerprint == fp { Resolution::Unchanged } else { Resolution::Updated };
                r.fingerprint = fp;
                return (r.id.clone(), res);
            }
            let previous = std::mem::replace(&mut r.name, name.to_owned());
            r.id = AddonId::generate();
            r.fingerprint = fp;
            return (r.id.clone(), Resolution::Replaced { previous });
        }
        let id = AddonId::generate();
        self.records.push(Record { id: id.clone(), kind, name: name.to_owned(), file: file_key, fingerprint: fp });
        (id, Resolution::New)
    }

    pub fn get(&self, id: &AddonId) -> Option<&Record> {
        self.records.iter().find(|r| &r.id == id)
    }
}
