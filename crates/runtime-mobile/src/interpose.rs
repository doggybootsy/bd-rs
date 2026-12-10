//! dyld `__interpose` tuples for the dev keychain shim (see the desktop
//! runtime's `interpose.rs`; same replacements, minus the ObjC hook).

use betterdiscord::apple::keychain;
use core_foundation_sys::base::{CFRelease, CFTypeRef};
use core_foundation_sys::dictionary::CFDictionaryRef;
use core_foundation_sys::error::CFErrorRef;
use std::ffi::c_void;

type OSStatus = i32;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
	fn SecItemAdd(attrs: CFDictionaryRef, result: *mut CFTypeRef) -> OSStatus;
	fn SecItemCopyMatching(query: CFDictionaryRef, result: *mut CFTypeRef) -> OSStatus;
	fn SecItemUpdate(query: CFDictionaryRef, attrs: CFDictionaryRef) -> OSStatus;
	fn SecItemDelete(query: CFDictionaryRef) -> OSStatus;
	fn SecKeyCreateRandomKey(params: CFDictionaryRef, error: *mut CFErrorRef) -> *mut c_void;
}

unsafe extern "C" fn bd_sec_item_add(a: CFDictionaryRef, r: *mut CFTypeRef) -> OSStatus {
	unsafe { keychain::item_add(a, r).unwrap_or_else(|| SecItemAdd(a, r)) }
}
unsafe extern "C" fn bd_sec_item_copy_matching(q: CFDictionaryRef, r: *mut CFTypeRef) -> OSStatus {
	unsafe { keychain::copy_matching(q, r).unwrap_or_else(|| SecItemCopyMatching(q, r)) }
}
unsafe extern "C" fn bd_sec_item_update(q: CFDictionaryRef, a: CFDictionaryRef) -> OSStatus {
	unsafe { keychain::update(q, a).unwrap_or_else(|| SecItemUpdate(q, a)) }
}
unsafe extern "C" fn bd_sec_item_delete(q: CFDictionaryRef) -> OSStatus {
	unsafe { keychain::delete(q).unwrap_or_else(|| SecItemDelete(q)) }
}
unsafe extern "C" fn bd_sec_key_create_random_key(p: CFDictionaryRef, e: *mut CFErrorRef) -> *mut c_void {
	unsafe {
		match keychain::sanitize_key_params(p) {
			Some(clean) => {
				let k = SecKeyCreateRandomKey(clean, e);
				CFRelease(clean as CFTypeRef);
				k
			}
			None => SecKeyCreateRandomKey(p, e),
		}
	}
}

#[repr(C)]
struct Interpose {
	replacement: *const (),
	original: *const (),
}
unsafe impl Sync for Interpose {}

#[used]
#[unsafe(link_section = "__DATA,__interpose")]
static INTERPOSE: [Interpose; 5] = [
	Interpose {
		replacement: bd_sec_item_add as *const (),
		original: SecItemAdd as *const (),
	},
	Interpose {
		replacement: bd_sec_item_copy_matching as *const (),
		original: SecItemCopyMatching as *const (),
	},
	Interpose {
		replacement: bd_sec_item_update as *const (),
		original: SecItemUpdate as *const (),
	},
	Interpose {
		replacement: bd_sec_item_delete as *const (),
		original: SecItemDelete as *const (),
	},
	Interpose {
		replacement: bd_sec_key_create_random_key as *const (),
		original: SecKeyCreateRandomKey as *const (),
	},
];
