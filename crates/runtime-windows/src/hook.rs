//! A small x64 inline-hook engine: overwrite a function's first bytes with a jump to
//! the hook, and keep a relocated copy of the overwritten instructions (the
//! trampoline) that runs them and continues into the rest of the original.
use iced_x86::{BlockEncoder, BlockEncoderOptions, Code, Decoder, DecoderOptions, FlowControl, Instruction, InstructionBlock};
use std::ffi::c_void;
use std::sync::Mutex;
use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// `jmp [rip+0]` followed by the absolute destination.
const JUMP_LEN: usize = 14;
const ARENA: usize = 0x10000;

/// Trampoline memory, allocated near the hooked module so relocated relative
/// instructions can still reach their targets.
static ARENA_STATE: Mutex<(usize, usize)> = Mutex::new((0, 0));

fn absolute_jump(destination: usize) -> [u8; JUMP_LEN] {
	let mut bytes = [0u8; JUMP_LEN];
	bytes[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
	bytes[6..].copy_from_slice(&destination.to_le_bytes());
	bytes
}

fn allocate_near(target: usize, size: usize) -> Option<usize> {
	let mut state = ARENA_STATE.lock().unwrap();
	let (base, used) = *state;
	if base != 0 && used + size <= ARENA && base.abs_diff(target) < 0x4000_0000 {
		state.1 += size;
		return Some(base + used);
	}
	for step in 1..0x4000usize {
		for sign in [1isize, -1] {
			let hint = (target as isize + sign * (step * ARENA) as isize) as usize & !(ARENA - 1);
			let block = unsafe { VirtualAlloc(hint as *const c_void, ARENA, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) };
			if block as usize == hint {
				*state = (hint, size);
				return Some(hint);
			}
			if !block.is_null() {
				// the system chose another address; that block is useless but harmless
				continue;
			}
		}
	}
	None
}

/// Where a chain of `jmp` thunks ends, so the hook goes on real code rather than a stub.
pub unsafe fn resolve_thunks(mut address: usize) -> usize {
	unsafe {
		for _ in 0..4 {
			let code = std::slice::from_raw_parts(address as *const u8, 16);
			let instruction = Decoder::with_ip(64, code, address as u64, DecoderOptions::NONE).decode();
			if instruction.code() == Code::Jmp_rel32_64 || instruction.code() == Code::Jmp_rel8_64 {
				address = instruction.near_branch_target() as usize;
			} else if instruction.code() == Code::Jmp_rm64 && instruction.is_ip_rel_memory_operand() {
				address = *(instruction.ip_rel_memory_address() as *const usize);
			} else {
				break;
			}
		}
		address
	}
}

/// Hooks `target`. The trampoline, callable as the original function, is stored in
/// `original` before the jump goes live, so the hook can never run without it.
pub unsafe fn detour(target: usize, hook: usize, original: &std::sync::atomic::AtomicUsize) -> Result<(), String> {
	unsafe {
		let code = std::slice::from_raw_parts(target as *const u8, 64);
		let mut decoder = Decoder::with_ip(64, code, target as u64, DecoderOptions::NONE);
		let mut stolen: Vec<Instruction> = Vec::new();
		let mut length = 0;
		while length < JUMP_LEN {
			let instruction = decoder.decode();
			if instruction.is_invalid() {
				return Err("undecodable instruction in the prologue".into());
			}
			// the instruction that reaches the length may itself end the function
			if length + instruction.len() < JUMP_LEN
				&& matches!(instruction.flow_control(), FlowControl::Return | FlowControl::UnconditionalBranch | FlowControl::IndirectBranch)
			{
				return Err("function is shorter than the jump".into());
			}
			length += instruction.len();
			stolen.push(instruction);
		}
		let tramp = allocate_near(target, 160).ok_or("no memory near the module for the trampoline")?;
		let block = InstructionBlock::new(&stolen, tramp as u64);
		let encoded = BlockEncoder::encode(64, block, BlockEncoderOptions::NONE).map_err(|e| e.to_string())?;
		let mut bytes = encoded.code_buffer;
		bytes.extend_from_slice(&absolute_jump(target + length));
		if bytes.len() > 160 {
			return Err("relocated prologue too large".into());
		}
		std::ptr::copy_nonoverlapping(bytes.as_ptr(), tramp as *mut u8, bytes.len());
		FlushInstructionCache(GetCurrentProcess(), tramp as *const c_void, bytes.len());
		original.store(tramp, std::sync::atomic::Ordering::Release);

		let mut old = 0;
		if VirtualProtect(target as *const c_void, JUMP_LEN, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
			return Err(format!("VirtualProtect: {}", std::io::Error::last_os_error()));
		}
		let jump = absolute_jump(hook);
		// the destination first, so a thread already inside the stub never sees a half-written jump
		std::ptr::copy_nonoverlapping(jump[6..].as_ptr(), (target + 6) as *mut u8, 8);
		std::ptr::copy_nonoverlapping(jump.as_ptr(), target as *mut u8, 6);
		VirtualProtect(target as *const c_void, JUMP_LEN, old, &mut old);
		FlushInstructionCache(GetCurrentProcess(), target as *const c_void, JUMP_LEN);
		Ok(())
	}
}
