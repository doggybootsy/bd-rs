//! An input-transparent frame drawn by BD around the foreground Phoenix window.
use crate::process::Session;
use anyhow::{Context, Result, bail, ensure};
use bd_css::owned::{NodeData, OwnedTree};
use bd_css::values::{Color, Length};
use bd_css::{Origin, PropertyId as P, StyleEngine, Value};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_INVALID_WINDOW_HANDLE, GetLastError, HINSTANCE, HWND, RECT};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetThreadDpiAwarenessContext};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

struct Border {
	px: f32,
	color: u32,
	alpha: u8,
}

impl Border {
	fn from_css(css: &str) -> Result<Self> {
		let mut engine = StyleEngine::new();
		engine.add_sheet(Origin::Theme, "frame", css);
		let mut tree = OwnedTree::default();
		let mut node = NodeData::new("window");
		node.id = Some("bd-window-frame".into());
		let root = tree.add(None, node);
		let style = engine.compute(tree.node(root), None);
		for [width, color, line] in [
			[P::BorderRightWidth, P::BorderRightColor, P::BorderRightStyle],
			[P::BorderBottomWidth, P::BorderBottomColor, P::BorderBottomStyle],
			[P::BorderLeftWidth, P::BorderLeftColor, P::BorderLeftStyle],
		] {
			ensure!(
				style.get(width) == style.get(P::BorderTopWidth)
					&& style.get(color) == style.get(P::BorderTopColor)
					&& style.get(line) == style.get(P::BorderTopStyle),
				"the window frame needs a uniform border on all four sides"
			);
		}
		let (Some(Value::Length(Length::Px(px))), Some(Value::Color(Color::Rgba(color))), Some(Value::Keyword("solid"))) =
			(style.get(P::BorderTopWidth), style.get(P::BorderTopColor), style.get(P::BorderTopStyle))
		else {
			bail!("the stylesheet needs a solid border on #bd-window-frame, for example: border: 4px solid #7b8cff");
		};
		let channel = |n: f32| (n * 255.0).round() as u8;
		let alpha = channel(color.a);
		ensure!(
			px.is_finite() && *px > 0.0 && alpha > 0,
			"the frame border must have visible width and color"
		);
		Ok(Self {
			px: *px,
			color: u32::from_le_bytes([channel(color.r), channel(color.g), channel(color.b), 0]),
			alpha,
		})
	}
}

const CLASS: *const u16 = w!("BetterDiscordFrameTheme");
struct Outline {
	sides: Vec<HWND>,
	instance: HINSTANCE,
	last: Option<(i32, i32, i32, i32, i32)>,
}

impl Outline {
	fn new(border: &Border) -> Result<Self> {
		unsafe {
			let instance = GetModuleHandleW(null());
			let brush = CreateSolidBrush(border.color);
			ensure!(!brush.is_null(), "could not create the theme brush");
			let class = WNDCLASSW {
				lpfnWndProc: Some(DefWindowProcW),
				hInstance: instance,
				hbrBackground: brush,
				lpszClassName: CLASS,
				..Default::default()
			};
			if RegisterClassW(&class) == 0 {
				let err = std::io::Error::last_os_error();
				DeleteObject(brush);
				return Err(err).context("registering the BD frame window");
			}
			// UnregisterClassW releases the class background brush.
			let mut outline = Self {
				sides: Vec::with_capacity(4),
				instance,
				last: None,
			};
			for _ in 0..4 {
				let hwnd = CreateWindowExW(
					WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT,
					CLASS,
					w!("BetterDiscord theme frame"),
					WS_POPUP,
					0,
					0,
					0,
					0,
					null_mut(),
					null_mut(),
					instance,
					null(),
				);
				if hwnd.is_null() {
					return Err(std::io::Error::last_os_error()).context("creating the BD frame window");
				}
				outline.sides.push(hwnd);
				if SetLayeredWindowAttributes(hwnd, 0, border.alpha, LWA_ALPHA) == 0 {
					return Err(std::io::Error::last_os_error()).context("setting the frame opacity");
				}
			}
			Ok(outline)
		}
	}

