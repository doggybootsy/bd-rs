//! Registry of hook/feature status, shown by the inspector.

use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub struct Status {
    pub ok: bool,
    pub detail: String,
}

static STATUS: Mutex<BTreeMap<String, Status>> = Mutex::new(BTreeMap::new());

pub fn set(name: &str, ok: bool, detail: impl Into<String>) {
    STATUS.lock().unwrap().insert(name.to_owned(), Status { ok, detail: detail.into() });
}

pub fn all() -> Vec<(String, Status)> {
    STATUS.lock().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect()
}
