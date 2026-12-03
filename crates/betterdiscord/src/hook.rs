//! AArch64 inline hooks for Apple platforms (pure Rust, no C deps).
//!
//! Two flavours:
//! - [`probe`]: signature-agnostic. Saves x0-x8 / q0-q7, calls a Rust
//!   callback with the register file, then runs the original. Use for
//!   observing (and tweaking args of) Rust functions whose signature we don't
//!   know exactly.
//! - [`replace`]: classic detour. Returns a trampoline to call the original.
//!
//! Target-side patch is 16 bytes: `ldr x16, #8; br x16; .quad stub`.
//!
//! NOTE(macOS): patching `__TEXT` works only when the process is not running
//! under the hardened runtime (we re-sign Phoenix ad-hoc without it).
//! NOTE(iOS): stock iOS forbids this (no unsigned executable pages); mobile
//! must stick to ObjC/interpose-level hooks unless running under a debugger /
//! JIT-enabled environment.

use crate::arm64::*;
use std::sync::Mutex;

/// Bytes overwritten at a hook target. Callers must check the target
/// function is at least this long (`Image::function_len`).
pub const PATCH_LEN: usize = 16;

#[derive(Debug)]
pub enum HookError {
	Unsupported { at: usize, insn: u32 },
	TooSmall,
	Mem(&'static str, i32),
}

impl std::fmt::Display for HookError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			HookError::Unsupported { at, insn } => write!(f, "cannot relocate insn {insn:#010x} at {at:#x}"),
			HookError::TooSmall => write!(f, "function smaller than {PATCH_LEN} bytes"),
			HookError::Mem(what, code) => write!(f, "{what} failed ({code})"),
		}
	}
}
impl std::error::Error for HookError {}

/// Saved register file handed to probe callbacks. Layout matches the asm.
#[repr(C)]
#[derive(Debug)]
pub struct Regs {
	/// x0..=x8 (arguments + indirect-result register)
	pub x: [u64; 9],
	x16: u64,
	pub fp: u64,
	pub lr: u64,
	/// q0..=q7 (float/SIMD arguments), raw bytes
	pub q: [[u8; 16]; 8],
}

impl Regs {
	pub fn f32(&self, i: usize) -> f32 {
		f32::from_le_bytes(self.q[i][..4].try_into().unwrap())
	}
	pub fn f64(&self, i: usize) -> f64 {
		f64::from_le_bytes(self.q[i][..8].try_into().unwrap())
	}
}

pub type ProbeFn = fn(&mut Regs, usize);

#[repr(C)]
struct ProbeDesc {
	cb: ProbeFn,
	user: usize,
	original: usize, // offset 16: read by asm
}

