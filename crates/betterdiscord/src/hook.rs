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
	Unsupported {
		at: usize,
		insn: u32,
	},
	TooSmall,
	Mem(&'static str, i32),
	/// the same target twice in one [`around_many`] batch (several names for
	/// one address, as in a build whose linker folded identical functions);
	/// hooking it again in a later call is fine (hooks chain)
	AlreadyHooked,
}

impl std::fmt::Display for HookError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			HookError::Unsupported { at, insn } => write!(f, "cannot relocate insn {insn:#010x} at {at:#x}"),
			HookError::TooSmall => write!(f, "function smaller than {PATCH_LEN} bytes"),
			HookError::Mem(what, code) => write!(f, "{what} failed ({code})"),
			HookError::AlreadyHooked => write!(f, "repeated in one batch"),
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
		if let Some(pre) = d.pre
			&& !quiet(d.user)
		{
			pre(&mut *regs, d.user & !HEARD_WHILE_MUTED);
		}
	});
}

/// A hook's `user` with this bit set still runs inside [`muted`] (the bit
/// is cleared in the `user` its callbacks get).
pub const HEARD_WHILE_MUTED: usize = 1 << 63;

thread_local! {
	static MUTED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Run `f` with this thread's hooks silent (pre, post and probe callbacks
/// skipped), except those installed with [`HEARD_WHILE_MUTED`]: BD calling
/// Phoenix's own code without seeing itself do it. A call that starts in
/// `f` returns in it, so no hook sees half a call.
pub fn muted<R>(f: impl FnOnce() -> R) -> R {
	struct Unmute;
	impl Drop for Unmute {
		fn drop(&mut self) {
			MUTED.with(|m| m.set(m.get() - 1));
		}
	}
	MUTED.with(|m| m.set(m.get() + 1));
	let _u = Unmute;
	f()
}

/// Whether this thread is inside [`muted`].
pub fn is_muted() -> bool {
	MUTED.with(|m| m.get()) != 0
}

#[inline]
fn quiet(user: usize) -> bool {
	user & HEARD_WHILE_MUTED == 0 && MUTED.with(|m| m.get()) != 0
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
		if !quiet(d.user) {
			(d.post)(first_arg, d.user & !HEARD_WHILE_MUTED);
		}
	});
}

#[unsafe(no_mangle)]
extern "C" fn bd_probe_dispatch(desc: *const ProbeDesc, regs: *mut Regs) {
	// never unwind into Phoenix's frames
	let _ = std::panic::catch_unwind(|| unsafe {
		let d = &*desc;
		if !quiet(d.user) {
			(d.cb)(&mut *regs, d.user & !HEARD_WHILE_MUTED);
		}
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

// ---------------------------------------------------------------- baked sites
//
// `bd patch` bakes a site into the executable for every function the
// runtime hooks (it learns them with a plan run, see [`plan_begin`]): the
// function's first [`SITE_LEN`] bytes jump to a dispatcher in the patcher's
// `__BD_TEXT` segment, which jumps to the pointer in the site's slot (in
// `__BD_DATA`) or, while that is 0, runs the function's relocated first
// instructions and continues after them. Hooking a baked site only stores
// the stub's address in its slot: Phoenix's code pages are never written.
// Targets without a site (hooks learned after the plan run, or an unbaked
// copy) fall back to patching the code here.

/// Bytes a baked site replaces at its target (`adrp x16; add x16; br x16`).
pub const SITE_LEN: usize = 12;
const SITES_MAGIC: &[u8; 8] = b"BDSITES1";
/// header: magic, count (u32), entry size (u32)
const SITES_HEADER: usize = 16;
/// entry: target, original, slot, dispatcher (u64 vmaddrs), original bytes [16]
const SITE_ENTRY: usize = 48;

#[derive(Clone, Copy)]
struct Site {
	target: usize,
	/// the relocated first instructions, then a jump back: the unhooked function
	original: usize,
	slot: usize,
	bytes: [u8; SITE_LEN],
}

static SITES: std::sync::OnceLock<Vec<Site>> = std::sync::OnceLock::new();

/// The baked sites of the main executable, sorted by target.
fn sites() -> &'static [Site] {
	SITES.get_or_init(|| {
		let Some(img) = crate::apple::image::Image::main() else { return vec![] };
		let Some(sec) = img.section("__BD_TEXT", "__bd_sites") else {
			return vec![];
		};
		let b = unsafe { std::slice::from_raw_parts(sec.addr as *const u8, sec.size) };
		if b.len() < SITES_HEADER || &b[..8] != SITES_MAGIC {
			tracing::warn!(target: "bd::hook", "__bd_sites has no header");
			return vec![];
		}
		let n = u32::from_le_bytes(b[8..12].try_into().unwrap()) as usize;
		let size = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
		if size < SITE_ENTRY || SITES_HEADER + n * size > b.len() {
			tracing::warn!(target: "bd::hook", n, size, "__bd_sites is malformed");
			return vec![];
		}
		let slid = |o: usize| (u64::from_le_bytes(b[o..o + 8].try_into().unwrap()) as isize + img.slide) as usize;
		let mut v: Vec<Site> = (0..n)
			.map(|i| {
				let e = SITES_HEADER + i * size;
				Site {
					target: slid(e),
					original: slid(e + 8),
					slot: slid(e + 16),
					bytes: b[e + 32..e + 32 + SITE_LEN].try_into().unwrap(),
				}
			})
			.collect();
		v.sort_by_key(|s| s.target);
		crate::status::set("hook.baked_sites", true, format!("{} sites baked into the executable", v.len()));
		v
	})
}

fn site(target: usize) -> Option<&'static Site> {
	let s = sites();
	s.binary_search_by_key(&target, |s| s.target).ok().map(|i| &s[i])
}

/// Hooks installed on a baked site / by patching code at runtime.
static BAKED_HOOKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static RUNTIME_HOOKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// (hooks that used a baked site, hooks that had to patch code at runtime)
pub fn hook_counts() -> (usize, usize) {
	use std::sync::atomic::Ordering::Relaxed;
	(BAKED_HOOKS.load(Relaxed), RUNTIME_HOOKS.load(Relaxed))
}

fn slot_cell(s: &Site) -> &'static std::sync::atomic::AtomicUsize {
	// SAFETY: the slot is an 8-byte aligned word in __BD_DATA (rw, zero-filled)
	unsafe { &*(s.slot as *const std::sync::atomic::AtomicUsize) }
}

