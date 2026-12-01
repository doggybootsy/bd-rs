//! Layout discovery for GPUI's id types, run against the reference builds.
#![cfg(all(target_vendor = "apple", target_arch = "aarch64"))]

mod common;

use betterdiscord::apple::symbols::SymbolTable;
use betterdiscord::gpui_abi::*;

const SHARED_FMT: &str = "<gpui_shared_string::SharedString as core::fmt::Display>::fmt";
const GLOBAL_FMT: &str = "<gpui::element::GlobalElementId as core::fmt::Display>::fmt";
const ID_FMT: &str = "<gpui::window::ElementId as core::fmt::Display>::fmt";

#[test]
fn id_layouts_are_derived_on_every_build() {
    for build in ["2208", "2233"] {
        let Some(bin) = common::binary(build) else { continue };
        let (trie, starts) = common::load_from(&bin).unwrap();
        let syms = SymbolTable::for_names(&trie, &[SHARED_FMT, GLOBAL_FMT, ID_FMT]).unwrap();
        // file offsets == offsets from the header for __TEXT
        let code = |a: usize, out: &mut [u8]| bin.get(a..a + out.len()).map(|s| out.copy_from_slice(s)).is_some();
        let len = |f: usize| starts[starts.binary_search(&f).unwrap() + 1] - f;
        let shared = syms.unique(SHARED_FMT).unwrap();
        let global = syms.unique(GLOBAL_FMT).unwrap();
        let id = syms.unique(ID_FMT).unwrap();

        let s = shared_string_abi(&code, shared).unwrap_or_else(|e| panic!("{build}: {e}"));
        let g = global_id_abi(&code, global, len(global)).unwrap_or_else(|e| panic!("{build}: {e}"));
        let e = element_id_abi(&code, id, len(id), shared, g.stride).unwrap_or_else(|e| panic!("{build}: {e}"));
        eprintln!("{build}: {s:?}\n{build}: {g:?}\n{build}: {e:?}");

        // what the disassembly shows for both builds (skills/find-gpui-views.md)
        assert_eq!((s.inline_max, s.static_tag, s.ptr_off, s.arc_data, s.size), (0x17, 0x18, 8, 16, 24));
        assert_eq!((g.data_off, g.stride), (16, 40));
        assert_eq!((e.name_tag, e.name_off), (2, 8));
        assert_eq!((e.int_tag, e.int_off), (1, 8));
        assert_eq!((e.named_int_tag, e.named_int_name_off, e.named_int_int_off), (5, 16, 8));
    }
}

#[test]
fn decode_values() {
    let s = SharedStringAbi { inline_max: 0x17, inline_off: 1, static_tag: 0x18, ptr_off: 8, arc_data: 16, size: 24 };
    let mut b = [0u8; 24];
    b[0] = 5;
    b[1..6].copy_from_slice(b"hello");
    assert_eq!(s.classify(&b), Some(StrRef::Inline(b"hello")));
    b[0] = 0x18;
    b[8..16].copy_from_slice(&0x1000usize.to_le_bytes());
    b[16..24].copy_from_slice(&7usize.to_le_bytes());
    assert_eq!(s.classify(&b), Some(StrRef::Static { ptr: 0x1000, len: 7 }));
    b[0] = 0x19;
    assert_eq!(s.classify(&b), Some(StrRef::Arc { ptr: 0x1010, len: 7 }));
    b[16..24].copy_from_slice(&1_000_000usize.to_le_bytes());
    assert_eq!(s.classify(&b), None, "absurd lengths are rejected");

    let e = ElementIdAbi { size: 40, name_tag: 2, name_off: 8, int_tag: 1, int_off: 8, named_int_tag: 5, named_int_name_off: 16, named_int_int_off: 8, variants: 10 };
    let mut id = [0u8; 40];
    id[0] = 5;
    id[8..16].copy_from_slice(&42u64.to_le_bytes());
    id[16] = 3;
    id[17..20].copy_from_slice(b"row");
    assert_eq!(e.classify(&s, &id), Some(RawId::NamedInteger(StrRef::Inline(b"row"), 42)));
    id[0] = 1;
    assert_eq!(e.classify(&s, &id), Some(RawId::Integer(42)));
    id[0] = 4;
    assert_eq!(e.classify(&s, &id), Some(RawId::Other(4)));
    id[0] = 12;
    assert_eq!(e.classify(&s, &id), None, "unknown tag");
}