// Probe entry. Saves every caller-saved register, not just the argument
// ones: with inter-procedural register allocation a caller may rely on the
// hooked function leaving x9-x15 / q8-q31 alone, and our callback doesn't.
// Frame: 0x00..0xe0 `Regs` | 0xe0 x9-x15,x17 | 0x120 q8-q31 | 0x2a0.
std::arch::global_asm!(
	".text",
	".p2align 2",
	".globl _bd_probe_entry",
	"_bd_probe_entry:",
	"sub sp, sp, #0x2a0",
	"stp x0, x1, [sp, #0x00]",
	"stp x2, x3, [sp, #0x10]",
	"stp x4, x5, [sp, #0x20]",
	"stp x6, x7, [sp, #0x30]",
	"stp x8, x16, [sp, #0x40]",
	"stp x29, x30, [sp, #0x50]",
	"stp q0, q1, [sp, #0x60]",
	"stp q2, q3, [sp, #0x80]",
	"stp q4, q5, [sp, #0xa0]",
	"stp q6, q7, [sp, #0xc0]",
	"stp x9, x10, [sp, #0xe0]",
	"stp x11, x12, [sp, #0xf0]",
	"stp x13, x14, [sp, #0x100]",
	"stp x15, x17, [sp, #0x110]",
	"stp q8, q9, [sp, #0x120]",
	"stp q10, q11, [sp, #0x140]",
	"stp q12, q13, [sp, #0x160]",
	"stp q14, q15, [sp, #0x180]",
	"stp q16, q17, [sp, #0x1a0]",
	"stp q18, q19, [sp, #0x1c0]",
	"stp q20, q21, [sp, #0x1e0]",
	"stp q22, q23, [sp, #0x200]",
	"stp q24, q25, [sp, #0x220]",
	"stp q26, q27, [sp, #0x240]",
	"stp q28, q29, [sp, #0x260]",
	"stp q30, q31, [sp, #0x280]",
	"add x29, sp, #0x50",
	"mov x0, x16",
	"mov x1, sp",
	"bl _bd_probe_dispatch",
	"ldp q8, q9, [sp, #0x120]",
	"ldp q10, q11, [sp, #0x140]",
	"ldp q12, q13, [sp, #0x160]",
	"ldp q14, q15, [sp, #0x180]",
	"ldp q16, q17, [sp, #0x1a0]",
	"ldp q18, q19, [sp, #0x1c0]",
	"ldp q20, q21, [sp, #0x1e0]",
	"ldp q22, q23, [sp, #0x200]",
	"ldp q24, q25, [sp, #0x220]",
	"ldp q26, q27, [sp, #0x240]",
	"ldp q28, q29, [sp, #0x260]",
	"ldp q30, q31, [sp, #0x280]",
	"ldp x9, x10, [sp, #0xe0]",
	"ldp x11, x12, [sp, #0xf0]",
	"ldp x13, x14, [sp, #0x100]",
	"ldp x15, x17, [sp, #0x110]",
	"ldp q6, q7, [sp, #0xc0]",
	"ldp q4, q5, [sp, #0xa0]",
	"ldp q2, q3, [sp, #0x80]",
	"ldp q0, q1, [sp, #0x60]",
	"ldp x29, x30, [sp, #0x50]",
	"ldp x8, x16, [sp, #0x40]",
	"ldp x6, x7, [sp, #0x30]",
	"ldp x4, x5, [sp, #0x20]",
	"ldp x2, x3, [sp, #0x10]",
	"ldp x0, x1, [sp, #0x00]",
	"add sp, sp, #0x2a0",
	"ldr x16, [x16, #16]",
	"br x16",
);

