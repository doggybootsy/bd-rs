//! Example plugin: counts launches (persistent storage), logs windows and
//! reports frame counts.
use bd_plugin_sdk::*;

#[derive(Default)]
struct Hello {
    frames: u64,
    started_at: i64,
}

impl Plugin for Hello {
    fn start(&mut self) {
        let launches: u64 = storage::get("launches").and_then(|v| v.parse().ok()).unwrap_or(0) + 1;
        storage::set("launches", &launches.to_string());
        self.started_at = now_ms();
        subscribe("window");
        subscribe("frame");
        info!("hello from wasm! launch #{launches}");
    }

    fn stop(&mut self) {
        info!("bye after {} frames", self.frames);
    }

    fn event(&mut self, kind: &str, payload: &str) {
        match kind {
            "window" => info!("window appeared: {payload}"),
            "frame" => {
                self.frames += 1;
                if self.frames == 1 || self.frames % 500 == 0 {
                    let secs = (now_ms() - self.started_at) as f64 / 1000.0;
                    info!("{} frames in {secs:.1}s", self.frames);
                }
            }
            _ => {}
        }
    }
}

plugin!(Hello, name: "hello", version: "0.1.0", author: "BetterDiscord", description: "Example plugin");