/// Where a call to the baked site's function goes without the hook being
/// installed now: an earlier hook (hooks chain), else the original.
fn site_original(s: &Site) -> usize {
	match slot_cell(s).load(std::sync::atomic::Ordering::Acquire) {
		0 => s.original,
		prev => prev,
	}
}

/// Overlay the original bytes of baked sites onto `out` (read from `addr`),
/// so code analysis sees Phoenix's instructions, not the site jumps.
fn unbake(addr: usize, out: &mut [u8]) {
	let s = sites();
	if s.is_empty() {
		return;
	}
	let end = addr + out.len();
	let first = s.partition_point(|s| s.target + SITE_LEN <= addr);
	for site in s[first..].iter().take_while(|s| s.target < end) {
		for (i, &b) in site.bytes.iter().enumerate() {
			let a = site.target + i;
			if (addr..end).contains(&a) {
				out[a - addr] = b;
			}
		}
	}
}

// ---------------------------------------------------------------- plan run

/// Targets recorded instead of hooked (a plan run), unslid.
static PLAN: Mutex<Option<Vec<usize>>> = Mutex::new(None);

/// Start a plan run: from now on, hooking a target only records it (nothing
/// is patched, no stub is made). `bd patch` runs the clone once this way to
/// learn which functions to bake sites for.
pub fn plan_begin() {
	*PLAN.lock().unwrap_or_else(|e| e.into_inner()) = Some(vec![]);
}

/// End a plan run: the targets recorded (runtime addresses, deduplicated).
pub fn plan_end() -> Vec<usize> {
	let mut v = PLAN.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
	v.sort_unstable();
	v.dedup();
	v
}

/// In a plan run: record `target` and return true (the caller must not hook).
fn planned(target: usize) -> bool {
	match PLAN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
		Some(v) => {
			v.push(target);
			true
		}
		None => false,
	}
}

