//! `spawn(async move { … })`: futures run on the UI thread, polled by
//! [`crate::Ui::update`]. A task belongs to the component that spawned it and
//! is cancelled (dropped) when that component is destroyed.
//!
//! Wakers may be called from any thread: they flag the task and call the
//! backend's wake hook ([`set_wake_hook`]) so it schedules a frame.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};

type Fut = Pin<Box<dyn Future<Output = ()>>>;

struct Task {
    fut: Option<Fut>,
    woken: Arc<AtomicBool>,
}

thread_local! {
    static TASKS: RefCell<Vec<Option<Task>>> = const { RefCell::new(Vec::new()) };
    /// "a task of this UI thread was woken" (wakers carry a clone)
    static WOKEN: Arc<AtomicBool> = Arc::new(AtomicBool::new(false));
}
type Hook = Arc<dyn Fn() + Send + Sync>;
static HOOK: Mutex<Option<Hook>> = Mutex::new(None);

/// (the task's flag, its UI thread's flag)
struct Flag(Arc<AtomicBool>, Arc<AtomicBool>);

impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.store(true, Ordering::Release);
        self.1.store(true, Ordering::Release);
        if let Some(h) = HOOK.lock().ok().and_then(|h| h.clone()) {
            h();
        }
    }
}

/// The backend's "something to do, schedule a frame" callback.
pub fn set_wake_hook(f: impl Fn() + Send + Sync + 'static) {
    *HOOK.lock().unwrap() = Some(Arc::new(f));
}

/// Run `fut` on the UI thread; cancelled when the current component dies.
pub fn spawn(fut: impl Future<Output = ()> + 'static) {
    let id = TASKS.with(|t| {
        let mut t = t.borrow_mut();
        t.push(Some(Task { fut: Some(Box::pin(fut)), woken: Arc::new(AtomicBool::new(true)) }));
        t.len() - 1
    });
    WOKEN.with(|w| w.store(true, Ordering::Release));
    crate::reactive::on_cleanup(move || {
        TASKS.with(|t| {
            if let Some(slot) = t.borrow_mut().get_mut(id) {
                *slot = None;
            }
        });
    });
}

/// True if a task of this thread was woken since the last [`poll`].
pub fn has_woken() -> bool {
    WOKEN.with(|w| w.load(Ordering::Acquire))
}

/// Poll every woken task once. Returns true if any ran.
pub fn poll() -> bool {
    let thread_flag = WOKEN.with(|w| w.clone());
    if !thread_flag.swap(false, Ordering::AcqRel) {
        return false;
    }
    let n = TASKS.with(|t| t.borrow().len());
    let mut ran = false;
    for i in 0..n {
        // take the future out so it may spawn or cancel tasks while running
        let job = TASKS.with(|t| {
            let mut t = t.borrow_mut();
            let task = t.get_mut(i)?.as_mut()?;
            if !task.woken.swap(false, Ordering::AcqRel) {
                return None;
            }
            Some((task.fut.take()?, task.woken.clone()))
        });
        let Some((mut fut, flag)) = job else { continue };
        ran = true;
        let waker = Waker::from(Arc::new(Flag(flag, thread_flag.clone())));
        let done = matches!(fut.as_mut().poll(&mut Context::from_waker(&waker)), Poll::Ready(()));
        TASKS.with(|t| {
            let mut t = t.borrow_mut();
            if let Some(slot) = t.get_mut(i) {
                match slot {
                    // finished: free the slot
                    Some(_) if done => *slot = None,
                    Some(task) => task.fut = Some(fut),
                    // cancelled while running: drop it
                    None => {}
                }
            }
        });
    }
    ran
}

/// Number of unfinished tasks (tests).
pub fn live_tasks() -> usize {
    TASKS.with(|t| t.borrow().iter().filter(|x| x.is_some()).count())
}
