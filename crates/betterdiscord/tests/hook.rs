//! Inline hooks on real code in this test process: every relocatable kind of
//! instruction in the first 16 bytes, taken and not taken.
#![cfg(all(target_vendor = "apple", target_arch = "aarch64"))]

use betterdiscord::hook;
use std::sync::atomic::{AtomicUsize, Ordering};

// Each function returns 9 when its branch (in the first 16 bytes) is taken,
// else 7. Padded so the next function never starts within 16 bytes.
std::arch::global_asm!(
	".text",
	".p2align 4",
	".globl _bdt_cbz",
	"_bdt_cbz:",
	"cbz x0, 1f",
	"mov x0, #7",
	"nop",
	"nop",
	"ret",
	"1: mov x0, #9",
	"ret",
	".p2align 4",
	".globl _bdt_tbz",
	"_bdt_tbz:",
	"nop",
	"tbz x0, #0, 1f",
	"mov x0, #7",
	"nop",
	"ret",
	"1: mov x0, #9",
	"ret",
	".p2align 4",
	".globl _bdt_bcond",
	"_bdt_bcond:",
	"cmp x0, #0",
	"b.eq 1f",
	"mov x0, #7",
	"nop",
	"ret",
	"1: mov x0, #9",
	"ret",
	".p2align 4",
	".globl _bdt_adr",
	"_bdt_adr:",
	"adr x1, 2f",
	"ldr x0, [x1]",
	"nop",
	"nop",
	"ret",
	".p2align 3",
	"2: .quad 42",
	// around_many: 40 functions, 32 bytes apart (several per page); each returns x0 + 1
	".p2align 5",
	".rept 40",
	"add x0, x0, #1",
	"nop",
	"nop",
	"nop",
	"ret",
	".p2align 5",
	".endr",
	".globl _bdt_batch_end",
	"_bdt_batch_end:",
	"ret",
);

unsafe extern "C" {
	fn bdt_cbz(x: u64) -> u64;
	fn bdt_tbz(x: u64) -> u64;
	fn bdt_bcond(x: u64) -> u64;
	fn bdt_adr(x: u64) -> u64;
	fn bdt_batch_end();
}

static PRE: AtomicUsize = AtomicUsize::new(0);
static POST: AtomicUsize = AtomicUsize::new(0);

fn pre(_: &mut hook::Regs, _: usize) {
	PRE.fetch_add(1, Ordering::Relaxed);
}
fn post(_: usize, _: usize) {
	POST.fetch_add(1, Ordering::Relaxed);
}

#[test]
fn around_relocates_branches_in_the_patched_bytes() {
	// keep calls opaque so they go through the patched code
	let call = |f: unsafe extern "C" fn(u64) -> u64, x: u64| unsafe { std::hint::black_box(f)(std::hint::black_box(x)) };
	let fs: [(unsafe extern "C" fn(u64) -> u64, &str); 3] = [(bdt_cbz, "cbz"), (bdt_tbz, "tbz"), (bdt_bcond, "b.cond")];
	for (f, name) in fs {
		assert_eq!((call(f, 0), call(f, 1)), (9, 7), "{name} before hooking");
		unsafe { hook::around(f as usize, Some(pre), post, 0) }.unwrap_or_else(|e| panic!("{name}: {e}"));
		let before = PRE.load(Ordering::Relaxed);
		assert_eq!(call(f, 0), 9, "{name}: taken");
		assert_eq!(call(f, 1), 7, "{name}: not taken");
		assert_eq!(PRE.load(Ordering::Relaxed) - before, 2, "{name}: pre ran");
	}
	assert_eq!(call(bdt_adr, 0), 42);
	unsafe { hook::around(bdt_adr as usize, Some(pre), post, 0) }.unwrap();
	assert_eq!(call(bdt_adr, 0), 42, "adr");
	assert!(POST.load(Ordering::Relaxed) >= 7);
}

static BATCH_PRE: AtomicUsize = AtomicUsize::new(0);
static BATCH_POST: AtomicUsize = AtomicUsize::new(0);
fn batch_pre(_: &mut hook::Regs, user: usize) {
	BATCH_PRE.fetch_add(user, Ordering::Relaxed);
}
fn batch_post(_: usize, user: usize) {
	BATCH_POST.fetch_add(user, Ordering::Relaxed);
	// each fixture returns its argument + 1 (called with 1); counted, since
	// a panic here is caught by the hook
	if hook::last_return() != 2 {
		BAD_RETURN.fetch_add(1, Ordering::Relaxed);
	}
}
static BAD_RETURN: AtomicUsize = AtomicUsize::new(0);

#[test]
fn around_many_hooks_every_target_in_one_go() {
	// the 40 functions right before `bdt_batch_end`, 32 bytes apart
	let end = bdt_batch_end as usize;
	let fns: Vec<usize> = (0..40).map(|i| end - (40 - i) * 32).collect();
	let call = |f: usize, x: u64| unsafe {
		let f: unsafe extern "C" fn(u64) -> u64 = std::mem::transmute(f);
		std::hint::black_box(f)(std::hint::black_box(x))
	};
	for &f in &fns {
		assert_eq!(call(f, 1), 2, "fixture");
	}
	let specs: Vec<hook::AroundSpec> = fns
		.iter()
		.enumerate()
		.map(|(i, &f)| hook::AroundSpec {
			target: f,
			pre: Some(batch_pre),
			post: batch_post,
			user: i + 1,
		})
		.collect();
	let res = unsafe { hook::around_many(&specs) };
	assert!(
		res.iter().all(|r| r.is_ok()),
		"{:?}",
		res.iter().filter_map(|r| r.as_ref().err()).collect::<Vec<_>>()
	);
	for &f in &fns {
		assert_eq!(call(f, 1), 2, "original still runs");
	}
	// each hook saw its own user data: sum 1..=40
	assert_eq!(BATCH_PRE.load(Ordering::Relaxed), 820);
	assert_eq!(BATCH_POST.load(Ordering::Relaxed), 820);
	assert_eq!(BAD_RETURN.load(Ordering::Relaxed), 0, "post-hooks see the return value");
}

