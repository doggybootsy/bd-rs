//! Observe the lifetime and visible windows of a Windows Phoenix process.
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeSet, HashSet};
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use windows_sys::Win32::Foundation::{HWND, LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
	GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible};

pub struct Session {
	pub pid: u32,
	pub handle: OwnedHandle,
	pub image: PathBuf,
}

impl Session {
	fn open(pid: u32) -> Result<Self> {
		let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid) };
		ensure!(!handle.is_null(), "could not open process {pid}: {}", io::Error::last_os_error());
		let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
		let mut name = vec![0u16; 32768];
		let mut length = name.len() as u32;
		if unsafe { QueryFullProcessImageNameW(handle.as_raw_handle(), 0, name.as_mut_ptr(), &mut length) } == 0 {
			return Err(io::Error::last_os_error()).context("reading the application path");
		}
		let path = PathBuf::from(OsString::from_wide(&name[..length as usize]));

		// Electron Discord also runs as Discord.exe. Phoenix ships its own packaging record and native media engine.
		ensure!(
			super::package::is_phoenix_exe(&path),
			"process {pid} is not a recognized Windows Phoenix build"
		);
		Ok(Self { pid, handle, image: path })
	}

	pub fn running(pid: Option<u32>) -> Result<Self> {
		if let Some(pid) = pid {
			return Self::open(pid);
		}
		let pids: BTreeSet<u32> = windows(None)?.into_iter().map(|(pid, _)| pid).collect();
		let mut found: Vec<_> = pids.into_iter().filter_map(|pid| Self::open(pid).ok()).collect();
		match found.len() {
			0 => bail!("Open Discord Phoenix normally, show its main window, then run BetterDiscord again."),
			1 => Ok(found.pop().unwrap()),
			_ => bail!(
				"Several Phoenix processes are open. Select one with --pid. Candidates: {:?}",
				found.iter().map(|p| p.pid).collect::<Vec<_>>()
			),
		}
	}

	pub fn wait(&self, timeout_ms: u32) -> Result<Option<u32>> {
		match unsafe { WaitForSingleObject(self.handle.as_raw_handle(), timeout_ms) } {
			WAIT_TIMEOUT => Ok(None),
			WAIT_OBJECT_0 => {
				let mut code = 0;
				if unsafe { GetExitCodeProcess(self.handle.as_raw_handle(), &mut code) } == 0 {
					return Err(io::Error::last_os_error()).context("reading Phoenix exit status");
				}
				Ok(Some(code))
			}
			_ => Err(io::Error::last_os_error()).context("waiting for Phoenix"),
		}
	}
}

pub fn visible_windows(pid: u32) -> Result<HashSet<usize>> {
	Ok(windows(Some(pid))?.into_iter().map(|(_, w)| w).collect())
}

fn windows(only: Option<u32>) -> Result<Vec<(u32, usize)>> {
	struct Scan {
		pid: Option<u32>,
		found: Vec<(u32, usize)>,
	}
	unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> i32 {
		// EnumWindows calls this synchronously with the Scan supplied below.
		let scan = unsafe { &mut *(data as *mut Scan) };
		let mut owner = 0;
		unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
		if scan.pid.is_none_or(|pid| pid == owner) && unsafe { IsWindowVisible(hwnd) } != 0 {
			let mut class = [0u16; 256];
			let n = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
			// A Windows startup-error dialog is not a Phoenix client window.
			if n > 0 && !class[..n as usize].iter().copied().eq("#32770".encode_utf16()) {
				scan.found.push((owner, hwnd as usize));
			}
		}
		1
	}
	let mut scan = Scan {
		pid: only,
		found: Vec::new(),
	};
	if unsafe { EnumWindows(Some(visit), (&mut scan as *mut Scan) as LPARAM) } == 0 {
		return Err(io::Error::last_os_error()).context("enumerating visible windows");
	}
	Ok(scan.found)
}

/// Win32 handles exposed by the Native views tab. Child rectangles are relative to their parent.
pub fn tree(pid: u32) -> Result<Vec<devtools_protocol::WindowNode>> {
	use devtools_protocol::{ViewNode, WindowNode};
	use std::collections::HashMap;
	use windows_sys::Win32::Foundation::RECT;
	use windows_sys::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetForegroundWindow, GetParent, GetWindowRect, GetWindowTextW};

	struct Children {
		pid: u32,
		by_parent: HashMap<usize, Vec<usize>>,
	}
	unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> i32 {
		let children = unsafe { &mut *(data as *mut Children) };
		let mut owner = 0;
		unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
		if owner == children.pid {
			children
				.by_parent
				.entry(unsafe { GetParent(hwnd) } as usize)
				.or_default()
				.push(hwnd as usize);
		}
		1
	}
	fn node(id: usize, x: i32, y: i32, by_parent: &mut HashMap<usize, Vec<usize>>, depth: usize) -> ViewNode {
		let hwnd = id as HWND;
		let mut class = [0u16; 256];
		let n = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
		let mut r = RECT::default();
		unsafe { GetWindowRect(hwnd, &mut r) };
		let children = if depth < 64 {
			by_parent
				.remove(&id)
				.unwrap_or_default()
				.into_iter()
				.map(|child| node(child, r.left, r.top, by_parent, depth + 1))
				.collect()
		} else {
			Vec::new()
		};
		ViewNode {
			id: id as u64,
			class: String::from_utf16_lossy(&class[..n as usize]),
			frame: [
				(r.left - x) as f64,
				(r.top - y) as f64,
				(r.right - r.left) as f64,
				(r.bottom - r.top) as f64,
			],
			hidden: unsafe { IsWindowVisible(hwnd) } == 0,
			flipped: false,
			layer_class: None,
			identifier: None,
			children,
		}
	}
	let mut result = Vec::new();
	for (_, id) in windows(Some(pid))? {
		let hwnd = id as HWND;
		let mut children = Children {
			pid,
			by_parent: HashMap::new(),
		};
		unsafe { EnumChildWindows(hwnd, Some(visit), (&mut children as *mut Children) as LPARAM) };
		let mut root = node(id, 0, 0, &mut children.by_parent, 0);
		let frame = root.frame;
		root.frame[..2].fill(0.);
		let mut title = [0u16; 1024];
		let n = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) };
		result.push(WindowNode {
			id: id as u64,
			title: String::from_utf16_lossy(&title[..n as usize]),
			frame,
			key: hwnd == unsafe { GetForegroundWindow() },
			root,
		});
	}
	Ok(result)
}
