//! The pointer in Phoenix's own coordinates, to tell the hovered row from the selected one.

use std::sync::atomic::{AtomicIsize, Ordering};
use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{InvalidateRect, ScreenToClient};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
	EnumWindows, GW_OWNER, GetClientRect, GetCursorPos, GetWindow, GetWindowThreadProcessId, IsWindow, IsWindowVisible, IsZoomed,
	GetWindowRect, SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SendMessageTimeoutW, SetWindowPos, WM_SIZE,
};

static MAIN: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn visit(hwnd: HWND, best: LPARAM) -> i32 {
	unsafe {
		let mut pid = 0;
		GetWindowThreadProcessId(hwnd, &mut pid);
		if pid != GetCurrentProcessId() || IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() {
			return 1;
		}
		let mut rect: RECT = std::mem::zeroed();
		GetClientRect(hwnd, &mut rect);
		let area = (rect.right - rect.left) as i64 * (rect.bottom - rect.top) as i64;
		let best = &mut *(best as *mut (i64, HWND));
		if area > best.0 {
			*best = (area, hwnd);
		}
		1
	}
}

/// Finds Phoenix's main window (the largest visible top-level one of this process).
pub fn find_window() {
	let mut best: (i64, HWND) = (0, std::ptr::null_mut());
	unsafe { EnumWindows(Some(visit), &mut best as *mut _ as LPARAM) };
	MAIN.store(best.1 as isize, Ordering::Relaxed);
}

/// The pointer in the window's logical pixels, which the quads use.
pub fn logical() -> Option<[f32; 2]> {
	let hwnd = MAIN.load(Ordering::Relaxed) as HWND;
	unsafe {
		if hwnd.is_null() || IsWindow(hwnd) == 0 {
			return None;
		}
		let mut p = POINT { x: 0, y: 0 };
		if GetCursorPos(&mut p) == 0 || ScreenToClient(hwnd, &mut p) == 0 {
			return None;
		}
		let scale = (GetDpiForWindow(hwnd).max(96) as f32) / 96.0;
		Some([p.x as f32 / scale, p.y as f32 / scale])
	}
}

/// Makes Phoenix repaint the whole window. It only redraws damaged regions, so what was on
/// screen before the hooks went in (or before a theme changed) would otherwise stay native.
/// A `WM_SIZE` with the unchanged size is its cue to rebuild its frame.
pub fn force_redraw() {
	refresh(false);
}

pub fn refresh(rebuild: bool) {
	refresh_inner(rebuild, || {});
}

pub(crate) fn refresh_inner(rebuild: bool, between: impl FnOnce()) {
	let hwnd = MAIN.load(Ordering::Relaxed) as HWND;
	unsafe {
		if hwnd.is_null() || IsWindow(hwnd) == 0 {
			return;
		}
		let mut rect: RECT = std::mem::zeroed();
		GetClientRect(hwnd, &mut rect);
		let size = ((rect.bottom as usize & 0xffff) << 16) | (rect.right as usize & 0xffff);
		let kind = if IsZoomed(hwnd) != 0 { 2 } else { 0 };
		let mut result = 0;
		if rebuild {
			let mut owner = 0;
			GetWindowThreadProcessId(hwnd, &mut owner);
			if owner != GetCurrentProcessId() || rect.right <= 1 || rect.bottom <= 1
				|| windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(hwnd) != 0 { return; }
			SendMessageTimeoutW(hwnd, WM_SIZE, kind, size as isize - 1, SMTO_ABORTIFHUNG, 500, &mut result);
			between();
		}
		SendMessageTimeoutW(hwnd, WM_SIZE, kind, size as isize, SMTO_ABORTIFHUNG, 500, &mut result);
		InvalidateRect(hwnd, std::ptr::null(), 0);
	}
}

/// Makes Phoenix repaint everything: it only redraws damaged regions, so pixels drawn before the
/// hooks went in (or before a theme change) survive wherever nothing is damaged. A real resize
/// (two pixels wider, then back) recreates its buffers and paints the whole window.
pub fn force_full_redraw() {
	let hwnd = MAIN.load(Ordering::Relaxed) as HWND;
	unsafe {
		if hwnd.is_null() || IsWindow(hwnd) == 0 || IsZoomed(hwnd) != 0 {
			return;
		}
		let mut rect: RECT = std::mem::zeroed();
		GetWindowRect(hwnd, &mut rect);
		let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
		let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
		SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, w + 2, h, flags);
		SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, w, h, flags);
	}
}

#[cfg(all(target_arch = "x86_64", feature = "phoenix-layout"))]
pub(crate) fn main_window() -> HWND {
	MAIN.load(Ordering::Relaxed) as HWND
}
