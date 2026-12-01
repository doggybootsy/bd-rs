//! Small futures for bd_ui tasks: a cross-thread [`Notify`] (the network
//! reader wakes the UI task) and [`sleep`].

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};
use std::time::Duration;

/// Set from any thread; awaited on the UI thread.
#[derive(Default)]
pub struct Notify {
	flag: AtomicBool,
	waker: Mutex<Option<Waker>>,
}

impl Notify {
	pub fn notify(&self) {
		self.flag.store(true, Ordering::Release);
		if let Some(w) = self.waker.lock().unwrap().take() {
			w.wake();
		}
	}

	/// Resolves once [`Notify::notify`] was called since the last wait.
	pub fn wait(self: &Arc<Self>) -> impl Future<Output = ()> + use<> {
		let me = self.clone();
		std::future::poll_fn(move |cx| {
			if me.flag.swap(false, Ordering::AcqRel) {
				return Poll::Ready(());
			}
			*me.waker.lock().unwrap() = Some(cx.waker().clone());
			// a notify between the swap and storing the waker
			if me.flag.swap(false, Ordering::AcqRel) {
				Poll::Ready(())
			} else {
				Poll::Pending
			}
		})
	}
}

/// Resolves after `d` (a short-lived thread does the waiting).
pub fn sleep(d: Duration) -> impl Future<Output = ()> {
	let n = Arc::new(Notify::default());
	let started = std::cell::Cell::new(false);
	let wait = n.wait();
	async move {
		if !started.replace(true) {
			let n = n.clone();
			std::thread::spawn(move || {
				std::thread::sleep(d);
				n.notify();
			});
		}
		wait.await
	}
}
