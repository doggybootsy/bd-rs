//! Place the GPUI sidebar from the native Developer row's paint bounds.
//! Only geometry crosses the thread boundary. No timer samples scroll position.
use super::settings::ROOM;
use std::sync::{
	Mutex,
	atomic::{AtomicBool, AtomicIsize, Ordering::*},
};
use windows_sys::Win32::{
	Foundation::*,
	Graphics::Gdi::ClientToScreen,
	System::Threading::GetCurrentThreadId,
	UI::{HiDpi::GetDpiForWindow, Shell::*, WindowsAndMessaging::*},
};
static HOST: AtomicIsize = AtomicIsize::new(0);
static DISMISS: AtomicBool = AtomicBool::new(false);
static LAST: Mutex<Option<(usize, isize)>> = Mutex::new(None);
// Private message to the verified bd-inspector sidebar.
const PLACE: u32 = WM_APP + 0x3bd;
pub fn attach(hwnd: HWND, pid: u32) {
	let mut actual = 0;
	unsafe {
		GetWindowThreadProcessId(hwnd, &mut actual);
	}
	if actual == pid && !hwnd.is_null() {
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
	*LAST.lock().unwrap() = None;
}
unsafe extern "system" fn navigation(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, id: usize, _: usize) -> LRESULT {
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
		let mut last = LAST.lock().unwrap();
		if *last != pos {
			let (w, l) = pos.unwrap_or_default();
			if PostMessageW(hwnd, PLACE, w, l) != 0 {
				*last = pos;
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