	fn update(&mut self, pid: u32, px: f32) -> Result<()> {
		unsafe {
			let target = GetForegroundWindow();
			let mut owner = 0;
			GetWindowThreadProcessId(target, &mut owner);
			let mut rect = RECT::default();
			let mut visible = owner == pid && IsIconic(target) == 0 && IsWindowVisible(target) != 0;
			if visible
				&& DwmGetWindowAttribute(
					target,
					DWMWA_EXTENDED_FRAME_BOUNDS as u32,
					(&raw mut rect).cast(),
					size_of::<RECT>() as u32,
				) < 0
			{
				visible = GetWindowRect(target, &mut rect) != 0;
			}
			let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
			if !visible || width < 3 || height < 3 {
				if self.last.take().is_some() {
					for &side in &self.sides {
						ShowWindow(side, SW_HIDE);
					}
				}
				return Ok(());
			}
			let dpi = GetDpiForWindow(target);
			let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
			let edge = ((px * scale).round() as i32).clamp(1, (width.min(height) - 1) / 2);
			let bounds = (rect.left, rect.top, width, height, edge);
			let above = GetWindow(target, GW_HWNDPREV);
			let positioned = self.sides.contains(&above);
			if self.last == Some(bounds) && positioned {
				return Ok(());
			}
			let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | if positioned { SWP_NOZORDER } else { 0 };
			// The four windows occupy only the border. The entire interior stays uncovered.
			let sides = [
				(rect.left, rect.top, width, edge),
				(rect.left, rect.bottom - edge, width, edge),
				(rect.left, rect.top + edge, edge, height - 2 * edge),
				(rect.right - edge, rect.top + edge, edge, height - 2 * edge),
			];
			for (&hwnd, (x, y, w, h)) in self.sides.iter().zip(sides) {
				if SetWindowPos(hwnd, above, x, y, w, h, flags) == 0 {
					let err = std::io::Error::last_os_error();
					// A neighboring window may disappear between the z-order query and the move.
					if err.raw_os_error() == Some(ERROR_INVALID_WINDOW_HANDLE as i32) {
						return Ok(());
					}
					return Err(err).context("positioning the frame outline");
				}
			}
			self.last = Some(bounds);
			Ok(())
		}
	}
}

impl Drop for Outline {
	fn drop(&mut self) {
		unsafe {
			for &side in &self.sides {
				DestroyWindow(side);
			}
			UnregisterClassW(CLASS, self.instance);
		}
	}
}

pub fn run(path: &Path, pid: Option<u32>) -> Result<()> {
	let css = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
	let border = Border::from_css(&css)?;
	let session = Session::running(pid)?;
	// A second frame on the same window would compete for its position in the z-order.
	let name: Vec<u16> = format!("Local\\BetterDiscordFrame-{}\0", session.pid).encode_utf16().collect();
	let _single_frame = unsafe {
		let mutex = CreateMutexW(null(), 0, name.as_ptr());
		let status = GetLastError();
		if mutex.is_null() {
			return Err(std::io::Error::from_raw_os_error(status as i32)).context("opening the frame session");
		}
		let handle = OwnedHandle::from_raw_handle(mutex);
		ensure!(status != ERROR_ALREADY_EXISTS, "a frame theme is already running for this Phoenix window");
		handle
	};
	unsafe {
		SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
	}
	let mut outline = Outline::new(&border)?;
	eprintln!(
		"Frame theme: {}. Click your Phoenix window to see the outline. Press Ctrl+C here to turn it off.",
		path.display()
	);
	loop {
		unsafe {
			let mut msg = MSG::default();
			while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
				TranslateMessage(&msg);
				DispatchMessageW(&msg);
			}
		}
		outline.update(session.pid, border.px)?;
		if session.wait(32)?.is_some() {
			return Ok(());
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn nocturne_supplies_the_windows_frame() {
		let border = Border::from_css(include_str!("../../../themes/nocturne.theme.css")).unwrap();
		assert_eq!((border.px, border.color, border.alpha), (4.0, 0xff8c7b, 255));
		assert!(Border::from_css("#chat { border: 4px solid red; }").is_err());
		assert!(Border::from_css("#bd-window-frame { border: 0 solid transparent; }").is_err());
	}
}
