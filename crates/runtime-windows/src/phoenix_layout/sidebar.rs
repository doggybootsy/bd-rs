//! Place the GPUI sidebar from the native Developer row's paint bounds.
//! Only geometry crosses the thread boundary. No timer samples scroll position.
use super::settings::ROOM;
use std::sync::{
	Mutex,
	atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicUsize, Ordering::*},
};
use windows_sys::Win32::{
	Foundation::*,
	Graphics::Gdi::ClientToScreen,
	System::Threading::GetCurrentThreadId,
	UI::{HiDpi::GetDpiForWindow, Shell::*, WindowsAndMessaging::*},
};
static CAPABLE: AtomicBool = AtomicBool::new(false);
// Do not keep waiting on a busy renderer. Retry periodically even during continuous scrolling.
static BACKOFF: Mutex<Option<std::time::Instant>> = Mutex::new(None);
static HOST: AtomicIsize = AtomicIsize::new(0);
static DISMISS: AtomicBool = AtomicBool::new(false);
type Placement = Option<(usize, isize)>;
#[derive(Default)]
struct Frame {
	applied: Placement,
	next: Placement,
}
impl Frame {
	fn stage(&mut self, pos: Placement) -> bool {
		let was_pending = self.next != self.applied;
		self.next = pos;
		!was_pending && self.next != self.applied
	}
	fn take(&mut self) -> Option<Placement> {
		if self.next == self.applied {
			return None;
		}
		self.applied = self.next;
		Some(self.applied)
	}
}
static FRAME: Mutex<Frame> = Mutex::new(Frame {
	applied: None,
	next: None,
});
static PENDING: AtomicBool = AtomicBool::new(false);
static FALLBACK: AtomicU32 = AtomicU32::new(0);
static DRAWN: AtomicUsize = AtomicUsize::new(0);
static DEFERRED: AtomicUsize = AtomicUsize::new(0);
static QUEUED: AtomicUsize = AtomicUsize::new(0);
static DRAW_THREAD: AtomicU32 = AtomicU32::new(0);
pub(super) fn stats() -> serde_json::Value {
	let parent = crate::cursor::main_window();
	let ui = unsafe { GetWindowThreadProcessId(parent, std::ptr::null_mut()) };
	serde_json::json!({"native_draw":DRAWN.load(Relaxed),"message_fallback":DEFERRED.load(Relaxed),"async_host":QUEUED.load(Relaxed),"draw_on_ui_thread":ui!=0 && DRAW_THREAD.load(Relaxed)==ui})
}
/// GPUI can compute several candidate positions before submitting one
/// frame. Commit the final one after the first native draw on its UI thread.
pub(crate) fn drawn() {
	if DRAW_THREAD.load(Relaxed) == 0 {
		DRAW_THREAD.store(unsafe { GetCurrentThreadId() }, Relaxed);
	}
	if !PENDING.load(Acquire) {
		return;
	}
	let owner = crate::cursor::main_window();
	if !owner.is_null() && unsafe { GetWindowThreadProcessId(owner, std::ptr::null_mut()) == GetCurrentThreadId() } {
		flush(true);
	}
}

