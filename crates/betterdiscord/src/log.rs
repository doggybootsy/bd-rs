//! Logging: `tracing` to stderr and (optionally) to a log file.
//!
//! Env:
//! - `BD_LOG`      filter (default `info`)
//! - `BD_LOG_FILE` file to append to (the launcher sets this)

use std::fs::OpenOptions;
use std::sync::{Mutex, Once};
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

static INIT: Once = Once::new();

pub fn init() {
    init_with_file(std::env::var_os("BD_LOG_FILE").map(Into::into));
}

/// Like [`init`] but with an explicit log file (ignores `BD_LOG_FILE`).
/// Use this in processes that spawn Phoenix so the env doesn't leak into it.
pub fn init_with_file(file: Option<std::path::PathBuf>) {
    INIT.call_once(|| {
        let filter = EnvFilter::try_from_env("BD_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
        let stderr = fmt::layer().with_writer(std::io::stderr).with_target(true);
        let file = file.and_then(|p| {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            OpenOptions::new().create(true).append(true).open(&p).ok()
        });
        let file_layer = file.map(|f| fmt::layer().with_ansi(false).with_writer(Mutex::new(f)));
        let _ = tracing_subscriber::registry()
            .with(filter)
            .with(stderr)
            .with(file_layer)
            .with(CaptureLayer)
            .try_init();
        std::panic::set_hook(Box::new(|info| {
            tracing::error!(target: "bd::panic", "{info}");
        }));
    });
}

// ------------------------------------------------------------------ capture
// Keeps recent log lines and fans them out to live subscribers (inspector).

use std::collections::VecDeque;
use std::sync::mpsc;

const RING_CAP: usize = 2000;

#[derive(Debug, Clone)]
pub struct Captured {
    pub ts_ms: u64,
    pub level: String,
    pub target: String,
    pub message: String,
}

static RING: Mutex<VecDeque<Captured>> = Mutex::new(VecDeque::new());
static SUBS: Mutex<Vec<mpsc::Sender<Captured>>> = Mutex::new(Vec::new());

/// Last (up to) 2000 log lines.
pub fn recent() -> Vec<Captured> {
    RING.lock().map(|r| r.iter().cloned().collect()).unwrap_or_default()
}

/// Live stream of new log lines. Dropped receivers are pruned automatically.
pub fn subscribe() -> mpsc::Receiver<Captured> {
    let (tx, rx) = mpsc::channel();
    SUBS.lock().unwrap().push(tx);
    rx
}

struct Visitor {
    message: String,
    fields: String,
}

impl tracing::field::Visit for Visitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        } else {
            use std::fmt::Write;
            let _ = write!(self.fields, " {}={:?}", field.name(), value);
        }
    }
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_owned();
        } else {
            use std::fmt::Write;
            let _ = write!(self.fields, " {}={}", field.name(), value);
        }
    }
}

struct CaptureLayer;

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for CaptureLayer {
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: tracing_subscriber::layer::Context<'_, S>) {
        let mut v = Visitor { message: String::new(), fields: String::new() };
        event.record(&mut v);
        let line = Captured {
            ts_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            level: event.metadata().level().to_string(),
            target: event.metadata().target().to_owned(),
            message: v.message + &v.fields,
        };
        if let Ok(mut r) = RING.try_lock() {
            if r.len() >= RING_CAP {
                r.pop_front();
            }
            r.push_back(line.clone());
        }
        if let Ok(mut subs) = SUBS.try_lock() {
            subs.retain(|s| s.send(line.clone()).is_ok());
        }
    }
}