// "Around" hook: pre-callback, then the original (via trampoline), then a
// post-callback with the original first argument (usually `self`).
// Every caller-saved register is saved around both callbacks (see the probe
// entry): the original starts with exactly the registers it was called
// with (arguments as the pre-callback left them), and the caller gets back
// exactly what the original left.
// Frame: 0x00..0x50 x0-x8,x16 | 0x50 fp,lr | 0x60..0xe0 q0-q7 | 0xe0 entry x0
// | 0xf0 x9-x15,x17 | 0x130 q8-q31 | 0x2b0.
// Limitation: the original must not take arguments on the stack (≤8 integer
// and ≤8 FP args), because it now runs under our frame.
std::arch::global_asm!(
	".text",
	".p2align 2",
	".globl _bd_around_entry",
	"_bd_around_entry:",
	"sub sp, sp, #0x2b0",
	"stp x0, x1, [sp, #0x00]",
	"stp x2, x3, [sp, #0x10]",
	"stp x4, x5, [sp, #0x20]",
	"stp x6, x7, [sp, #0x30]",
	"stp x8, x16, [sp, #0x40]",
	"stp x29, x30, [sp, #0x50]",
	"stp q0, q1, [sp, #0x60]",
	"stp q2, q3, [sp, #0x80]",
	"stp q4, q5, [sp, #0xa0]",
	"stp q6, q7, [sp, #0xc0]",
	"str x0, [sp, #0xe0]",
	"stp x9, x10, [sp, #0xf0]",
	"stp x11, x12, [sp, #0x100]",
	"stp x13, x14, [sp, #0x110]",
	"stp x15, x17, [sp, #0x120]",
	"stp q8, q9, [sp, #0x130]",
	"stp q10, q11, [sp, #0x150]",
	"stp q12, q13, [sp, #0x170]",
	"stp q14, q15, [sp, #0x190]",
	"stp q16, q17, [sp, #0x1b0]",
	"stp q18, q19, [sp, #0x1d0]",
	"stp q20, q21, [sp, #0x1f0]",
	"stp q22, q23, [sp, #0x210]",
	"stp q24, q25, [sp, #0x230]",
	"stp q26, q27, [sp, #0x250]",
	"stp q28, q29, [sp, #0x270]",
	"stp q30, q31, [sp, #0x290]",
	"add x29, sp, #0x50",
	"mov x0, x16",
	"mov x1, sp",
	"bl _bd_around_pre",
	"ldp q8, q9, [sp, #0x130]",
	"ldp q10, q11, [sp, #0x150]",
	"ldp q12, q13, [sp, #0x170]",
	"ldp q14, q15, [sp, #0x190]",
	"ldp q16, q17, [sp, #0x1b0]",
	"ldp q18, q19, [sp, #0x1d0]",
	"ldp q20, q21, [sp, #0x1f0]",
	"ldp q22, q23, [sp, #0x210]",
	"ldp q24, q25, [sp, #0x230]",
	"ldp q26, q27, [sp, #0x250]",
	"ldp q28, q29, [sp, #0x270]",
	"ldp q30, q31, [sp, #0x290]",
	"ldp x9, x10, [sp, #0xf0]",
	"ldp x11, x12, [sp, #0x100]",
	"ldp x13, x14, [sp, #0x110]",
	"ldp x15, x17, [sp, #0x120]",
	"ldp q6, q7, [sp, #0xc0]",
	"ldp q4, q5, [sp, #0xa0]",
	"ldp q2, q3, [sp, #0x80]",
	"ldp q0, q1, [sp, #0x60]",
	"ldp x8, x16, [sp, #0x40]",
	"ldp x6, x7, [sp, #0x30]",
	"ldp x4, x5, [sp, #0x20]",
	"ldp x2, x3, [sp, #0x10]",
	"ldp x0, x1, [sp, #0x00]",
	"ldr x16, [x16, #16]",
	"blr x16",
	// what the original left (x16 slot 0x48 keeps the descriptor)
	"stp x0, x1, [sp, #0x00]",
	"stp x2, x3, [sp, #0x10]",
	"stp x4, x5, [sp, #0x20]",
	"stp x6, x7, [sp, #0x30]",
	"str x8, [sp, #0x40]",
	"stp q0, q1, [sp, #0x60]",
	"stp q2, q3, [sp, #0x80]",
	"stp q4, q5, [sp, #0xa0]",
	"stp q6, q7, [sp, #0xc0]",
	"stp x9, x10, [sp, #0xf0]",
	"stp x11, x12, [sp, #0x100]",
	"stp x13, x14, [sp, #0x110]",
	"stp x15, x17, [sp, #0x120]",
	"stp q8, q9, [sp, #0x130]",
	"stp q10, q11, [sp, #0x150]",
	"stp q12, q13, [sp, #0x170]",
	"stp q14, q15, [sp, #0x190]",
	"stp q16, q17, [sp, #0x1b0]",
	"stp q18, q19, [sp, #0x1d0]",
	"stp q20, q21, [sp, #0x1f0]",
	"stp q22, q23, [sp, #0x210]",
	"stp q24, q25, [sp, #0x230]",
	"stp q26, q27, [sp, #0x250]",
	"stp q28, q29, [sp, #0x270]",
	"stp q30, q31, [sp, #0x290]",
	"ldr x0, [sp, #0x48]",
	"ldr x1, [sp, #0xe0]",
	"ldr x2, [sp, #0x00]",
	"mov x3, sp",
	"bl _bd_around_post",
	"ldp q8, q9, [sp, #0x130]",
	"ldp q10, q11, [sp, #0x150]",
	"ldp q12, q13, [sp, #0x170]",
	"ldp q14, q15, [sp, #0x190]",
	"ldp q16, q17, [sp, #0x1b0]",
	"ldp q18, q19, [sp, #0x1d0]",
	"ldp q20, q21, [sp, #0x1f0]",
	"ldp q22, q23, [sp, #0x210]",
	"ldp q24, q25, [sp, #0x230]",
	"ldp q26, q27, [sp, #0x250]",
	"ldp q28, q29, [sp, #0x270]",
	"ldp q30, q31, [sp, #0x290]",
	"ldp x9, x10, [sp, #0xf0]",
	"ldp x11, x12, [sp, #0x100]",
	"ldp x13, x14, [sp, #0x110]",
	"ldp x15, x17, [sp, #0x120]",
	"ldp q6, q7, [sp, #0xc0]",
	"ldp q4, q5, [sp, #0xa0]",
	"ldp q2, q3, [sp, #0x80]",
	"ldp q0, q1, [sp, #0x60]",
	"ldr x8, [sp, #0x40]",
	"ldp x6, x7, [sp, #0x30]",
	"ldp x4, x5, [sp, #0x20]",
	"ldp x2, x3, [sp, #0x10]",
	"ldp x0, x1, [sp, #0x00]",
	"ldp x29, x30, [sp, #0x50]",
	"add sp, sp, #0x2b0",
	"ret",
);

