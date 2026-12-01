//! Native view hierarchy for the inspector (AppKit, main thread only).

use betterdiscord::apple::objc::{self, Id, Imp, Sel};
use betterdiscord::msg;
use devtools_protocol::{ViewNode, WindowNode};
use std::ffi::c_void;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CGRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}
impl CGRect {
    fn arr(self) -> [f64; 4] {
        [self.x, self.y, self.w, self.h]
    }
}

const MAX_DEPTH: usize = 64;
const MAX_NODES: usize = 20_000;
const HIGHLIGHT_ID: &str = "app.betterdiscord.inspector-highlight";

unsafe fn windows() -> Vec<Id> {
    unsafe {
        let app: Id = msg!(objc::class("NSApplication"), "sharedApplication"; -> Id);
        let arr: Id = msg!(app, "windows"; -> Id);
        let n: usize = msg!(arr, "count"; -> usize);
        (0..n).map(|i| msg!(arr, "objectAtIndex:", i => usize; -> Id)).collect()
    }
}

unsafe fn root_view(window: Id) -> Id {
    unsafe {
        let content: Id = msg!(window, "contentView"; -> Id);
        if content.is_null() {
            return content;
        }
        let sup: Id = msg!(content, "superview"; -> Id);
        if sup.is_null() { content } else { sup }
    }
}

unsafe fn subviews(v: Id) -> Vec<Id> {
    unsafe {
        let arr: Id = msg!(v, "subviews"; -> Id);
        let n: usize = msg!(arr, "count"; -> usize);
        (0..n).map(|i| msg!(arr, "objectAtIndex:", i => usize; -> Id)).collect()
    }
}

unsafe fn node(v: Id, depth: usize, budget: &mut usize) -> ViewNode {
    unsafe {
        *budget = budget.saturating_sub(1);
        let layer: Id = msg!(v, "layer"; -> Id);
        let ident: Id = msg!(v, "identifier"; -> Id);
        let children = if depth < MAX_DEPTH && *budget > 0 {
            subviews(v).into_iter().map(|c| node(c, depth + 1, budget)).collect()
        } else {
            vec![]
        };
        ViewNode {
            id: v as u64,
            class: objc::class_name(objc::object_getClass(v)),
            frame: msg!(v, "frame"; -> CGRect).arr(),
            hidden: msg!(v, "isHidden"; -> bool),
            flipped: msg!(v, "isFlipped"; -> bool),
            layer_class: (!layer.is_null()).then(|| objc::class_name(objc::object_getClass(layer))),
            identifier: objc::nsstring_to_string(ident),
            children,
        }
    }
}

pub fn tree() -> Vec<WindowNode> {
    objc::on_main(|| unsafe {
        let mut budget = MAX_NODES;
        windows()
            .into_iter()
            .filter(|&w| !root_view(w).is_null())
            .map(|w| WindowNode {
                id: w as u64,
                title: objc::nsstring_to_string(msg!(w, "title"; -> Id)).unwrap_or_default(),
                frame: msg!(w, "frame"; -> CGRect).arr(),
                key: msg!(w, "isKeyWindow"; -> bool),
                root: node(root_view(w), 0, &mut budget),
            })
            .collect()
    })
}

/// Find a live view by id (never dereference ids from the wire directly).
unsafe fn find(id: u64) -> Option<(Id, Id)> {
    unsafe fn walk(v: Id, id: u64, depth: usize) -> bool {
        unsafe { v as u64 == id || (depth < MAX_DEPTH && subviews(v).into_iter().any(|c| walk(c, id, depth + 1))) }
    }
    unsafe {
        for w in windows() {
            let root = root_view(w);
            if !root.is_null() && walk(root, id, 0) {
                return Some((w, id as Id));
            }
        }
    }
    None
}

#[repr(C)]
struct CGPoint {
    _x: f64,
    _y: f64,
}

extern "C" fn hit_test_none(_this: Id, _cmd: Sel, _p: CGPoint) -> Id {
    std::ptr::null_mut()
}

unsafe fn clear_highlights() {
    unsafe {
        for w in windows() {
            let root = root_view(w);
            if root.is_null() {
                continue;
            }
            for sv in subviews(root) {
                let ident = objc::nsstring_to_string(msg!(sv, "identifier"; -> Id));
                if ident.as_deref() == Some(HIGHLIGHT_ID) {
                    msg!(sv, "removeFromSuperview"; -> ());
                }
            }
        }
    }
}

/// Draw a click-through overlay over view `id` (or clear with `None`).
pub fn highlight(id: Option<u64>) -> Result<(), String> {
    objc::on_main(|| unsafe {
        clear_highlights();
        let Some(id) = id else { return Ok(()) };
        let (window, view) = find(id).ok_or("view not found (tree changed?)")?;
        let root = root_view(window);
        let bounds: CGRect = msg!(view, "bounds"; -> CGRect);
        let in_window: CGRect = msg!(view, "convertRect:toView:", bounds => CGRect, std::ptr::null_mut::<c_void>() => Id; -> CGRect);
        let in_root: CGRect = msg!(root, "convertRect:fromView:", in_window => CGRect, std::ptr::null_mut::<c_void>() => Id; -> CGRect);

        // hitTest:(NSPoint) -> nil, so the overlay never eats clicks
        let cls = objc::subclass("BDInspectorHighlightView", "NSView", &[("hitTest:", hit_test_none as Imp, "@32@0:8{CGPoint=dd}16")]);
        let ov: Id = msg!(cls, "alloc"; -> Id);
        let ov: Id = msg!(ov, "initWithFrame:", in_root => CGRect; -> Id);
        msg!(ov, "setWantsLayer:", true => bool; -> ());
        let layer: Id = msg!(ov, "layer"; -> Id);
        let blue: Id = msg!(objc::class("NSColor"), "colorWithSRGBRed:green:blue:alpha:",
            0.227f64 => f64, 0.443f64 => f64, 0.757f64 => f64, 1.0f64 => f64; -> Id);
        let fill: Id = msg!(blue, "colorWithAlphaComponent:", 0.18f64 => f64; -> Id);
        msg!(layer, "setBorderWidth:", 2.0f64 => f64; -> ());
        msg!(layer, "setBorderColor:", msg!(blue, "CGColor"; -> *const c_void) => *const c_void; -> ());
        msg!(layer, "setBackgroundColor:", msg!(fill, "CGColor"; -> *const c_void) => *const c_void; -> ());
        msg!(ov, "setIdentifier:", objc::nsstring(HIGHLIGHT_ID) => Id; -> ());
        msg!(root, "addSubview:", ov => Id; -> ());
        msg!(ov, "release"; -> ());
        Ok(())
    })
}
