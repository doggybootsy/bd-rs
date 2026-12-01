//! Reference builds from `phoenix-builds/` (tests skip when missing).
#![allow(dead_code)]
use std::path::PathBuf;

pub fn binary(build: &str) -> Option<Vec<u8>> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../phoenix-builds/{build}.app/Contents/MacOS/Discord"));
    std::fs::read(p).ok()
}

pub fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

/// (export trie, function starts as offsets from the header)
pub fn load(build: &str) -> Option<(Vec<u8>, Vec<usize>)> {
    let bin = binary(build)?;
    load_from(&bin)
}

/// (export trie, function starts as offsets from the header) of `bin`
pub fn load_from(bin: &[u8]) -> Option<(Vec<u8>, Vec<usize>)> {
    let ncmds = u32_at(&bin, 16) as usize;
    let mut p = 32;
    let (mut trie, mut fs) = (None, None);
    for _ in 0..ncmds {
        let (cmd, size) = (u32_at(&bin, p), u32_at(&bin, p + 4) as usize);
        let data = (u32_at(&bin, p + 8) as usize, u32_at(&bin, p + 12) as usize);
        match cmd {
            0x8000_0033 => trie = Some(data),
            0x26 => fs = Some(data),
            _ => {}
        }
        p += size;
    }
    let (to, tl) = trie?;
    let (fo, fl) = fs?;
    // function starts: uleb deltas from __TEXT (= header, offset 0)
    let mut starts = vec![];
    let (mut a, mut i) = (0usize, fo);
    while i < fo + fl {
        let (mut v, mut s) = (0usize, 0);
        loop {
            let b = bin[i];
            i += 1;
            v |= ((b & 0x7f) as usize) << s;
            s += 7;
            if b < 0x80 {
                break;
            }
        }
        if v == 0 {
            break;
        }
        a += v;
        starts.push(a);
    }
    Some((bin[to..to + tl].to_vec(), starts))
}

