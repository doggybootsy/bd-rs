//! Running code on the app's main (UI) thread, the one that owns the views.
//!
//! BD is loaded on the main thread, so at load time it takes that thread's
//! `ALooper` and registers the read end of a pipe with it. [`run`] queues a
//! closure and writes a byte to the pipe; the looper then calls [`on_ready`]
//! on the main thread, which runs everything queued.

use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};

type Job = Box<dyn FnOnce() + Send>;

static QUEUE: Mutex<Vec<Job>> = Mutex::new(Vec::new());
static WRITE_FD: AtomicI32 = AtomicI32::new(-1);
static MAIN_TID: AtomicU64 = AtomicU64::new(0);

#[allow(non_camel_case_types)]
type ALooper = libc::c_void;
type Callback = unsafe extern "C" fn(fd: libc::c_int, events: libc::c_int, data: *mut libc::c_void) -> libc::c_int;

const ALOOPER_EVENT_INPUT: libc::c_int = 1;
const ALOOPER_POLL_CALLBACK: libc::c_int = -2;

#[link(name = "android")]
unsafe extern "C" {
	fn ALooper_forThread() -> *mut ALooper;
	fn ALooper_acquire(looper: *mut ALooper);
	fn ALooper_addFd(
		looper: *mut ALooper,
		fd: libc::c_int,
		ident: libc::c_int,
		events: libc::c_int,
		callback: Callback,
		data: *mut libc::c_void,
	) -> libc::c_int;
}

/// Take this thread's looper as "the main thread". Call once, from the main
/// thread (BD's load). Fails if the thread has no looper.
pub fn init() -> Result<(), String> {
	unsafe {
		let looper = ALooper_forThread();
		if looper.is_null() {
			return Err("this thread has no looper".into());
		}
		let mut fds = [0 as libc::c_int; 2];
		if libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) != 0 {
			return Err(format!("pipe2: {}", std::io::Error::last_os_error()));
		}
		ALooper_acquire(looper);
		if ALooper_addFd(looper, fds[0], ALOOPER_POLL_CALLBACK, ALOOPER_EVENT_INPUT, on_ready, std::ptr::null_mut()) != 1 {
			return Err("ALooper_addFd failed".into());
		}
		WRITE_FD.store(fds[1], Ordering::Relaxed);
		MAIN_TID.store(libc::gettid() as u64, Ordering::Relaxed);
	}
	Ok(())
}

/// Whether this is the main thread.
pub fn is_main() -> bool {
	MAIN_TID.load(Ordering::Relaxed) == unsafe { libc::gettid() } as u64
}

/// Queue `f` on the main thread (after whatever it is doing now).
pub fn run(f: impl FnOnce() + Send + 'static) {
	if let Ok(mut q) = QUEUE.lock() {
		q.push(Box::new(f));
	}
	let fd = WRITE_FD.load(Ordering::Relaxed);
	if fd >= 0 {
		unsafe { libc::write(fd, [1u8].as_ptr().cast(), 1) };
	}
}

/// Run `f` on the main thread and wait for what it returns (None: it
/// panicked, or took longer than five seconds).
pub fn call<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> Option<R> {
	if is_main() {
		return Some(f());
	}
	let (tx, rx) = std::sync::mpsc::channel();
	run(move || {
		let _ = tx.send(f());
	});
	rx.recv_timeout(std::time::Duration::from_secs(5)).ok()
}

unsafe extern "C" fn on_ready(fd: libc::c_int, _events: libc::c_int, _data: *mut libc::c_void) -> libc::c_int {
	let mut buf = [0u8; 64];
	while unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
	let jobs = QUEUE.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
	for job in jobs {
		// (a panic must never unwind into the looper: it would take the app down)
		if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
			crate::log("a main-thread job panicked (caught)");
		}
	}
	1
}