/// Build a trampoline that executes the first PATCH_LEN bytes of `target`
/// and continues at `target + PATCH_LEN` (for a baked site: its original).
unsafe fn make_trampoline(target: usize) -> Result<usize, HookError> {
	if let Some(s) = site(target) {
		return Ok(site_original(s));
	}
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
	use std::sync::atomic::Ordering::{Relaxed, Release};
	if let Some(s) = site(target) {
		slot_cell(s).store(to, Release);
		BAKED_HOOKS.fetch_add(1, Relaxed);
		return Ok(());
	}
	RUNTIME_HOOKS.fetch_add(1, Relaxed);
	tracing::debug!(target: "bd::hook", at = format_args!("{target:#x}"), "no baked site: patching code");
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
	if planned(target) {
		return Ok(target);
	}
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
	if planned(target) {
		return Ok(());
	}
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
	if planned(target) {
		return Ok(());
	}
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
/// relocated, or that repeats an earlier spec's, is skipped; the rest
/// are still installed).
///
/// # Safety
/// As [`around`], for every target. Targets must be at least [`PATCH_LEN`]
/// bytes apart.
pub unsafe fn around_many(specs: &[AroundSpec]) -> Vec<Result<(), HookError>> {
	if specs.iter().all(|sp| planned(sp.target)) {
		return specs.iter().map(|_| Ok(())).collect();
	}
	let _g = LOCK.lock();
	let mut code = Code(Vec::new());
	// (spec index, trampoline offset, stub offset, desc) in words
	let mut placed: Vec<(usize, usize, usize, *mut AroundDesc)> = vec![];
	let mut results: Vec<Result<(), HookError>> = specs.iter().map(|_| Ok(())).collect();
	let mut seen: std::collections::HashSet<usize> = std::collections::HashSet::new();
	for (i, sp) in specs.iter().enumerate() {
		if !seen.insert(sp.target) {
			results[i] = Err(HookError::AlreadyHooked);
			continue;
		}
		// a baked site needs no trampoline: its original is in the image
		let baked = site(sp.target);
		let t = match baked {
			Some(_) => Code(Vec::new()),
			None => match unsafe { trampoline_code(sp.target) } {
				Ok(t) => t,
				Err(e) => {
					results[i] = Err(e);
					continue;
				}
			},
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
		let target = specs[i].target;
		let original = match site(target) {
			Some(s) => site_original(s),
			None => base + tramp * 4,
		};
		unsafe { (*desc).original = original };
		if let Ok(mut o) = ORIGINALS.lock() {
			o.push((target, original));
		}
		if let Some(s) = site(target) {
			slot_cell(s).store(base + stub * 4, std::sync::atomic::Ordering::Release);
			BAKED_HOOKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
			continue;
		}
		RUNTIME_HOOKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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
	if out.is_empty() {
		return true;
	}
	// (memory this thread already found readable this frame: copied directly,
	// no system call; hooks read thousands of times per frame)
	if known_readable(addr, out.len()) {
		unsafe { std::ptr::copy_nonoverlapping(addr as *const u8, out.as_mut_ptr(), out.len()) };
		unbake(addr, out);
		return true;
	}
	let mut n = 0u64;
	let kr = unsafe { mach_vm_read_overwrite(mach_task_self_, addr as u64, out.len() as u64, out.as_mut_ptr() as u64, &mut n) };
	let ok = kr == 0 && n as usize == out.len();
	if ok {
		remember_readable(addr);
		unbake(addr, out);
	}
	ok
}

/// Bumped once per frame: readable regions are only trusted within one
/// frame (memory freed since may be unmapped).
static READABLE_EPOCH: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

thread_local! {
	/// (epoch, readable regions [start, end), next slot to replace)
	static READABLE: std::cell::Cell<(usize, [(usize, usize); 16], usize)> = const { std::cell::Cell::new((0, [(0, 0); 16], 0)) };
}

/// Forget which memory was readable (call at the start of every frame).
pub fn safe_read_new_frame() {
	READABLE_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

fn known_readable(addr: usize, len: usize) -> bool {
	let Some(end) = addr.checked_add(len) else { return false };
	let epoch = READABLE_EPOCH.load(std::sync::atomic::Ordering::Relaxed);
	READABLE.with(|c| {
		let (e, r, _) = c.get();
		e == epoch && r.iter().any(|&(s, t)| s <= addr && end <= t)
	})
}

/// After a successful read at `addr`: remember its region if it is plain
/// readable memory (not a guard or device region).
fn remember_readable(addr: usize) {
	let Some((start, size, prot)) = vm_region_prot(addr) else { return };
	const VM_PROT_READ: i32 = 1;
	if prot & VM_PROT_READ == 0 {
		return;
	}
	let epoch = READABLE_EPOCH.load(std::sync::atomic::Ordering::Relaxed);
	READABLE.with(|c| {
		let (e, mut r, mut next) = c.get();
		if e != epoch {
			r = [(0, 0); 16];
			next = 0;
		}
		r[next] = (start, start + size);
		c.set((epoch, r, (next + 1) % r.len()));
	});
}

/// [`vm_region`] with the region's current protection.
fn vm_region_prot(addr: usize) -> Option<(usize, usize, i32)> {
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
	(kr == 0 && (a as usize) <= addr && addr < (a + sz) as usize).then_some((a as usize, sz as usize, info[0]))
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
