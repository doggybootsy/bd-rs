//! Local, token-authenticated desktop inspector transport.
use crate::{Discovery, PROTOCOL_VERSION, Request, ServerMsg};
use serde_json::Value;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

pub type Writer = Arc<Mutex<TcpStream>>;
type Handler = dyn Fn(&Request, &Writer, Instant) -> Result<Value, String> + Send + Sync;
static CLIENTS: Mutex<Vec<Weak<Mutex<TcpStream>>>> = Mutex::new(Vec::new());

pub fn broadcast(event: &str, data: Value) {
	let msg = ServerMsg::Event { event: event.into(), data };
	CLIENTS.lock().unwrap().retain(|w| w.upgrade().is_some_and(|w| send(&w, &msg).is_ok()));
}

pub fn send(w: &Writer, msg: &ServerMsg) -> io::Result<()> {
	let mut line = serde_json::to_vec(msg)?;
	line.push(b'\n');
	w.lock().unwrap().write_all(&line)
}

/// Publish discovery in the user's BD profile. The endpoint is always loopback.
pub fn start(
	path: &Path,
	mut hello: Value,
	handle: impl Fn(&Request, &Writer, Instant) -> Result<Value, String> + Send + Sync + 'static,
) -> io::Result<u16> {
	let listener = TcpListener::bind(("127.0.0.1", 0))?;
	let port = listener.local_addr()?.port();
	let mut random = [0u8; 16];
	getrandom::fill(&mut random).map_err(|e| io::Error::other(e.to_string()))?;
	let token: String = random.iter().map(|b| format!("{b:02x}")).collect();
	let pid = std::process::id();
	hello["pid"] = pid.into();
	hello["protocol"] = PROTOCOL_VERSION.into();
	let disc = Discovery {
		port,
		token: token.clone(),
		pid,
		protocol: PROTOCOL_VERSION,
	};
	let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
	std::fs::create_dir_all(dir)?;
	let mut file = tempfile::NamedTempFile::new_in(dir)?;
	serde_json::to_writer_pretty(file.as_file_mut(), &disc)?;
	file.persist(path)?;
	let handle = Arc::new(handle);
	let started = Instant::now();
	std::thread::Builder::new()
		.name("bd-inspector".into())
		.spawn(move || {
			let hello = Arc::new(hello);
			for conn in listener.incoming().flatten() {
				let (token, hello, handle) = (token.clone(), hello.clone(), handle.clone());
				let _ = std::thread::Builder::new().name("bd-inspector-conn".into()).spawn(move || {
					let _ = serve(conn, &token, started, &hello, &*handle);
				});
			}
		})
		.inspect_err(|_| {
			let _ = std::fs::remove_file(path);
		})?;
	Ok(port)
}

fn serve(conn: TcpStream, token: &str, started: Instant, hello: &Value, handle: &Handler) -> std::io::Result<()> {
	let writer = Arc::new(Mutex::new(conn.try_clone()?));
	let reader = BufReader::new(conn);
	let mut authed = false;
	for line in reader.lines() {
		let line = line?;
		let req: Request = match serde_json::from_str(&line) {
			Ok(r) => r,
			Err(e) => {
				send(
					&writer,
					&ServerMsg::Response {
						id: 0,
						result: None,
						error: Some(format!("bad request: {e}")),
					},
				)?;
				continue;
			}
		};
		let result = if !authed {
			if req.method == "hello" && req.params.get("token").and_then(Value::as_str) == Some(token) {
				authed = true;
				let mut clients = CLIENTS.lock().unwrap();
				clients.retain(|w| w.strong_count() > 0);
				clients.push(Arc::downgrade(&writer));

				Ok(hello.clone())
			} else {
				send(
					&writer,
					&ServerMsg::Response {
						id: req.id,
						result: None,
						error: Some("unauthorized".into()),
					},
				)?;
				return Ok(());
			}
		} else {
			handle(&req, &writer, started)
		};
		let msg = match result {
			Ok(v) => ServerMsg::Response {
				id: req.id,
				result: Some(v),
				error: None,
			},
			Err(e) => ServerMsg::Response {
				id: req.id,
				result: None,
				error: Some(e),
			},
		};
		send(&writer, &msg)?;
	}
	Ok(())
}
