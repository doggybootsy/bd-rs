//! Byte/pattern/pointer scanning over memory ranges.
//!
//! All functions take a slice plus the runtime address of its first byte and
//! return runtime addresses, so they work the same on loaded images (any OS)
//! and on files mapped for offline analysis.

use memchr::memmem;

/// IDA-style byte pattern: `"FD 7B ?? A9 ?? ?? 00 91"`.
#[derive(Debug, Clone)]
pub struct Pattern {
    bytes: Vec<Option<u8>>,
}

impl Pattern {
    pub fn parse(s: &str) -> Result<Self, String> {
        let bytes = s
            .split_whitespace()
            .map(|t| match t {
                "?" | "??" => Ok(None),
                h => u8::from_str_radix(h, 16).map(Some).map_err(|e| format!("bad byte {h:?}: {e}")),
            })
            .collect::<Result<Vec<_>, _>>()?;
        if bytes.iter().all(Option::is_none) {
            return Err("pattern is all wildcards".into());
        }
        Ok(Pattern { bytes })
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    fn matches_at(&self, hay: &[u8], i: usize) -> bool {
        hay.len() >= i + self.bytes.len()
            && self.bytes.iter().zip(&hay[i..]).all(|(p, b)| p.is_none_or(|p| p == *b))
    }

    /// All matches. Uses the longest literal run as a memmem anchor.
    pub fn scan(&self, hay: &[u8], base: usize) -> Vec<usize> {
        // find longest run of concrete bytes
        let (mut best, mut cur_start, mut best_len) = (0, 0, 0);
        for (i, b) in self.bytes.iter().enumerate() {
            if b.is_none() {
                cur_start = i + 1;
            } else if i + 1 - cur_start > best_len {
                best = cur_start;
                best_len = i + 1 - cur_start;
            }
        }
        let anchor: Vec<u8> = self.bytes[best..best + best_len].iter().map(|b| b.unwrap()).collect();
        memmem::find_iter(hay, &anchor)
            .filter_map(|pos| pos.checked_sub(best))
            .filter(|&start| self.matches_at(hay, start))
            .map(|start| base + start)
            .collect()
    }
}

/// All occurrences of `needle`.
pub fn find_bytes(hay: &[u8], base: usize, needle: &[u8]) -> Vec<usize> {
    memmem::find_iter(hay, needle).map(|p| base + p).collect()
}

/// All 8-byte-aligned pointer-sized values equal to `target`.
pub fn find_pointers(hay: &[u8], base: usize, target: usize) -> Vec<usize> {
    let needle = (target as u64).to_le_bytes();
    memmem::find_iter(hay, &needle)
        .filter(|p| (base + p) % 8 == 0)
        .map(|p| base + p)
        .collect()
}
