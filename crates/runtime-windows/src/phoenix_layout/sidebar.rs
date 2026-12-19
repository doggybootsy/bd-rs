//! Phoenix UI-thread owned surface. No timer, animation or pipe on the scroll path.
use super::settings::{ROOM, module};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering::*};
use windows_sys::Win32::{
	Foundation::*,
	Graphics::Gdi::*,
	System::Threading::GetCurrentThreadId,
	UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};
static CHILD: AtomicIsize = AtomicIsize::new(0);
static PAGE: AtomicUsize = AtomicUsize::new(0);
static REQUEST: AtomicUsize = AtomicUsize::new(0);
static HOVER: AtomicUsize = AtomicUsize::new(0);
const ROWS: [(&str, &str); 4] = [
	("BetterDiscord", "\u{e72c}"),
	("Settings", "\u{e713}"),
	("Custom CSS", "\u{e70f}"),
	("Themes", "\u{e790}"),
];
pub fn redraw() {
	let hwnd = CHILD.load(Acquire) as HWND;
	if !hwnd.is_null() {
		unsafe {
			InvalidateRect(hwnd, std::ptr::null(), 0);
		}
	}
}

fn color(css: Option<&bd_css::ComputedStyle>, property: bd_css::PropertyId, base: u32) -> u32 {
	let Some(bd_css::Value::Color(bd_css::values::Color::Rgba(c))) = css.and_then(|v| v.get(property)) else {
		return base;
	};
	let mut bytes = base.to_le_bytes();
	for (channel, value) in bytes.iter_mut().zip([c.r, c.g, c.b]) {
		*channel = (*channel as f32 * (1. - c.a) + value * 255. * c.a).round() as u8;
	}
	u32::from_le_bytes(bytes)
}
pub fn take() -> usize {
	REQUEST.swap(0, AcqRel)
}
pub fn select(page: usize) {
	if PAGE.swap(page, AcqRel) != page {
		let child = CHILD.load(Acquire) as HWND;
		if !child.is_null() {
			unsafe {
				InvalidateRect(child, std::ptr::null(), 0);
			}
		}
	}
}
pub fn hide() {
	let child = CHILD.load(Acquire) as HWND;
	if !child.is_null() {
		unsafe {
			ShowWindowAsync(child, SW_HIDE);
		}
	}
	select(0);
	REQUEST.store(0, Release);
}
fn hit(y: f32) -> usize {
	if !(36.0..156.0).contains(&y) {
		return 0;
	}
	let d = y - 36.;
	if d % 40. >= 36. { 0 } else { 1 + (d / 40.) as usize }
}
fn visible(row: f32, top: f32, height: f32) -> Option<(f32, f32)> {
	let start = (row - ROOM).max(top);
	let end = row.min(top + height);
	(end > start).then_some((start, end))
}
// Native navigation can leave Phoenix foreground throughout the click.
// Observe the original event without swallowing or replaying it.
pub const DISMISS: usize = 5;
unsafe extern "system" fn navigation(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, id: usize, _: usize) -> LRESULT {
	use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
	if matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_XBUTTONDOWN) && PAGE.swap(0, AcqRel) != 0 {
		REQUEST.store(DISMISS, Release);
		redraw();
	}
	unsafe {
		if msg == WM_NCDESTROY {
			RemoveWindowSubclass(hwnd, Some(navigation), id);
		}
		DefSubclassProc(hwnd, msg, w, l)
	}
}
pub fn place([x, row, width, _]: [f32; 4], [_, top, _, height]: [f32; 4]) {
	let parent = crate::cursor::main_window();
	unsafe {
		if parent.is_null() || GetWindowThreadProcessId(parent, null_mut()) != GetCurrentThreadId() {
			static ONCE: std::sync::Once = std::sync::Once::new();
			ONCE.call_once(|| crate::d3d::log_line("settings: different thread"));
			return;
		}
		let mut child = CHILD.load(Acquire) as HWND;
		let Some((start, end)) = visible(row, top, height) else {
			if !child.is_null() && IsWindowVisible(child) != 0 {
				ShowWindow(child, SW_HIDE);
			}
			return;
		};
		if child.is_null() {
			let class = windows_sys::w!("BDPhoenixSettingsRows");
			let wc = WNDCLASSW {
				lpfnWndProc: Some(proc),
				hInstance: module(),
				lpszClassName: class,
				hCursor: LoadCursorW(null_mut(), IDC_ARROW),
				..Default::default()
			};
			if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
				return;
			}
			child = CreateWindowExW(
				WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
				class,
				windows_sys::w!("BetterDiscord"),
				WS_POPUP | WS_CLIPSIBLINGS,
				0,
				0,
				0,
				0,
				parent,
				null_mut(),
				wc.hInstance,
				null_mut(),
			);
			if child.is_null() {
				return;
			}
			if windows_sys::Win32::UI::Shell::SetWindowSubclass(
				parent,
				Some(navigation),
				navigation as *const () as usize,
				0,
			) == 0
			{
				DestroyWindow(child);
				return;
			}
			SetLayeredWindowAttributes(child, 0, 255, LWA_ALPHA);

			CHILD.store(child as isize, Release);
		}
		let scale = GetDpiForWindow(parent) as f32 / 96.;
		let px = |v: f32| (scale * v).round() as i32;
		let offset = px(start) - px(row - ROOM);
		let old = SetWindowLongPtrW(child, GWLP_USERDATA, offset as isize);
		let mut r = RECT::default();
		GetWindowRect(child, &mut r);
		let mut point = POINT { x: r.left, y: r.top };
		ScreenToClient(parent, &mut point);
		let w = px(x + width) - px(x);
		let h = px(end) - px(start);
		let moved = point.x != px(x) || point.y != px(start);
		let hover_changed = moved && HOVER.swap(0, Relaxed) != 0;
		if old != offset as isize
			|| point.x != px(x)
			|| point.y != px(start)
			|| r.right - r.left != w
			|| r.bottom - r.top != h
			|| IsWindowVisible(child) == 0
		{
			let mut origin = POINT { x: px(x), y: px(start) };
			if ClientToScreen(parent, &mut origin) == 0 {
				return;
			}
			SetWindowPos(
				child,
				HWND_TOP,
				origin.x,
				origin.y,
				w,
				h,
				SWP_NOACTIVATE | SWP_SHOWWINDOW,
			);
			if hover_changed || old != offset as isize || r.right - r.left != w || r.bottom - r.top != h {
				InvalidateRect(child, std::ptr::null(), 0);
				UpdateWindow(child);
			}
		}
	}
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
	unsafe {
		const WM_MOUSELEAVE: u32 = 0x02a3;
		match msg {
			WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
				return SendMessageW(GetWindow(hwnd, GW_OWNER), msg, w, l);
			}
			WM_NCDESTROY => {
				CHILD.store(0, Release);
			}
			WM_ERASEBKGND => return 1,
			WM_PAINT => {
				paint(hwnd);
				return 0;
			}
			WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
				let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.;
				let y = ((l >> 16) as i16 as f32 + GetWindowLongPtrW(hwnd, GWLP_USERDATA) as f32) / scale;
				let row = hit(y);
				if msg == WM_MOUSEMOVE {
					if HOVER.swap(row, Relaxed) != row {
						InvalidateRect(hwnd, std::ptr::null(), 0);
					}
					let mut track = windows_sys::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT {
						cbSize: std::mem::size_of::<windows_sys::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT>()
							as u32,
						dwFlags: windows_sys::Win32::UI::Input::KeyboardAndMouse::TME_LEAVE,
						hwndTrack: hwnd,
						dwHoverTime: 0,
					};
					windows_sys::Win32::UI::Input::KeyboardAndMouse::TrackMouseEvent(&mut track);
				} else if msg == WM_LBUTTONUP {
					if row != 0 {
						select(row);
						REQUEST.store(row, Release);
					} else if (6.0..33.0).contains(&y) {
						let mut r = RECT::default();
						GetClientRect(hwnd, &mut r);
						if (l as i16 as f32) > r.right as f32 - 36. * scale {
							REQUEST.store(4, Release);
						}
					}
				}
				return 0;
			}
			WM_MOUSELEAVE => {
				HOVER.store(0, Relaxed);
				InvalidateRect(hwnd, std::ptr::null(), 0);
				return 0;
			}
			_ => {}
		}

		DefWindowProcW(hwnd, msg, w, l)
	}
}
unsafe fn paint(hwnd: HWND) {
	unsafe {
		let mut ps = PAINTSTRUCT::default();
		let dc = BeginPaint(hwnd, &mut ps);
		let mut rect = RECT::default();
		GetClientRect(hwnd, &mut rect);
		let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.;
		let px = |v: i32| (scale * v as f32).round() as i32;
		let offset = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as i32;
		use bd_css::{ElementState as State, PropertyId as P};
		let base = crate::style::node_style("sidebar-nav", 0)
			.map(|s| u32::from_le_bytes([s.rgb[0], s.rgb[1], s.rgb[2], 0]))
			.unwrap_or(0x1e1a1a);
		let side = crate::style::settings_css(&["user-settings-sidebar"], 0);
		let list = crate::style::settings_css(&["user-settings-sidebar", "user-settings-sidebar-scroller"], 0);
		let bg = color(
			list.as_ref(),
			P::BackgroundColor,
			color(side.as_ref(), P::BackgroundColor, base),
		);
		let brush = CreateSolidBrush(bg);
		FillRect(dc, &rect, brush);
		DeleteObject(brush);
		SetBkMode(dc, TRANSPARENT as i32);
		for (i, (label, icon)) in ROWS.iter().enumerate() {
			let top = px(if i == 0 { 6 } else { 36 + (i as i32 - 1) * 40 }) - offset;
			let bottom = top + px(if i == 0 { 27 } else { 36 });
			let active = i != 0 && PAGE.load(Relaxed) == i;
			let hot = i != 0 && HOVER.load(Relaxed) == i;
			let id = ["bd-heading", "us-bd-settings", "us-bd-custom-css", "us-bd-themes"][i];
			let state = if active { State::SELECTED } else { 0 } | if hot { State::HOVER } else { 0 };
			let css =
				crate::style::settings_css(&["user-settings-sidebar", "user-settings-sidebar-scroller", id], state);
			let fill = if css.as_ref().and_then(|v| v.get(P::BackgroundColor)).is_some() {
				color(css.as_ref(), P::BackgroundColor, bg)
			} else if active {
				0x261f1c
			} else if hot {
				0x251e1c
			} else {
				bg
			};
			if fill != bg {
				let brush = CreateSolidBrush(fill);
				let prev = SelectObject(dc, brush);
				let pen = SelectObject(dc, GetStockObject(NULL_PEN));
				RoundRect(dc, 0, top, rect.right, bottom, px(14), px(14));
				SelectObject(dc, prev);
				SelectObject(dc, pen);
				DeleteObject(brush);
			}
			SetTextColor(
				dc,
				color(css.as_ref(), P::Color, if active || hot { 0xfbfbfb } else { 0xafa7a5 }),
			);
			for (glyph, text) in [(false, *label), (true, *icon)] {
				let size = if glyph {
					16
				} else if i == 0 {
					12
				} else {
					15
				};
				let font = CreateFontW(
					-px(size),
					0,
					0,
					0,
					if i == 0 && !glyph { 600 } else { 400 },
					0,
					0,
					0,
					1,
					0,
					0,
					5,
					0,
					if glyph {
						windows_sys::w!("Segoe MDL2 Assets")
					} else {
						windows_sys::w!("Segoe UI")
					},
				);
				let prev = SelectObject(dc, font);
				let mut area = RECT {
					left: if glyph && i == 0 {
						rect.right - px(28)
					} else if glyph {
						px(10)
					} else if i == 0 {
						px(8)
					} else {
						px(36)
					},
					top,
					right: rect.right,
					bottom,
				};
				let text: Vec<_> = text.encode_utf16().collect();
				DrawTextW(
					dc,
					text.as_ptr(),
					text.len() as i32,
					&mut area,
					DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
				);
				SelectObject(dc, prev);
				DeleteObject(font);
			}
		}
		EndPaint(hwnd, &ps);
	}
}
#[test]
fn clipping_preserves_row_coordinates() {
	assert_eq!(visible(676., 169., 663.), Some((514., 676.)));
	assert_eq!(visible(950., 169., 663.), Some((788., 832.)));
	assert_eq!(visible(994., 169., 663.), None);
	assert_eq!(visible(200., 169., 663.), Some((169., 200.)));
	assert_eq!([35., 36., 72., 76., 116., 152.].map(hit), [0, 1, 0, 2, 3, 0]);
}
