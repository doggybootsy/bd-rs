//! A clipped GPUI surface owned by the Phoenix settings window.
use bd_ui::State;
use serde_json::{Value, json};
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panel {
	pub page: State<usize>,
	pub draft: State<String>,
	pub original: State<Option<String>>,

	pub content: State<String>,
	pub model: State<Value>,
	pub error: State<String>,
	pub narrow: State<bool>,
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
		let panel = Panel {
			page: State::new(0),
			draft: State::new(String::new()),
			original: State::new(None),

			content: State::new(String::new()),
			model: State::new(Value::Null),
			error: State::new(String::new()),
			narrow: State::new(false),
		};
		let mut native = 0isize;
		let opts = WindowOptions {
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
			.open_window(opts, |window, cx| {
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
			let mut last = (Value::Null, 0usize);

			loop {
				cx.background_executor()
					.timer(Duration::from_millis(if pos.is_null() { 120 } else { 8 }))
					.await;
				let mut changed = false;
				let mut activate = false;
				let mut sheets = None;
				loop {
					match rx.try_recv() {
						Ok(msg) => {
							if let Some(page @ 0..=3) = msg["page"].as_u64() {
								panel.page.set(page as usize);

								activate = page != 0;
							}
							if let Some(v) = msg.get("sheets") {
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
						let _ = handle.update(cx, |host, _, cx| {
							use bd_css::{MediaContext, Origin, media::Platform};
							let mut ui = host.ui();
							ui.set_media(MediaContext {
								platform: Platform::Windows,
								resolution: 1.,
								..Default::default()
							});
							for (i, origin) in [Origin::Theme, Origin::Custom, Origin::Inspector]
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
					});
				}
				let hwnd = native as HWND;
				let owner = pos["owner"].as_u64().unwrap_or_default() as HWND;
				let active = unsafe { GetForegroundWindow() };
				if pos.is_null() {
					panel.page.set(0);
				}
				let page = panel.page.get();
				if page == 2 && last.1 != 2 && panel.original.get().is_none() {
					send("read-css", "");
				}
				if activate || last.0 != pos || last.1 != page {
					last = (pos.clone(), page);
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
					if activate && active == owner {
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