// Private message to the verified bd-inspector sidebar.
const PLACE: u32 = WM_APP + 0x3bd;
pub fn attach(hwnd: HWND, pid: u32, sync: bool) {
	let mut actual = 0;
	unsafe {
		GetWindowThreadProcessId(hwnd, &mut actual);
	}
	if actual == pid && !hwnd.is_null() {
		CAPABLE.store(sync, Release);
		*BACKOFF.lock().unwrap() = None;
		HOST.store(hwnd as isize, Release);
		crate::cursor::refresh(true);
	}
}
pub fn dismissed() -> bool {
	DISMISS.swap(false, AcqRel)
}
pub fn hide() {
	let hwnd = HOST.load(Acquire) as HWND;
	if !hwnd.is_null() {
		unsafe {
			PostMessageW(hwnd, PLACE, 0, 0);
		}
	}
	PENDING.store(false, Release);
	*FRAME.lock().unwrap() = Frame::default();
	*BACKOFF.lock().unwrap() = None;
}
unsafe extern "system" fn navigation(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, id: usize, _: usize) -> LRESULT {
	if msg != 0 && msg == FALLBACK.load(Acquire) {
		flush(false);
		return 0;
	}
	if matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_XBUTTONDOWN) {
		DISMISS.store(true, Release);
	}
	unsafe {
		if msg == WM_NCDESTROY {
			RemoveWindowSubclass(hwnd, Some(navigation), id);
		}
		DefSubclassProc(hwnd, msg, w, l)
	}
}
fn geometry(x: i32, y: i32, width: i32, height: i32, start: i32, end: i32) -> Option<(usize, isize)> {
	if width <= 0 || height <= 0 || start >= end || start < 0 || end > height {
		return None;
	}
	let mut packed = 0u64;
	for n in [end, start, height, width] {
		packed = (packed << 16) | u16::try_from(n).ok()? as u64;
	}
	Some(((x as u32 as usize) | ((y as u32 as usize) << 32), packed as isize))
}
pub fn place([x, row, width, _]: [f32; 4], [_, top, _, height]: [f32; 4]) {
	let hwnd = HOST.load(Acquire) as HWND;
	let parent = crate::cursor::main_window();
	if hwnd.is_null() || parent.is_null() {
		return;
	}
	unsafe {
		if GetWindowThreadProcessId(parent, std::ptr::null_mut()) != GetCurrentThreadId() {
			return;
		}
		static INSTALLED: AtomicBool = AtomicBool::new(false);
		if !INSTALLED.load(Relaxed) {
			if SetWindowSubclass(parent, Some(navigation), navigation as *const () as usize, 0) == 0 {
				return;
			}
			FALLBACK.store(
				RegisterWindowMessageW(windows_sys::w!("BetterDiscord.Phoenix.Settings.Frame.1")),
				Release,
			);
			INSTALLED.store(true, Relaxed);
		}
		let scale = GetDpiForWindow(parent) as f32 / 96.;
		let px = |v: f32| (scale * v).round() as i32;
		let y = px(row - ROOM);
		let mut origin = POINT { x: px(x), y };
		if ClientToScreen(parent, &mut origin) == 0 {
			return;
		}
		let pos = geometry(
			origin.x,
			origin.y,
			px(x + width) - px(x),
			px(row) - y,
			(px(top) - y).max(0),
			px(row.min(top + height)) - y,
		);
		let schedule = FRAME.lock().unwrap().stage(pos);
		if schedule {
			PENDING.store(true, Release);
			let msg = FALLBACK.load(Acquire);
			if msg == 0 || PostMessageW(parent, msg, 0, 0) == 0 {
				flush(false);
			}
		}
	}
}
fn flush(native: bool) {
	if !PENDING.swap(false, AcqRel) {
		return;
	}
	let Some(pos) = FRAME.lock().unwrap().take() else {
		return;
	};
	let hwnd = HOST.load(Acquire) as HWND;
	if hwnd.is_null() {
		return;
	}
	if native {
		DRAWN.fetch_add(1, Relaxed);
	} else {
		DEFERRED.fetch_add(1, Relaxed);
	}
	unsafe {
		// Bound a stalled host to one short wait per retry interval. Queued
		// updates must not keep pushing the retry deadline forward.
		let (w, l) = pos.unwrap_or_default();
		let mut applied = 0;
		let syncing = CAPABLE.load(Acquire)
			&& BACKOFF
				.lock()
				.unwrap()
				.is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(250));
		let sent = syncing
			&& SendMessageTimeoutW(hwnd, PLACE + 1, w, l, SMTO_ABORTIFHUNG | SMTO_BLOCK, 2, &mut applied) != 0
			&& applied == 1;
		if syncing && !sent {
			*BACKOFF.lock().unwrap() = Some(std::time::Instant::now());
		}
		if !sent {
			QUEUED.fetch_add(1, Relaxed);
			if PostMessageW(hwnd, PLACE, w, l) == 0 {
				*FRAME.lock().unwrap() = Frame::default();
			}
		}
	}
}
#[test]
fn signed_origin_and_partial_clip() {
	let (xy, size) = geometry(-37, 750, 220, 162, 0, 82).unwrap();
	assert_eq!(xy as i32, -37);
	assert_eq!((xy >> 32) as i32, 750);
	assert_eq!(size as u64, 82 << 48 | 162 << 16 | 220);
	assert!(geometry(0, 0, 220, 162, 0, -1).is_none());
	assert!(geometry(0, 0, 220, 162, 162, 162).is_none());
}

#[test]
fn commit_only_final_paint_position() {
	let mut f = Frame::default();
	let a = Some((1, 2));
	let b = Some((3, 4));
	assert!(f.stage(a));
	assert!(!f.stage(b));
	assert_eq!(f.take(), Some(b));
	assert_eq!(f.take(), None);
	assert!(f.stage(a));
	assert!(!f.stage(b));
	assert_eq!(f.take(), None);
	assert!(f.stage(None));
	assert_eq!(f.take(), Some(None));
}