// A leaf that leaves x9 and v16 alone, and a caller that relies on that (as
// LLVM's inter-procedural register allocation lets callers of such a leaf
// do): it returns x9 + v16's low lane after the call, 5 + 7 = 12 when both
// survive.
std::arch::global_asm!(
	".text",
	".p2align 5",
	".globl _bdt_ipra_leaf",
	"_bdt_ipra_leaf:",
	"add x0, x0, #1",
	"nop",
	"nop",
	"nop",
	"ret",
	".p2align 5",
	".globl _bdt_ipra_leaf2",
	"_bdt_ipra_leaf2:",
	"add x0, x0, #1",
	"nop",
	"nop",
	"nop",
	"ret",
	".p2align 5",
	".globl _bdt_ipra_caller",
	"_bdt_ipra_caller:",
	"stp x29, x30, [sp, #-16]!",
	"mov x29, sp",
	"mov x9, #5",
	"mov x10, #7",
	"fmov d16, x10",
	"blr x0",
	"fmov x10, d16",
	"add x0, x9, x10",
	"ldp x29, x30, [sp], #16",
	"ret",
);

unsafe extern "C" {
	fn bdt_ipra_leaf(x: u64) -> u64;
	fn bdt_ipra_leaf2(x: u64) -> u64;
	fn bdt_ipra_caller(f: unsafe extern "C" fn(u64) -> u64) -> u64;
}

/// Clobbers what a Rust callback is free to clobber.
fn clobber() {
	unsafe { std::arch::asm!("mov x9, #0", "mov x10, #0", "movi v16.2d, #0", out("x9") _, out("x10") _, out("v16") _) };
}
fn clobber_pre(_: &mut hook::Regs, _: usize) {
	clobber();
}
fn clobber_post(_: usize, _: usize) {
	clobber();
}

#[test]
fn hooks_keep_registers_callers_may_rely_on() {
	let run = |f: unsafe extern "C" fn(u64) -> u64| unsafe { bdt_ipra_caller(std::hint::black_box(f)) };
	assert_eq!(run(bdt_ipra_leaf), 12, "unhooked");
	unsafe { hook::probe(bdt_ipra_leaf as usize, clobber_pre, 0) }.unwrap();
	assert_eq!(run(bdt_ipra_leaf), 12, "probe");
	unsafe { hook::around(bdt_ipra_leaf2 as usize, Some(clobber_pre), clobber_post, 0) }.unwrap();
	assert_eq!(run(bdt_ipra_leaf2), 12, "around");
}

std::arch::global_asm!(
	".text",
	".p2align 5",
	".globl _bdt_twice",
	"_bdt_twice:",
	"add x0, x0, #3",
	"nop",
	"nop",
	"nop",
	"ret",
);

unsafe extern "C" {
	fn bdt_twice(x: u64) -> u64;
}

static TWICE: AtomicUsize = AtomicUsize::new(0);
fn twice_pre(_: &mut hook::Regs, user: usize) {
	TWICE.fetch_add(user, Ordering::Relaxed);
}
fn twice_post(_: usize, _: usize) {
	TWICE.fetch_add(100, Ordering::Relaxed);
}

#[test]
fn a_function_can_be_hooked_twice() {
	let call = |x: u64| unsafe { std::hint::black_box(bdt_twice as unsafe extern "C" fn(u64) -> u64)(x) };
	unsafe { hook::probe(bdt_twice as usize, twice_pre, 1) }.unwrap();
	unsafe { hook::around(bdt_twice as usize, Some(twice_pre), twice_post, 10) }.unwrap();
	assert_eq!(call(4), 7);
	// both hooks ran, once each
	assert_eq!(TWICE.load(Ordering::Relaxed), 111);
	let r = unsafe {
		hook::around_many(&[hook::AroundSpec {
			target: bdt_twice as usize,
			pre: Some(twice_pre),
			post: twice_post,
			user: 1000,
		}])
	};
	assert!(r[0].is_ok());
	assert_eq!(call(4), 7);
	// the newest hook runs first, then chains to the earlier ones
	assert_eq!(TWICE.load(Ordering::Relaxed), 111 + 1000 + 10 + 1 + 100 + 100);
}

std::arch::global_asm!(
	".text",
	".p2align 5",
	".globl _bdt_double_it",
	"_bdt_double_it:",
	"fadd d0, d0, d0",
	"nop",
	"nop",
	"nop",
	"ret",
);

unsafe extern "C" {
	fn bdt_double_it(x: f64) -> f64;
}

fn halve_result(_: usize, _: usize) {
	// what it returned, replaced: the caller sees this one
	hook::set_return_f64(hook::return_f64() + 0.5);
}

#[test]
fn a_post_hook_can_change_a_float_result() {
	let call = |x: f64| unsafe { std::hint::black_box(bdt_double_it as unsafe extern "C" fn(f64) -> f64)(x) };
	assert_eq!(call(2.0), 4.0);
	unsafe { hook::around(bdt_double_it as usize, None, halve_result, 0) }.unwrap();
	assert_eq!(call(2.0), 4.5);
	assert_eq!(call(10.0), 20.5);
}
