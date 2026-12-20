//! A clipped GPUI surface owned by the Phoenix settings window.
use bd_ui::State;
use serde_json::{Value, json};
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panel {
	pub page: State<usize>,
	pub light: State<bool>,
	pub draft: State<String>,
	pub original: State<Option<String>>,

	pub content: State<String>,
	pub model: State<Value>,
	pub error: State<String>,
	pub narrow: State<bool>,
}
impl Panel {
	fn new() -> Self {
		Panel {
			page: State::new(0),
			light: State::new(false),
			draft: State::new(String::new()),
			original: State::new(None),

			content: State::new(String::new()),
			model: State::new(Value::Null),
			error: State::new(String::new()),
			narrow: State::new(false),
		}
	}
}
pub const PAGES: [(&str, &str); 3] = [("gear", "Settings"), ("pencil", "Custom CSS"), ("palette", "Themes")];
pub fn send(op: &str, file: &str) {
	println!("{}", json!({"op":op,"file":file}));
}
pub fn save_css(panel: Panel) {
	println!(
		"{}",
		json!({"op":"save-css","css":panel.draft.get(),"previous":panel.original.get()})
	);
}
pub fn all(on: bool) {
	println!("{}", json!({"op":"all","on":on}));
}
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
	pub file: String,
	pub name: String,
	pub info: String,
	pub description: String,
	pub on: bool,
}
pub fn themes(m: Value, query: String, desc: bool, sort: bool) -> Vec<Theme> {
	let mut rows: Vec<_> = m["themes"]
		.as_array()
		.into_iter()
		.flatten()
		.map(|t| {
			let field = |key: &str| t[key].as_str().unwrap_or("").to_string();
			let info = [field("version"), field("author")]
				.into_iter()
				.filter(|v| !v.is_empty())
				.collect::<Vec<_>>()
				.join(" by ");
			Theme {
				file: field("file"),
				name: field("name"),
				description: field("description"),
				info,
				on: t["enabled"] == true,
			}
		})
		.filter(|t| {
			format!("{} {} {}", t.name, t.info, t.description)
				.to_lowercase()
				.contains(&query.trim().to_lowercase())
		})
		.collect();
	rows.sort_by_key(|t| (sort && !t.on, t.name.to_lowercase()));
	if desc {
		rows.reverse()
	}
	rows
}

