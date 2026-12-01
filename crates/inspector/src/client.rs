//! Connection to the runtime's inspector server.

use anyhow::{Context, Result, bail};
use devtools_protocol::{Discovery, Request, ServerMsg};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

pub struct Client {
    writer: TcpStream,
    next_id: u64,
    pub inbox: Receiver<ServerMsg>,
    pub discovery: Discovery,
}

impl Client {
    /// Connect + authenticate. `wake` is called whenever a message arrives.
    pub fn connect(discovery_path: &Path, wake: impl Fn() + Send + 'static) -> Result<Client> {
        let disc: Discovery = serde_json::from_slice(
            &std::fs::read(discovery_path).with_context(|| format!("read {}", discovery_path.display()))?,
        )
        .context("parse discovery file")?;
        if disc.protocol != devtools_protocol::PROTOCOL_VERSION {
            bail!("runtime speaks protocol v{}, inspector v{}", disc.protocol, devtools_protocol::PROTOCOL_VERSION);
        }
        let addr = format!("127.0.0.1:{}", disc.port);
        let stream = TcpStream::connect_timeout(&addr.parse()?, Duration::from_secs(2))
            .with_context(|| format!("connect {addr} (is BetterDiscord running?)"))?;
        stream.set_nodelay(true).ok();
        let reader = BufReader::new(stream.try_clone()?);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in reader.lines() {
                let Ok(line) = line else { break };
                match serde_json::from_str::<ServerMsg>(&line) {
                    Ok(m) => {
                        if tx.send(m).is_err() {
                            break;
                        }
                        wake();
                    }
                    Err(e) => eprintln!("bad message from runtime: {e}"),
                }
            }
            let _ = tx.send(ServerMsg::Event { event: "disconnected".into(), data: Value::Null });
            wake();
        });
        let mut c = Client { writer: stream, next_id: 1, inbox: rx, discovery: disc };
        let token = c.discovery.token.clone();
        c.send("hello", serde_json::json!({ "token": token }))?;
        Ok(c)
    }

    pub fn send(&mut self, method: &str, params: Value) -> Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        let mut line = serde_json::to_vec(&Request { id, method: method.into(), params })?;
        line.push(b'\n');
        self.writer.write_all(&line)?;
        Ok(id)
    }
}
