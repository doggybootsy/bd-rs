//! Offline Mach-O reader for anchor work (`bd xref`): sections, function
//! starts and string → code cross-references in a Phoenix binary on disk.
//! Addresses are unslid vmaddrs, matching `llvm-objdump` output.

use anyhow::{Context, Result, bail};
use betterdiscord::arm64;

pub struct Section {
    pub seg: String,
    pub name: String,
    pub addr: u64,
    pub size: u64,
    pub offset: u32,
}

pub struct MachO {
    pub data: Vec<u8>,
    pub sections: Vec<Section>,
    pub function_starts: Vec<u64>,
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn fixed(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

impl MachO {
    pub fn open(path: &std::path::Path) -> Result<MachO> {
        let data = std::fs::read(path).with_context(|| format!("read {path:?}"))?;
        if u32_at(&data, 0) != 0xfeed_facf {
            bail!("not a thin 64-bit Mach-O");
        }
        let ncmds = u32_at(&data, 16);
        let mut off = 32;
        let (mut sections, mut text_vm, mut fstarts, mut linkedit) = (vec![], 0u64, None, None);
        for _ in 0..ncmds {
            let cmd = u32_at(&data, off);
            let size = u32_at(&data, off + 4) as usize;
            if cmd == 0x19 {
                let seg = fixed(&data[off + 8..off + 24]);
                let vmaddr = u64_at(&data, off + 24);
                let fileoff = u64_at(&data, off + 40);
                if seg == "__TEXT" {
                    text_vm = vmaddr;
                }
                if seg == "__LINKEDIT" {
                    linkedit = Some((vmaddr, fileoff));
                }
                let n = u32_at(&data, off + 64) as usize;
                for s in 0..n {
                    let so = off + 72 + s * 80;
                    sections.push(Section {
                        name: fixed(&data[so..so + 16]),
                        seg: fixed(&data[so + 16..so + 32]),
                        addr: u64_at(&data, so + 32),
                        size: u64_at(&data, so + 40),
                        offset: u32_at(&data, so + 48),
                    });
                }
            } else if cmd == 0x26 {
                fstarts = Some((u32_at(&data, off + 8) as usize, u32_at(&data, off + 12) as usize));
            }
            off += size;
        }
        let mut function_starts = vec![];
        if let (Some((o, n)), Some(_)) = (fstarts, linkedit) {
            let (mut addr, mut i) = (text_vm, o);
            while i < o + n {
                let (mut v, mut shift) = (0u64, 0);
                loop {
                    let b = data[i];
                    i += 1;
                    v |= ((b & 0x7f) as u64) << shift;
                    if b & 0x80 == 0 {
                        break;
                    }
                    shift += 7;
                }
                if v == 0 {
                    break;
                }
                addr += v;
                function_starts.push(addr);
            }
        }
        Ok(MachO { data, sections, function_starts })
    }

    pub fn section(&self, seg: &str, name: &str) -> Option<&Section> {
        self.sections.iter().find(|s| s.seg == seg && s.name == name)
    }

    pub fn bytes(&self, s: &Section) -> &[u8] {
        &self.data[s.offset as usize..s.offset as usize + s.size as usize]
    }

    pub fn function_containing(&self, addr: u64) -> Option<u64> {
        let i = self.function_starts.partition_point(|&s| s <= addr);
        (i > 0).then(|| self.function_starts[i - 1])
    }

    /// vmaddrs of `needle` in __TEXT data sections (not code).
    pub fn find_string(&self, needle: &[u8]) -> Vec<u64> {
        let mut out = vec![];
        for s in self.sections.iter().filter(|s| s.seg == "__TEXT" && s.name != "__text" && s.name != "__stubs") {
            for p in memchr::memmem::find_iter(self.bytes(s), needle) {
                out.push(s.addr + p as u64);
            }
        }
        out
    }

    /// (instruction, function start, referenced address) for every code
    /// reference into `[addr - slack, addr]` (fmt templates put a header
    /// before the literal, so a little slack is needed).
    pub fn code_refs(&self, addr: u64, slack: u64) -> Vec<(u64, u64, u64)> {
        let text = self.section("__TEXT", "__text").expect("__text");
        let code = self.bytes(text);
        let range = (addr.saturating_sub(slack)) as usize..(addr + 1) as usize;
        arm64::find_code_refs_in(code, text.addr as usize, range)
            .into_iter()
            .map(|(at, t)| (at as u64, self.function_containing(at as u64).unwrap_or(0), t as u64))
            .collect()
    }
}
