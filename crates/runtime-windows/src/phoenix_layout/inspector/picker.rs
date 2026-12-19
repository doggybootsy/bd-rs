//! A temporary message filter on the Phoenix UI thread only. No IPC on the UI thread.
use super::*;
use devtools_protocol::ServerMsg;
use std::sync::{Arc, atomic::AtomicIsize};
use windows_sys::Win32::{
	System::Threading::GetCurrentProcessId,
	UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};
static TARGET: AtomicIsize = AtomicIsize::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);
static SCROLLED: AtomicBool = AtomicBool::new(false);
static DOWN: AtomicBool = AtomicBool::new(false);
static CLICK: AtomicU64 = AtomicU64::new(0);

fn contains([x, y, w, h]: [f32; 4], [a, b]: [f32; 2]) -> bool {
	x <= a && a < x + w && y <= b && b < y + h
}
fn select(records: &BTreeMap<u64, Record>, point: [f32; 2]) -> Option<Value> {
	let (&id, r) = records
		.iter()
		.filter(|(_, r)| {
			r.hit
				.is_some_and(|h| contains(h.bounds, point) && contains(h.mask, point))
		})
		.min_by(|(_, a), (_, b)| {
			let area = |r: &Record| r.hit.map(|h| h.bounds[2] * h.bounds[3]).unwrap_or(f32::INFINITY);
			area(a)
				.total_cmp(&area(b))
				.then_with(|| b.path.len().cmp(&a.path.len()))
		})?;
	let path: Vec<_> = (0..=r.path.len()).map(|i| path_key(r.window, &r.path[..i])).collect();
	let label = r.path.last()?.name.as_deref().filter(|n| {
		n.chars()
			.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
	});
	Some(json!({"id":id,"role":"div","label":label,"frame":r.hit?.bounds,"path":path}))
}
pub(super) fn at(point: [f32; 2]) -> Option<Value> {
	let r = RECORDS.lock().ok()?;
	select(&r, point)
}
pub(super) fn stop() {
	TARGET.store(0, Ordering::Release);
}
unsafe extern "system" fn filter(code: i32, w: usize, l: isize) -> isize {
	let target = TARGET.load(Ordering::Acquire);
	if target != 0 && code >= 0 && w == PM_REMOVE as usize && l != 0 {
		let msg = unsafe { &mut *(l as *mut MSG) };
		if msg.hwnd as isize == target {
			match msg.message {
				WM_MOUSEWHEEL | WM_MOUSEHWHEEL => SCROLLED.store(true, Ordering::Release),
				WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
					DOWN.store(true, Ordering::Release);
					msg.message = WM_NULL;
				}
				WM_LBUTTONUP | WM_NCLBUTTONUP if DOWN.swap(false, Ordering::AcqRel) => {
					let mut pt = msg.pt;
					if unsafe { windows_sys::Win32::Graphics::Gdi::ScreenToClient(msg.hwnd, &mut pt) } != 0 {
						CLICK.store(
							(1 << 32) | (pt.x as u16 as u64) | ((pt.y as u16 as u64) << 16),
							Ordering::Release,
						);
					}
					msg.message = WM_NULL;
				}
				WM_KEYDOWN if msg.wParam == 27 => {
					stop();
					msg.message = WM_NULL;
				}
				_ => {}
			}
		}
	}
	unsafe { CallNextHookEx(std::ptr::null_mut(), code, w, l) }
}
pub(super) fn start(writer: &server::Writer) -> Result<Value, String> {
	if BUSY.swap(true, Ordering::AcqRel) {
		return Err("already picking".into());
	}
	let writer = Arc::downgrade(writer);
	let hwnd = crate::cursor::main_window();
	let mut pid = 0;
	let tid = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
	if tid == 0 || pid != unsafe { GetCurrentProcessId() } {
		BUSY.store(false, Ordering::Release);
		return Err("no Phoenix window".into());
	}
	let target = hwnd as isize;
	DOWN.store(false, Ordering::Release);
	CLICK.store(0, Ordering::Release);
	TARGET.store(target, Ordering::Release);
	std::thread::spawn(move || {
		let hwnd = target as windows_sys::Win32::Foundation::HWND;
		let hook = unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(filter), std::ptr::null_mut(), tid) };
		let send = |event: &str, data: Value| {
			writer.upgrade().is_some_and(|w| {
				server::send(
					&w,
					&ServerMsg::Event {
						event: event.into(),
						data,
					},
				)
				.is_ok()
			})
		};
		let mut picked = None;
		if !hook.is_null() {
			let start = Instant::now();
			let mut last = None;
			let _ = snapshot();
			while TARGET.load(Ordering::Acquire) != 0
				&& writer.strong_count() > 0
				&& start.elapsed() < Duration::from_secs(30)
			{
				let pos = CLICK.swap(0, Ordering::AcqRel);
				if pos != 0 {
					let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.;
					let point = [pos as i16 as f32 / scale, (pos >> 16) as i16 as f32 / scale];
					let _ = snapshot();
					picked = at(point);
					break;
				}
				if SCROLLED.swap(false, Ordering::AcqRel) {
					std::thread::sleep(Duration::from_millis(100));
					let _ = snapshot();
				}
				let mut pt = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
				let hover = if unsafe { GetCursorPos(&mut pt) != 0 && WindowFromPoint(pt) == hwnd } {
					crate::cursor::logical().and_then(at)
				} else {
					None
				};
				if last != hover {
					if !send("pick.hover", hover.clone().unwrap_or(Value::Null)) {
						break;
					}
					last = hover;
				}
				std::thread::sleep(Duration::from_millis(32));
			}
			unsafe { UnhookWindowsHookEx(hook) };
		}
		stop();
		BUSY.store(false, Ordering::Release);
		if let Some(data) = picked {
			send("pick.done", data);
		} else {
			send("pick.cancelled", Value::Null);
		}
	});
	Ok(Value::Null)
}

#[test]
fn respects_clipping_and_prefers_inner_target() {
	let mut records = BTreeMap::new();
	for (id, bounds, mask) in [
		(1, [0., 0., 40., 40.], [0., 0., 40., 40.]),
		(2, [8., 8., 20., 20.], [10., 10., 10., 10.]),
	] {
		records.insert(
			id,
			Record {
				window: 1,
				path: vec![Scope::named("control")],
				style: vec![],
				hit: Some(Hit { bounds, mask }),
			},
		);
	}
	assert_eq!(select(&records, [10., 10.]).unwrap()["id"], 2);
	assert_eq!(select(&records, [20., 10.]).unwrap()["id"], 1);
	assert!(select(&records, [40., 5.]).is_none());
}