unsafe extern "C" {
	fn bd_probe_entry();
	fn bd_around_entry();
}

/// Post-callback: (first argument at entry, user data).
pub type PostFn = fn(usize, usize);

#[repr(C)]
struct AroundDesc {
	pre: Option<ProbeFn>,
	post: PostFn,
	original: usize, // offset 16: read by asm
	user: usize,
}

#[unsafe(no_mangle)]
extern "C" fn bd_around_pre(desc: *const AroundDesc, regs: *mut Regs) {
	let _ = std::panic::catch_unwind(|| unsafe {
		let d = &*desc;
		if let Some(pre) = d.pre {
			pre(&mut *regs, d.user);
		}
	});
}

thread_local! {
	static LAST_RETURN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// In a post-callback of [`around`]: what the original returned in x0
/// (integer/pointer results; meaningless for functions returning nothing).
pub fn last_return() -> usize {
	LAST_RETURN.with(|c| c.get())
}

/// In a post-callback of [`around`]: the original's float result (d0).
pub fn return_f64() -> f64 {
	let f = RET_FRAME.with(|c| c.get());
	if f == 0 {
		return 0.0;
	}
	unsafe { *((f + 0x60) as *const f64) }
}

/// In a post-callback of [`around`]: replace the float result (d0) the
/// caller gets.
pub fn set_return_f64(v: f64) {
	let f = RET_FRAME.with(|c| c.get());
	if f != 0 {
		unsafe { *((f + 0x60) as *mut f64) = v };
	}
}

thread_local! {
	/// the saved-register frame of the post-callback running now
	static RET_FRAME: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[unsafe(no_mangle)]
extern "C" fn bd_around_post(desc: *const AroundDesc, first_arg: usize, ret: usize, frame: usize) {
	LAST_RETURN.with(|c| c.set(ret));
	let prev = RET_FRAME.with(|c| c.replace(frame));
	struct Restore(usize);
	impl Drop for Restore {
		fn drop(&mut self) {
			RET_FRAME.with(|c| c.set(self.0));
		}
	}
	let _restore = Restore(prev);
	let _ = std::panic::catch_unwind(|| unsafe {
		let d = &*desc;
		(d.post)(first_arg, d.user);
	});
}

#[unsafe(no_mangle)]
extern "C" fn bd_probe_dispatch(desc: *const ProbeDesc, regs: *mut Regs) {
	// never unwind into Phoenix's frames
	let _ = std::panic::catch_unwind(|| unsafe {
		let d = &*desc;
		(d.cb)(&mut *regs, d.user);
	});
}

// ---------------------------------------------------------------- encoding

const X16: u32 = 16;
const NOP: u32 = 0xd503_201f;
const X17: u32 = 17;

fn ldr_lit_x(rt: u32, off: i32) -> u32 {
	0x5800_0000 | ((((off / 4) as u32) & 0x7ffff) << 5) | rt
}
fn br(rn: u32) -> u32 {
	0xd61f_0000 | (rn << 5)
}
fn blr(rn: u32) -> u32 {
	0xd63f_0000 | (rn << 5)
}
fn b(off: i32) -> u32 {
	0x1400_0000 | (((off / 4) as u32) & 0x03ff_ffff)
}

struct Code(Vec<u32>);
impl Code {
	fn quad(&mut self, v: usize) {
		self.0.push(v as u32);
		self.0.push((v as u64 >> 32) as u32);
	}
	/// `ldr x16, #8; br x16; .quad dst`
	fn abs_jump(&mut self, dst: usize) {
		self.0.push(ldr_lit_x(X16, 8));
		self.0.push(br(X16));
		self.quad(dst);
	}
	/// `ldr xd, #8; b #12; .quad v`
	fn mov_imm64(&mut self, rd: u32, v: usize) {
		self.0.push(ldr_lit_x(rd, 8));
		self.0.push(b(12));
		self.quad(v);
	}
}

/// Copy one instruction from `pc` into the trampoline, fixing PC-relative ops.
fn relocate(code: &mut Code, insn: u32, pc: usize) -> Result<(), HookError> {
	if let Some((rd, page)) = decode_adrp(insn, pc) {
		code.mov_imm64(rd, page);
	} else if let Some((rd, addr)) = decode_adr(insn, pc) {
		code.mov_imm64(rd, addr);
	} else if let Some((is_bl, dst)) = decode_b(insn, pc) {
		if is_bl {
			code.mov_imm64(X16, dst);
			code.0.push(blr(X16));
		} else {
			code.abs_jump(dst);
		}
	} else if let Some(dst) = decode_cond19(insn, pc) {
		// [0] same condition → +8 (the absolute jump)
		// [4] b +20 → past the 16-byte absolute jump (not taken)
		// [8] ldr x16, #8; br x16; .quad dst
		code.0.push((insn & !(0x7ffff << 5)) | (2 << 5));
		code.0.push(b(20));
		code.abs_jump(dst);
	} else if let Some(dst) = decode_tb(insn, pc) {
		code.0.push((insn & !(0x3fff << 5)) | (2 << 5));
		code.0.push(b(20));
		code.abs_jump(dst);
	} else if is_ldr_literal(insn) {
		let v = (insn >> 26) & 1;
		let opc = insn >> 30;
		let rt = insn & 0x1f;
		let off = (((insn >> 5) & 0x7ffff) as i64) << 45 >> 43;
		let addr = (pc as i64 + off) as usize;
		if v == 1 {
			return Err(HookError::Unsupported { at: pc, insn });
		}
		match opc {
			0 => {
				code.mov_imm64(rt, addr);
				code.0.push(0xb940_0000 | (rt << 5) | rt); // ldr wt, [xt]
			}
			1 => {
				code.mov_imm64(rt, addr);
				code.0.push(0xf940_0000 | (rt << 5) | rt); // ldr xt, [xt]
			}
			2 => {
				code.mov_imm64(rt, addr);
				code.0.push(0xb980_0000 | (rt << 5) | rt); // ldrsw xt, [xt]
			}
			_ => {} // prfm: drop
		}
	} else {
		code.0.push(insn);
	}
	Ok(())
}

// ---------------------------------------------------------------- memory

const VM_PROT_READ: i32 = 1;
const VM_PROT_WRITE: i32 = 2;
const VM_PROT_EXECUTE: i32 = 4;
const VM_PROT_COPY: i32 = 0x10;

unsafe extern "C" {
	static mach_task_self_: u32;
	fn mach_vm_protect(task: u32, addr: u64, size: u64, set_max: i32, prot: i32) -> i32;
	fn sys_icache_invalidate(start: *mut libc::c_void, len: usize);
}

fn page_size() -> usize {
	unsafe { libc::sysconf(libc::_SC_PAGESIZE) as usize }
}

/// Allocate an executable copy of `words`.
fn alloc_exec(words: &[u32]) -> Result<usize, HookError> {
	let len = (words.len() * 4).next_multiple_of(page_size());
	unsafe {
		let p = libc::mmap(
			std::ptr::null_mut(),
			len,
			libc::PROT_READ | libc::PROT_WRITE,
			libc::MAP_PRIVATE | libc::MAP_ANON,
			-1,
			0,
		);
		if p == libc::MAP_FAILED {
			return Err(HookError::Mem("mmap", *libc::__error()));
		}
		std::ptr::copy_nonoverlapping(words.as_ptr(), p as *mut u32, words.len());
		if libc::mprotect(p, len, libc::PROT_READ | libc::PROT_EXEC) != 0 {
			return Err(HookError::Mem("mprotect(RX)", *libc::__error()));
		}
		sys_icache_invalidate(p, len);
		Ok(p as usize)
	}
}

/// Overwrite code at `addr` (in a mapped, signed image).
unsafe fn write_code(addr: usize, bytes: &[u8]) -> Result<(), HookError> {
	let ps = page_size();
	let start = addr & !(ps - 1);
	let len = (addr + bytes.len()).next_multiple_of(ps) - start;
	unsafe {
		let task = mach_task_self_;
		let kr = mach_vm_protect(task, start as u64, len as u64, 0, VM_PROT_READ | VM_PROT_WRITE | VM_PROT_COPY);
		if kr != 0 {
			return Err(HookError::Mem("mach_vm_protect(RW|COPY)", kr));
		}
		std::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, bytes.len());
		let kr = mach_vm_protect(task, start as u64, len as u64, 0, VM_PROT_READ | VM_PROT_EXECUTE);
		if kr != 0 {
			return Err(HookError::Mem("mach_vm_protect(RX)", kr));
		}
		sys_icache_invalidate(addr as *mut _, bytes.len());
	}
	Ok(())
}

// ---------------------------------------------------------------- API

static LOCK: Mutex<()> = Mutex::new(());

/// hooked function → its trampoline (the original, unhooked)
static ORIGINALS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// The original of a function hooked with [`around`]/[`around_many`]: call
/// it to do what the function does without running the hook.
pub fn original(target: usize) -> Option<usize> {
	ORIGINALS.lock().ok()?.iter().find(|(t, _)| *t == target).map(|(_, o)| *o)
}

/// Build a trampoline that executes the first PATCH_LEN bytes of `target`
/// and continues at `target + PATCH_LEN`.
unsafe fn make_trampoline(target: usize) -> Result<usize, HookError> {
	let code = unsafe { trampoline_code(target)? };
	alloc_exec(&code.0)
}

/// Where an earlier detour (ours: `ldr x16, #8; br x16; .quad to`) at
/// `target` goes, if there is one.
unsafe fn existing_detour(target: usize) -> Option<usize> {
	let orig = unsafe { std::slice::from_raw_parts(target as *const u8, PATCH_LEN) };
	(read(orig, 0) == ldr_lit_x(X16, 8) && read(orig, 4) == br(X16)).then(|| u64::from_le_bytes(orig[8..16].try_into().unwrap()) as usize)
}

/// Code that runs the original `target`: its first instructions relocated,
/// then a jump back past them. A target already detoured (hooked twice)
/// chains to the earlier hook instead: relocating our own patch would make
/// its literal load read the new patch, and the "original" jump to itself.
unsafe fn trampoline_code(target: usize) -> Result<Code, HookError> {
	let mut code = Code(Vec::new());
	if let Some(prev) = unsafe { existing_detour(target) } {
		code.abs_jump(prev);
		return Ok(code);
	}
	let orig = unsafe { std::slice::from_raw_parts(target as *const u8, PATCH_LEN) };
	for i in 0..PATCH_LEN / 4 {
		relocate(&mut code, read(orig, i * 4), target + i * 4)?;
	}
	code.abs_jump(target + PATCH_LEN);
	Ok(code)
}

unsafe fn redirect(target: usize, to: usize) -> Result<(), HookError> {
	let mut c = Code(Vec::new());
	c.abs_jump(to);
	let bytes: Vec<u8> = c.0.iter().flat_map(|w| w.to_le_bytes()).collect();
	unsafe { write_code(target, &bytes) }
}

/// Detour `target` to `replacement`. Returns the address to call the original.
///
/// # Safety
/// `target` must be the start of a function of at least 16 bytes that no
/// other thread is executing, and `replacement` must have its exact ABI.
pub unsafe fn replace(target: usize, replacement: usize) -> Result<usize, HookError> {
	let _g = LOCK.lock();
	let tramp = unsafe { make_trampoline(target)? };
	unsafe { redirect(target, replacement)? };
	Ok(tramp)
}

/// Overwrite instructions at `target` in place (re-protecting the page).
/// Used for small static patches to Phoenix's own code, not detours.
///
/// # Safety
/// `target` must point into mapped, executable image memory, and no other
/// thread may be executing the bytes being replaced.
pub unsafe fn overwrite(target: usize, words: &[u32]) -> Result<(), HookError> {
	let _g = LOCK.lock();
	let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
	unsafe { write_code(target, &bytes) }
}

/// Install a signature-agnostic probe at the start of `target`.
///
/// # Safety
/// Same requirements as [`replace`] (except the ABI one).
pub unsafe fn probe(target: usize, cb: ProbeFn, user: usize) -> Result<(), HookError> {
	let _g = LOCK.lock();
	let tramp = unsafe { make_trampoline(target)? };
	let desc = Box::leak(Box::new(ProbeDesc { cb, user, original: tramp })) as *const ProbeDesc as usize;
	// stub: ldr x16, #12 ; ldr x17, #16 ; br x17 ; .quad desc ; .quad entry
	let mut s = Code(vec![ldr_lit_x(X16, 12), ldr_lit_x(X17, 16), br(X17)]);
	s.quad(desc);
	s.quad(bd_probe_entry as *const () as usize);
	let stub = alloc_exec(&s.0)?;
	unsafe { redirect(target, stub) }
}

/// Install a pre+post hook around `target` (signature-agnostic, but see the
/// stack-argument limitation on `_bd_around_entry`).
///
/// # Safety
/// Same requirements as [`replace`] (except the ABI one).
pub unsafe fn around(target: usize, pre: Option<ProbeFn>, post: PostFn, user: usize) -> Result<(), HookError> {
	let _g = LOCK.lock();
	let tramp = unsafe { make_trampoline(target)? };
	if let Ok(mut o) = ORIGINALS.lock() {
		o.push((target, tramp));
	}
	let desc = Box::leak(Box::new(AroundDesc {
		pre,
		post,
		original: tramp,
		user,
	})) as *const AroundDesc as usize;
	let mut s = Code(vec![ldr_lit_x(X16, 12), ldr_lit_x(X17, 16), br(X17)]);
	s.quad(desc);
	s.quad(bd_around_entry as *const () as usize);
	let stub = alloc_exec(&s.0)?;
	unsafe { redirect(target, stub) }
}

/// One hook for [`around_many`].
#[derive(Clone, Copy)]
pub struct AroundSpec {
	pub target: usize,
	pub pre: Option<ProbeFn>,
	pub post: PostFn,
	pub user: usize,
}

/// [`around`] for many targets at once (thousands: every component's
/// `render`). All trampolines and stubs share one executable mapping, and
/// each code page of the image is re-protected once, not once per hook.
/// Returns one result per spec (a target whose first instructions can't be
/// relocated is skipped; the rest are still installed).
///
/// # Safety
/// As [`around`], for every target. Targets must be distinct and at least
/// [`PATCH_LEN`] bytes apart.
pub unsafe fn around_many(specs: &[AroundSpec]) -> Vec<Result<(), HookError>> {
	let _g = LOCK.lock();
	let mut code = Code(Vec::new());
	// (spec index, trampoline offset, stub offset, desc) in words
	let mut placed: Vec<(usize, usize, usize, *mut AroundDesc)> = vec![];
	let mut results: Vec<Result<(), HookError>> = specs.iter().map(|_| Ok(())).collect();
	for (i, sp) in specs.iter().enumerate() {
		let t = match unsafe { trampoline_code(sp.target) } {
			Ok(t) => t,
			Err(e) => {
				results[i] = Err(e);
				continue;
			}
		};
		// literals are read with 64-bit loads: keep each piece 8-byte aligned
		if code.0.len() % 2 == 1 {
			code.0.push(NOP);
		}
		let tramp = code.0.len();
		code.0.extend(t.0);
		if code.0.len() % 2 == 1 {
			code.0.push(NOP);
		}
		let desc = Box::into_raw(Box::new(AroundDesc {
			pre: sp.pre,
			post: sp.post,
			original: 0,
			user: sp.user,
		}));
		let stub = code.0.len();
		code.0.extend([ldr_lit_x(X16, 12), ldr_lit_x(X17, 16), br(X17)]);
		code.quad(desc as usize);
		code.quad(bd_around_entry as *const () as usize);
		placed.push((i, tramp, stub, desc));
	}
	if placed.is_empty() {
		return results;
	}
	let base = match alloc_exec(&code.0) {
		Ok(b) => b,
		Err(e) => {
			return specs
				.iter()
				.map(|_| {
					Err(HookError::Mem(
						match &e {
							HookError::Mem(w, _) => w,
							_ => "alloc",
						},
						0,
					))
				})
				.collect();
		}
	};
	let mut patches: Vec<(usize, Vec<u8>)> = Vec::with_capacity(placed.len());
	for &(i, tramp, stub, desc) in &placed {
		unsafe { (*desc).original = base + tramp * 4 };
		if let Ok(mut o) = ORIGINALS.lock() {
			o.push((specs[i].target, base + tramp * 4));
		}
		let mut c = Code(Vec::new());
		c.abs_jump(base + stub * 4);
		patches.push((specs[i].target, c.0.iter().flat_map(|w| w.to_le_bytes()).collect()));
	}
	for (target, err) in unsafe { write_code_many(&mut patches) } {
		if let Some(&(i, ..)) = placed.iter().find(|p| specs[p.0].target == target) {
			results[i] = Err(err);
		}
	}
	results
}

/// [`write_code`] for many patches: one protect/unprotect per run of pages.
/// Returns the patches that failed.
unsafe fn write_code_many(patches: &mut [(usize, Vec<u8>)]) -> Vec<(usize, HookError)> {
	let ps = page_size();
	patches.sort_by_key(|p| p.0);
	let mut failed = vec![];
	let mut i = 0;
	while i < patches.len() {
		// group patches whose pages touch
		let start = patches[i].0 & !(ps - 1);
		let mut end = (patches[i].0 + patches[i].1.len()).next_multiple_of(ps);
		let mut j = i + 1;
		while j < patches.len() && (patches[j].0 & !(ps - 1)) <= end {
			end = end.max((patches[j].0 + patches[j].1.len()).next_multiple_of(ps));
			j += 1;
		}
		unsafe {
			let task = mach_task_self_;
			let kr = mach_vm_protect(task, start as u64, (end - start) as u64, 0, VM_PROT_READ | VM_PROT_WRITE | VM_PROT_COPY);
			if kr != 0 {
				failed.extend(patches[i..j].iter().map(|p| (p.0, HookError::Mem("mach_vm_protect(RW|COPY)", kr))));
			} else {
				for (addr, bytes) in &patches[i..j] {
					std::ptr::copy_nonoverlapping(bytes.as_ptr(), *addr as *mut u8, bytes.len());
				}
				let kr = mach_vm_protect(task, start as u64, (end - start) as u64, 0, VM_PROT_READ | VM_PROT_EXECUTE);
				if kr != 0 {
					failed.extend(patches[i..j].iter().map(|p| (p.0, HookError::Mem("mach_vm_protect(RX)", kr))));
				}
				sys_icache_invalidate(start as *mut _, end - start);
			}
		}
		i = j;
	}
	failed
}

/// Read `len` bytes of this process's memory without faulting on unmapped
/// pages (uses `mach_vm_read_overwrite`). For discovery, not hot paths.
pub fn safe_read(addr: usize, out: &mut [u8]) -> bool {
	unsafe extern "C" {
		fn mach_vm_read_overwrite(task: u32, addr: u64, size: u64, data: u64, outsize: *mut u64) -> i32;
	}
	let mut n = 0u64;
	let kr = unsafe { mach_vm_read_overwrite(mach_task_self_, addr as u64, out.len() as u64, out.as_mut_ptr() as u64, &mut n) };
	kr == 0 && n as usize == out.len()
}

/// The VM region containing `addr`: (start, size). macOS only.
pub fn vm_region(addr: usize) -> Option<(usize, usize)> {
	unsafe extern "C" {
		fn mach_vm_region(task: u32, address: *mut u64, size: *mut u64, flavor: i32, info: *mut i32, count: *mut u32, object: *mut u32) -> i32;
	}
	const VM_REGION_BASIC_INFO_64: i32 = 9;
	let (mut a, mut sz) = (addr as u64, 0u64);
	let mut info = [0i32; 16];
	let mut count = 9u32;
	let mut obj = 0u32;
	let kr = unsafe {
		mach_vm_region(
			mach_task_self_,
			&mut a,
			&mut sz,
			VM_REGION_BASIC_INFO_64,
			info.as_mut_ptr(),
			&mut count,
			&mut obj,
		)
	};
	(kr == 0 && (a as usize) <= addr && addr < (a + sz) as usize).then_some((a as usize, sz as usize))
}