#[cfg(windows)]
unsafe extern "system" fn sidebar_proc(
	hwnd: windows_sys::Win32::Foundation::HWND,
	msg: u32,
	w: usize,
	l: isize,
	id: usize,
	_: usize,
) -> isize {
	use windows_sys::Win32::{
		Graphics::Gdi::*,
		UI::{Shell::*, WindowsAndMessaging::*},
	};
	unsafe {
		let place = WM_APP + 0x3bd;
		if msg == place || msg == place + 1 {
			// Only the latest clip and position matter. Never replay a backlog of
			// intermediate positions over the already-scrolled native list.
			let (mut w, mut l) = (w, l);
			let mut next = MSG::default();
			while PeekMessageW(&mut next, hwnd, place, place, PM_REMOVE) != 0 {
				if msg != place {
					continue;
				}
				w = next.wParam;
				l = next.lParam;
			}

			if l == 0 {
				ShowWindow(hwnd, SW_HIDE);
				return 1;
			}
			let part = |shift: u32| ((l as u64 >> shift) & 0xffff) as i32;
			// A plain scroll changes only the origin. Rebuilding the window
			// region on every tick also causes Windows to recompute the frame.
			thread_local! {static CLIP:std::cell::Cell<Option<(isize,i32,i32,i32)>>=const{std::cell::Cell::new(None)};}
			let clip = (hwnd as isize, part(32), part(0), part(48));
			if CLIP.get() != Some(clip) {
				let region = CreateRectRgn(0, clip.1, clip.2, clip.3);
				if region.is_null() {
					return 0;
				}
				if SetWindowRgn(hwnd, region, 0) == 0 {
					DeleteObject(region);
					return 0;
				}
				CLIP.set(Some(clip));
			}
			return SetWindowPos(
				hwnd,
				HWND_TOP,
				w as i32,
				(w >> 32) as i32,
				part(0),
				part(16),
				SWP_NOACTIVATE | SWP_NOZORDER | if cfg!(test) { 0 } else { SWP_SHOWWINDOW },
			) as isize;
		}
		if matches!(msg, WM_MOUSEWHEEL | WM_MOUSEHWHEEL) {
			let owner = GetWindow(hwnd, GW_OWNER);
			if !owner.is_null() {
				PostMessageW(owner, msg, w, l);
			}
			return 0;
		}
		if msg == WM_NCDESTROY {
			RemoveWindowSubclass(hwnd, Some(sidebar_proc), id);
		}
		DefSubclassProc(hwnd, msg, w, l)
	}
}
#[cfg(windows)]
pub fn run() {
	use bd_ui_gpui::{
		Host,
		gpui::{AppContext, Focusable, WindowOptions},
		gpui_platform,
	};
	use raw_window_handle::{HasWindowHandle, RawWindowHandle};
	use std::{io::BufRead, time::Duration};
	use windows_sys::Win32::{Foundation::HWND, Graphics::Gdi::*, UI::WindowsAndMessaging::*};
	let (tx, rx) = std::sync::mpsc::channel();
	std::thread::spawn(move || {
		for line in std::io::stdin().lock().lines().map_while(Result::ok) {
			if let Ok(v) = serde_json::from_str::<Value>(&line)
				&& tx.send(v).is_err()
			{
				break;
			}
		}
	});
	gpui_platform::application().run(move |cx| {
		let panel = Panel::new();
		let mut native = 0isize;
		let opts = || WindowOptions {
			window_background: bd_ui_gpui::gpui::WindowBackgroundAppearance::Transparent,
			titlebar: None,
			show: false,
			focus: false,
			is_resizable: false,
			is_minimizable: false,
			is_movable: false,
			..Default::default()
		};
		let handle = cx
			.open_window(opts(), |window, cx| {
				let RawWindowHandle::Win32(raw) = window.window_handle().unwrap().as_raw() else {
					unreachable!()
				};
				native = raw.hwnd.get();
				let root = bd_ui::El::component::<crate::ui::PhoenixSettings>(
					crate::ui::PhoenixSettings::props().panel(panel).build(),
				);
				let view = cx.new(|cx| Host::new(root, &[], window, cx));
				window.focus(&view.read(cx).focus_handle(cx), cx);
				view
			})
			.expect("settings surface");
		let mut side = 0isize;
		let sidebar = cx
			.open_window(opts(), |window, cx| {
				let RawWindowHandle::Win32(raw) = window.window_handle().unwrap().as_raw() else {
					unreachable!()
				};
				side = raw.hwnd.get();
				let root = bd_ui::El::component::<crate::ui::PhoenixSidebar>(
					crate::ui::PhoenixSidebar::props().panel(panel).build(),
				);
				cx.new(|cx| Host::new(root, &[], window, cx))
			})
			.expect("settings rows");
		unsafe {
			let rows = side as HWND;
			SetWindowLongPtrW(rows, GWL_STYLE, (WS_POPUP | WS_CLIPSIBLINGS) as isize);
			SetWindowLongPtrW(
				rows,
				GWL_EXSTYLE,
				((GetWindowLongPtrW(rows, GWL_EXSTYLE) as u32 & !WS_EX_APPWINDOW) | WS_EX_TOOLWINDOW) as isize,
			);
			windows_sys::Win32::UI::Shell::SetWindowSubclass(rows, Some(sidebar_proc), 1, 0);
		}
		let hwnd = native as HWND;
		unsafe {
			SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_CLIPSIBLINGS) as isize);
			SetWindowLongPtrW(
				hwnd,
				GWL_EXSTYLE,
				((GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & !WS_EX_APPWINDOW) | WS_EX_TOOLWINDOW) as isize,
			);
		}
		cx.spawn(async move |cx| {
			let mut pos = Value::Null;
			let mut linked = false;
			let mut inspector: Option<bd_ui_gpui::gpui::WindowHandle<Host>> = None;
			let mut last = (Value::Null, 0usize);

			loop {
				cx.background_executor()
					.timer(Duration::from_millis(if pos.is_null() { 120 } else { 8 }))
					.await;
				let mut changed = false;

				let mut sheets = None;
				loop {
					match rx.try_recv() {
						Ok(msg) => {
							if let Some(owner) = msg["owner"].as_u64().filter(|o| *o != 0)
								&& !linked
							{
								unsafe {
									SetWindowLongPtrW(side as HWND, GWLP_HWNDPARENT, owner as isize);
								}
								let console =
									unsafe { !windows_sys::Win32::System::Console::GetConsoleWindow().is_null() };
								println!("{}", json!({"sidebar":side,"console":console,"sync":true}));
								linked = true;
							}
							if let Some(path) = msg["inspect"].as_str() {
								let path = std::path::PathBuf::from(path);
								cx.update(|cx| {
									if let Some(window) = inspector
										&& window.update(cx, |_, window, _| window.activate_window()).is_ok()
									{
										return;
									}
									match bd_ui_gpui::open_host(cx, crate::inspector_options(), true, move || {
										crate::inspector_root(path)
									}) {
										Ok(window) => {
											inspector = Some(window);
											cx.activate(true);
										}
										Err(err) => panel.error.set(err.to_string()),
									}
								});
							}
							if let Some(page @ 0..=3) = msg["page"].as_u64() {
								panel.page.set(page as usize);
							}
							if let Some(v) = msg.get("sheets") {
								panel.light.set(msg["light"].as_bool().unwrap_or(false));
								sheets = Some(v.clone());
							}
							if let Some(v) = msg.get("position") {
								pos = v.clone();
							}
							if let Some(m) = msg.get("model") {
								panel.model.set(m.clone());
							}
							if let Some(css) = msg["css"].as_str() {
								panel.original.set(Some(css.to_string()));
								panel.draft.set(css.to_string());
								panel.error.set(String::new());
							}
							if let Some(e) = msg["error"].as_str() {
								panel.error.set(e.to_string());
							}
							changed = true
						}
						Err(std::sync::mpsc::TryRecvError::Empty) => break,
						Err(_) => {
							cx.update(|cx| cx.quit());
							return;
						}
					}
				}
				if let Some(sheets) = sheets {
					cx.update(|cx| {
						for target in [&handle, &sidebar] {
							let _ = target.update(cx, |host, _, cx| {
								use bd_css::{MediaContext, Origin, media::Platform};
								let mut ui = host.ui();
								ui.set_media(MediaContext {
									platform: Platform::Windows,
									resolution: 1.,
									..Default::default()
								});
								for (i, origin) in [Origin::Compat, Origin::Theme, Origin::Custom, Origin::Inspector]
									.into_iter()
									.enumerate()
								{
									ui.set_stylesheet_at(
										origin,
										"phoenix-settings",
										sheets[i].as_str().unwrap_or_default(),
									);
								}
								cx.notify();
							});
						}
					});
				}
				let hwnd = native as HWND;
				let owner = pos["owner"].as_u64().unwrap_or_default() as HWND;
				let active = unsafe { GetForegroundWindow() };
				if pos.is_null() {
					panel.page.set(0);
				}
				let page = panel.page.get();
				let activate = page != 0 && page != last.1;
				if page == 2 && last.1 != 2 && panel.original.get().is_none() {
					send("read-css", "");
				}
				if activate || last.0 != pos || last.1 != page {
					last = (pos.clone(), page);
					cx.update(|cx| {
						let _ = sidebar.update(cx, |_, _, cx| cx.notify());
					});
					if pos.is_null() || page == 0 {
						unsafe { ShowWindow(hwnd, SW_HIDE) };
						continue;
					}
					let num = |key: &str, i: usize| pos[key][i].as_f64().unwrap_or_default() as f32;
					let scale = pos["scale"].as_f64().unwrap_or(1.) as f32;
					let px = |n: f32| (scale * n).round() as i32;
					let x = num("body", 0);
					let y = num("body", 1);

					let w = num("body", 2);
					let h = num("body", 3);
					panel.content.set(format!("left:0px;top:0px;width:{w}px;height:{h}px;"));
					panel.narrow.set(w < 700.);
					unsafe {
						if GetWindow(hwnd, GW_OWNER) != owner {
							SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner as isize);
						}
						let region = CreateRectRgn(0, 0, px(w), px(h));
						let close = CreateRectRgn(
							px(num("close", 0) - x - 6.),
							0,
							px(w),
							px(pos["header"].as_f64().unwrap_or(48.) as f32),
						);
						CombineRgn(region, region, close, RGN_DIFF);
						DeleteObject(close);
						if SetWindowRgn(hwnd, region, 1) == 0 {
							DeleteObject(region);
						}
						SetWindowPos(
							hwnd,
							HWND_TOP,
							num("origin", 0) as i32 + px(x),
							num("origin", 1) as i32 + px(y),
							px(w),
							px(h),
							SWP_NOACTIVATE | SWP_SHOWWINDOW,
						);
					}
					if activate && (active == owner || active == side as HWND) {
						unsafe {
							SetForegroundWindow(hwnd);
						}
					}
					changed = true;
				}
				if changed {
					cx.update(|cx| {
						let _ = handle.update(cx, |_, _, cx| cx.notify());
					});
				}
			}
		})
		.detach();
	});
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::ui::{PhoenixSettings, PhoenixSidebar};
	use bd_css::{
		Origin, PropertyId, Value as CssValue,
		values::{Color, Rgba},
	};
	use bd_ui::{El, Font, TextMeasure, Ui};
	/// Runs the actual DirectX-backed GPUI windows without taking focus.
	#[cfg(windows)]
	#[test]
	#[ignore = "requires an interactive Windows session with DirectX"]
	fn inspector_lifetime_is_independent_of_settings() {
		use bd_ui_gpui::{Options, gpui_platform, open_host};
		use std::sync::{
			Arc,
			atomic::{AtomicBool, Ordering},
		};
		let completed = Arc::new(AtomicBool::new(false));
		let done = completed.clone();
		gpui_platform::application().run(move |cx| {
			let panel = Panel::new();
			let page = open_host(cx, Options::default(), false, move || {
				El::component::<PhoenixSettings>(PhoenixSettings::props().panel(panel).build())
			})
			.unwrap();
			let side = open_host(cx, Options::default(), false, move || {
				El::component::<PhoenixSidebar>(PhoenixSidebar::props().panel(panel).build())
			})
			.unwrap();
			side.update(cx, |_, window, _| {
				use raw_window_handle::{HasWindowHandle, RawWindowHandle};
				use windows_sys::Win32::{
					Foundation::*,
					Graphics::Gdi::*,
					UI::{Shell::*, WindowsAndMessaging::*},
				};
				let RawWindowHandle::Win32(raw) = window.window_handle().unwrap().as_raw() else {
					unreachable!()
				};
				let hwnd = raw.hwnd.get() as HWND;
				unsafe {
					SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_CLIPSIBLINGS) as isize);
					assert_ne!(SetWindowSubclass(hwnd, Some(sidebar_proc), 1, 0), 0);
					let region = CreateRectRgn(0, 0, 0, 0);
					for row in (650..=1030).step_by(5).chain((650..=1030).rev().step_by(5)) {
						let top = row - 162;
						let end = (832 - top).clamp(0, 162);
						let xy = 57usize | ((top as usize) << 32);
						let size = if end == 0 {
							0
						} else {
							220isize | (162 << 16) | ((end as isize) << 48)
						};
						assert_eq!(SendMessageW(hwnd, WM_APP + 0x3be, xy, size), 1);
						assert_eq!(IsWindowVisible(hwnd), 0);
						if end == 0 {
							continue;
						}
						let mut bounds = RECT::default();
						assert_ne!(GetWindowRect(hwnd, &mut bounds), 0);
						assert_eq!((bounds.left, bounds.top, bounds.bottom), (57, top, row));
						assert_ne!(GetWindowRgn(hwnd, region), 0);
						let mut clip = RECT::default();
						GetRgnBox(region, &mut clip);
						assert_eq!(clip.bottom, end);
					}
					DeleteObject(region);
				}
			})
			.unwrap();
			for _ in 0..2 {
				let discovery = std::env::temp_dir().join("bd-test-no-discovery").join("inspector.json");
				let inspector = open_host(cx, crate::inspector_options(), false, move || {
					crate::inspector_root(discovery)
				})
				.unwrap();
				assert_eq!(cx.windows().len(), 3);
				inspector.update(cx, |_, window, _| window.remove_window()).unwrap();
				assert!(inspector.update(cx, |_, _, _| ()).is_err());
				assert_eq!(cx.windows().len(), 2);
				for host in [page, side] {
					host.update(cx, |_, _, cx| cx.notify()).unwrap();
				}
			}
			done.store(true, Ordering::Release);
			cx.quit();
		});
		assert!(completed.load(Ordering::Acquire));
	}
	struct Mono;
	impl TextMeasure for Mono {
		fn measure(&self, text: &str, font: &Font, _: Option<f32>) -> (f32, f32) {
			(text.len() as f32 * font.size * 0.5, font.line_height)
		}
	}
	fn settle(ui: &mut Ui) {
		for _ in 0..3 {
			ui.update();
			ui.frame(&Mono);
		}
	}
	fn background(ui: &Ui, sel: &str) -> Rgba {
		let id = ui.query(sel).unwrap()[0];
		let Some(CssValue::Color(Color::Rgba(c))) = ui.computed(id).unwrap().get(PropertyId::BackgroundColor) else {
			panic!("missing background {sel}")
		};
		*c
	}
	#[test]
	fn sidebar_navigation_and_live_palette() {
		let panel = Panel::new();
		panel.content.set("width:1100px;height:780px;".into());
		panel
			.model
			.set(json!({"themes":[{"name":"Sample","file":"a.theme.css","enabled":true}]}));
		let mut side = Ui::new(El::component::<PhoenixSidebar>(
			PhoenixSidebar::props().panel(panel).build(),
		));
		let mut body = Ui::new(El::component::<PhoenixSettings>(
			PhoenixSettings::props().panel(panel).build(),
		));
		side.set_viewport(220., 162.);
		body.set_viewport(1100., 780.);
		for ui in [&mut side, &mut body] {
			ui.set_stylesheet_at(Origin::Compat,"settings",".theme-dark{--bd-bg:rgba(18,33,57,1);--bd-card:rgba(11,22,42,1);--bd-accent:rgba(39,128,230,1);--bd-selected:rgba(18,33,57,1);}");
			settle(ui);
		}
		for (index, id) in ["#us-bd-settings", "#us-bd-custom-css", "#us-bd-themes"]
			.iter()
			.enumerate()
		{
			let r = side.rect(side.query(id).unwrap()[0]).unwrap();
			let (x, y) = (r.x + 72., r.y + r.h / 2.);
			assert!(y < 162.);
			side.pointer_down(x, y);
			side.pointer_up(x, y);
			settle(&mut side);
			settle(&mut body);
			assert_eq!(panel.page.get(), index + 1);
			assert_eq!(
				body.text(body.query("#bd-settings-header").unwrap()[0])
					.contains(PAGES[index].1),
				true
			);
			assert_eq!(background(&side, id), Rgba::from_u8(18, 33, 57, 1.0));
		}
		assert_eq!(
			background(&body, "#user-settings-content"),
			Rgba::from_u8(18, 33, 57, 1.0)
		);
		assert_eq!(background(&body, ".card"), Rgba::from_u8(11, 22, 42, 1.0));
		for (origin, css, r) in [
			(Origin::Theme, ".bd-settings{--bd-card:#aa162a}", 170),
			(Origin::Custom, ".bd-settings{--bd-card:#bb162a}", 187),
			(Origin::Inspector, ".bd-settings{--bd-card:#cc162a}", 204),
			(Origin::Inspector, "", 187),
		] {
			body.set_stylesheet_at(origin, "settings", css);
			settle(&mut body);
			assert_eq!(background(&body, ".card"), Rgba::from_u8(r, 22, 42, 1.0));
		}
		panel.light.set(true);
		for ui in [&mut side, &mut body] {
			ui.set_stylesheet_at(
				Origin::Compat,
				"settings",
				".theme-light{--bd-bg:#ffffff;--bd-selected:#eeeeee;}",
			);
			settle(ui);
			assert_eq!(ui.query(".theme-light").unwrap().len(), 1);
			assert!(ui.query(".theme-dark").unwrap().is_empty());
		}
		assert_eq!(
			background(&body, "#user-settings-content"),
			Rgba::from_u8(255, 255, 255, 1.)
		);
		panel.page.set(0);
		settle(&mut body);
		assert!(body.query("#user-settings-content").unwrap().is_empty());
	}
}
