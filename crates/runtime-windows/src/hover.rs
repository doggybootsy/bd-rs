use std::sync::{OnceLock, mpsc::{SyncSender, sync_channel}};
use std::time::Instant;
use std::io::{BufWriter, Write};

static TRACE: OnceLock<Option<(Instant, SyncSender<String>)>> = OnceLock::new();

pub fn event(message: impl FnOnce() -> String) {
	let trace = TRACE.get_or_init(|| {
		let path = std::env::var_os("BD_HOVER_LOG")?;
		let file = std::fs::File::create_new(path).ok()?;
		let (sender, receiver) = sync_channel::<String>(4096);
		std::thread::Builder::new().name("hover-log".into()).spawn(move || {
			let mut output = BufWriter::new(file);
			for line in receiver.iter().take(100_000) {
				if writeln!(output, "{line}").is_err() || output.flush().is_err() {
					break;
				}
			}
		}).ok()?;
		Some((Instant::now(), sender))
	});
	if let Some((start, sender)) = trace && start.elapsed().as_secs() < 600 {
		let _ = sender.try_send(format!("{} {}", start.elapsed().as_micros(), message()));
	}
}
