//! Read the accessibility ancestry of one point in the selected Phoenix window.
use crate::process::{Session, visible_windows};
use anyhow::{Context, Result, bail, ensure};
use std::time::Duration;
use windows::Win32::Foundation::{E_NOTIMPL, POINT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Accessibility::{CUIAutomation8, IUIAutomation2};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetPhysicalCursorPos, GetWindowThreadProcessId, WindowFromPhysicalPoint};

struct Apartment;
impl Drop for Apartment {
	fn drop(&mut self) {
		unsafe { CoUninitialize() };
	}
}

pub fn pick(pid: Option<u32>) -> Result<()> {
	let session = Session::running(pid)?;
	unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }.context("initializing UI Automation")?;
	let _apartment = Apartment;
	let automation: IUIAutomation2 = unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }?;
	for result in unsafe { [automation.SetConnectionTimeout(1500), automation.SetTransactionTimeout(1500)] } {
		if let Err(e) = result
			&& e.code() != E_NOTIMPL
		{
			return Err(e).context("setting UI Automation timeouts");
		}
	}
	// Asking for the root activates on-demand accessibility providers before the hit test.
	for hwnd in visible_windows(session.pid)? {
		let _ = unsafe { automation.ElementFromHandle(windows::Win32::Foundation::HWND(hwnd as _)) };
	}
	println!("Click inside Phoenix, then leave the pointer on a channel name.");
	for n in (1..=6).rev() {
		println!("Picking in {n}...");
		std::thread::sleep(Duration::from_secs(1));
	}
	let mut point = POINT::default();
	unsafe { GetPhysicalCursorPos(&mut point) }?;
	let hwnd = unsafe { GetAncestor(WindowFromPhysicalPoint(point), GA_ROOT) };
	let mut owner = 0;
	unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) };
	ensure!(owner == session.pid, "the pointer was outside the selected Phoenix window; try again");
	let root = unsafe { automation.ElementFromHandle(hwnd) }.context("reading the Phoenix accessibility root")?;
	let walker = unsafe { automation.RawViewWalker() }?;
	let mut current = unsafe { automation.ElementFromPoint(point) }.context("identifying the control under the pointer")?;
	let mut chain = Vec::new();
	loop {
		ensure!(
			unsafe { current.CurrentProcessId() }? as u32 == session.pid,
			"the control could not be traced back to the selected Phoenix window"
		);
		if unsafe { automation.CompareElements(&root, &current) }?.as_bool() {
			break;
		}
		ensure!(chain.len() < 64, "the accessibility ancestry exceeded 64 levels");
		let role = unsafe { current.CurrentLocalizedControlType() }
			.ok()
			.map(|s| s.to_string())
			.filter(|s| !s.is_empty());
		let kind = unsafe { current.CurrentControlType() }?.0;
		let r = unsafe { current.CurrentBoundingRectangle() }.context("reading the control bounds")?;
		chain.push(format!(
			"{} (type {kind}), {} x {} px",
			role.as_deref().unwrap_or("control"),
			r.right - r.left,
			r.bottom - r.top
		));
		current = unsafe { walker.GetParentElement(&current) }.context("reading the parent control")?;
	}
	if chain.is_empty() {
		println!("WINDOW ONLY. Phoenix exposed its window at this point.");
	} else {
		println!("CONTROL FOUND. From the pointer up to the Phoenix window:");
		for control in chain {
			println!("  {control}");
		}
	}
	if session.wait(0)?.is_some() {
		bail!("Phoenix exited during the check");
	}
	Ok(())
}
