//! Load the BD runtime DLL into a running Phoenix with `CreateRemoteThread(LoadLibraryW)`.
use super::process::Session;
use anyhow::{Context, Result, bail, ensure};
use std::io;
use std::os::windows::ffi::OsStrExt;
use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAllocEx, VirtualFreeEx};
use windows_sys::Win32::System::Threading::{
	CreateRemoteThread, GetExitCodeThread, OpenProcess, PROCESS_CREATE_THREAD, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_WRITE,
	WaitForSingleObject,
};

const DLL: &str = "betterdiscord_windows.dll";

pub fn probe(pid: Option<u32>) -> Result<()> {
	let session = Session::running(pid)?;
	let dll = std::env::current_exe()?.with_file_name(DLL);
	ensure!(dll.is_file(), "{} is missing next to BetterDiscord.exe", DLL);
	load(session.pid, &dll)?;
	println!("Loaded the BD probe into Phoenix (pid {}). It writes %LOCALAPPDATA%\\BetterDiscord Phoenix\\logs\\runtime-probe.log", session.pid);
	Ok(())
}

/// Loads the runtime DLL that sits next to BetterDiscord.exe into Phoenix.
pub fn autoload(pid: u32) -> Result<()> {
	let dll = std::env::current_exe()?.with_file_name(DLL);
	ensure!(dll.is_file(), "{} is missing next to BetterDiscord.exe", DLL);
	load(pid, &dll)?;
	tracing::info!(pid, "BD runtime loaded");
	Ok(())
}

fn load(pid: u32, dll: &std::path::Path) -> Result<()> {
	let path: Vec<u16> = dll.as_os_str().encode_wide().chain([0]).collect();
	let bytes = path.len() * 2;
	unsafe {
		let process = OpenProcess(
			PROCESS_CREATE_THREAD | PROCESS_QUERY_INFORMATION | PROCESS_VM_OPERATION | PROCESS_VM_WRITE,
			0,
			pid,
		);
		ensure!(!process.is_null(), "could not open process {pid}: {}", io::Error::last_os_error());
		let remote = VirtualAllocEx(process, std::ptr::null(), bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
		if remote.is_null() {
			CloseHandle(process);
			bail!("allocating memory in Phoenix: {}", io::Error::last_os_error());
		}
		let result = (|| {
			ensure!(
				WriteProcessMemory(process, remote, path.as_ptr().cast(), bytes, std::ptr::null_mut()) != 0,
				"writing the DLL path: {}",
				io::Error::last_os_error()
			);
			let kernel32: Vec<u16> = "kernel32.dll\0".encode_utf16().collect();
			let load = GetProcAddress(GetModuleHandleW(kernel32.as_ptr()), c"LoadLibraryW".as_ptr().cast()).context("finding LoadLibraryW")?;
			let thread = CreateRemoteThread(process, std::ptr::null(), 0, Some(std::mem::transmute(load)), remote, 0, std::ptr::null_mut());
			ensure!(!thread.is_null(), "starting the loader thread: {}", io::Error::last_os_error());
			let waited = WaitForSingleObject(thread, 15_000);
			let mut module = 0u32;
			GetExitCodeThread(thread, &mut module);
			CloseHandle(thread);
			ensure!(waited == WAIT_OBJECT_0, "Phoenix did not finish loading the DLL");
			ensure!(module != 0, "Phoenix refused to load the DLL (LoadLibraryW failed)");
			Ok(())
		})();
		VirtualFreeEx(process, remote, 0, MEM_RELEASE);
		CloseHandle(process);
		result
	}
}