/// Hook targets are patched in their first 16 bytes; nothing may branch into
/// bytes 4..16 (it would run the patch's embedded address as code).
#[test]
fn nothing_branches_into_patched_bytes() {
    use betterdiscord::arm64::{decode_b, decode_cond19, decode_tb};
    let types = [
        "gpui::elements::div::Div",
        "gpui::elements::text::StyledText",
        "gpui::elements::text::InteractiveText",
        "&str",
        "gpui_shared_string::SharedString",
        "gpui::elements::img::Img",
        "gpui::elements::svg::Svg",
        "gpui::elements::anchored::Anchored",
        "gpui::elements::deferred::Deferred",
        "gpui::elements::surface::Surface",
        "gpui::view::ViewElement<gpui::view::AnyView>",
    ];
    let mut names: Vec<String> = vec![
        "<gpui::window::Window>::draw".into(),
        "<gpui::elements::div::GroupHitboxes>::push".into(),
        "<gpui::elements::div::Div as gpui::element::Element>::paint".into(),
    ];
    for t in types {
        for m in ["request_layout", "prepaint"] {
            names.push(format!("<{t} as gpui::element::Element>::{m}"));
        }
    }
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    for build in ["2233", "2208"] {
        let Some(bin) = common::binary(build) else { continue };
        let (trie, starts) = common::load_from(&bin).unwrap();
        let syms = SymbolTable::for_names(&trie, &refs).unwrap();
        let len = |a: usize| starts.get(starts.binary_search(&a).ok()? + 1).map(|n| n - a);
        // the runtime skips functions shorter than the patch
        let mut ranges: Vec<(usize, usize, &str)> =
            refs.iter().filter_map(|n| syms.unique(n).ok().map(|a| (a, *n))).filter(|(a, _)| len(*a).is_some_and(|l| l >= 16)).map(|(a, n)| (a + 4, a + 16, n)).collect();
        ranges.sort();
        let text = text_range(&bin);
        let mut bad = vec![];
        for pc in (text.0..text.1).step_by(4) {
            let i = u32::from_le_bytes(bin[pc..pc + 4].try_into().unwrap());
            let t = decode_b(i, pc).map(|x| x.1).or_else(|| decode_cond19(i, pc)).or_else(|| decode_tb(i, pc));
            if let Some(t) = t {
                if let Some(r) = ranges.iter().find(|r| t >= r.0 && t < r.1) {
                    bad.push(format!("{pc:#x} -> {t:#x} ({})", r.2));
                }
            }
        }
        assert!(bad.is_empty(), "{build}: {bad:#?}");
    }
}

fn text_range(bin: &[u8]) -> (usize, usize) {
    let ncmds = common::u32_at(bin, 16) as usize;
    let mut p = 32;
    for _ in 0..ncmds {
        let (cmd, size) = (common::u32_at(bin, p), common::u32_at(bin, p + 4) as usize);
        if cmd == 0x19 {
            let nsects = common::u32_at(bin, p + 64) as usize;
            for s in 0..nsects {
                let sp = p + 72 + s * 80;
                if &bin[sp..sp + 6] == b"__text" {
                    let size = u64::from_le_bytes(bin[sp + 40..sp + 48].try_into().unwrap()) as usize;
                    let off = common::u32_at(bin, sp + 48) as usize;
                    return (off, off + size);
                }
            }
        }
        p += size;
    }
    panic!("no __text");
}
