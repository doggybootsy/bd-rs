//! Introspection of Mach-O images that are already loaded in this process.
//!
//! Everything here works on *runtime* addresses (slide applied), after dyld
//! has applied chained fixups, so pointers found in `__DATA_CONST` are real.

use std::ffi::{CStr, c_char};

const MH_MAGIC_64: u32 = 0xfeed_facf;
const MH_EXECUTE: u32 = 0x2;
const LC_SEGMENT_64: u32 = 0x19;
const LC_FUNCTION_STARTS: u32 = 0x26;
const LC_DYLD_EXPORTS_TRIE: u32 = 0x8000_0033;

#[repr(C)]
pub struct MachHeader64 {
    pub magic: u32,
    pub cputype: i32,
    pub cpusubtype: i32,
    pub filetype: u32,
    pub ncmds: u32,
    pub sizeofcmds: u32,
    pub flags: u32,
    pub reserved: u32,
}

#[repr(C)]
struct LoadCommand {
    cmd: u32,
    cmdsize: u32,
}

#[repr(C)]
struct SegmentCommand64 {
    cmd: u32,
    cmdsize: u32,
    segname: [u8; 16],
    vmaddr: u64,
    vmsize: u64,
    fileoff: u64,
    filesize: u64,
    maxprot: i32,
    initprot: i32,
    nsects: u32,
    flags: u32,
}

#[repr(C)]
struct Section64 {
    sectname: [u8; 16],
    segname: [u8; 16],
    addr: u64,
    size: u64,
    offset: u32,
    align: u32,
    reloff: u32,
    nreloc: u32,
    flags: u32,
    reserved1: u32,
    reserved2: u32,
    reserved3: u32,
}

#[repr(C)]
struct LinkeditDataCommand {
    cmd: u32,
    cmdsize: u32,
    dataoff: u32,
    datasize: u32,
}

unsafe extern "C" {
    fn _dyld_image_count() -> u32;
    fn _dyld_get_image_header(i: u32) -> *const MachHeader64;
    fn _dyld_get_image_vmaddr_slide(i: u32) -> isize;
    fn _dyld_get_image_name(i: u32) -> *const c_char;
}

#[derive(Debug, Clone)]
pub struct Section {
    pub segment: String,
    pub name: String,
    /// runtime address
    pub addr: usize,
    pub size: usize,
}

impl Section {
    pub fn range(&self) -> std::ops::Range<usize> {
        self.addr..self.addr + self.size
    }
    /// # Safety
    /// The section must be mapped and readable (true for loaded images).
    pub unsafe fn bytes(&self) -> &'static [u8] {
        unsafe { std::slice::from_raw_parts(self.addr as *const u8, self.size) }
    }
}

#[derive(Debug, Clone)]
pub struct Image {
    pub path: String,
    pub header: usize,
    pub slide: isize,
    pub sections: Vec<Section>,
    /// Sorted runtime addresses of every function start (LC_FUNCTION_STARTS).
    /// Present even in stripped binaries.
    pub function_starts: Vec<usize>,
    /// Runtime address and size of the `LC_DYLD_EXPORTS_TRIE` payload
    /// (mapped read-only in `__LINKEDIT`); see [`super::symbols`].
    pub exports_trie: Option<(usize, usize)>,
}

fn fixed(name: &[u8; 16]) -> String {
    let end = name.iter().position(|&b| b == 0).unwrap_or(16);
    String::from_utf8_lossy(&name[..end]).into_owned()
}

impl Image {
    /// The main executable (MH_EXECUTE) of this process.
    pub fn main() -> Option<Image> {
        Self::find(|_, h| h.filetype == MH_EXECUTE)
    }

    /// First loaded image whose path ends with `suffix`.
    pub fn by_path_suffix(suffix: &str) -> Option<Image> {
        Self::find(|p, _| p.ends_with(suffix))
    }

    fn find(pred: impl Fn(&str, &MachHeader64) -> bool) -> Option<Image> {
        unsafe {
            for i in 0.._dyld_image_count() {
                let h = _dyld_get_image_header(i);
                if h.is_null() || (*h).magic != MH_MAGIC_64 {
                    continue;
                }
                let name = _dyld_get_image_name(i);
                let path = if name.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(name).to_string_lossy().into_owned()
                };
                if pred(&path, &*h) {
                    return Some(Self::parse(path, h, _dyld_get_image_vmaddr_slide(i)));
                }
            }
        }
        None
    }

    unsafe fn parse(path: String, h: *const MachHeader64, slide: isize) -> Image {
        let mut sections = Vec::new();
        let mut text_vmaddr = 0u64;
        let mut linkedit: Option<(u64, u64)> = None; // (vmaddr, fileoff)
        let mut fstarts: Option<(u32, u32)> = None;
        let mut trie: Option<(u32, u32)> = None;
        unsafe {
            let mut p = (h as usize + size_of::<MachHeader64>()) as *const u8;
            for _ in 0..(*h).ncmds {
                let lc = &*(p as *const LoadCommand);
                match lc.cmd {
                    LC_SEGMENT_64 => {
                        let seg = &*(p as *const SegmentCommand64);
                        let segname = fixed(&seg.segname);
                        if segname == "__TEXT" {
                            text_vmaddr = seg.vmaddr;
                        }
                        if segname == "__LINKEDIT" {
                            linkedit = Some((seg.vmaddr, seg.fileoff));
                        }
                        let secs = p.add(size_of::<SegmentCommand64>()) as *const Section64;
                        for s in 0..seg.nsects as usize {
                            let s = &*secs.add(s);
                            sections.push(Section {
                                segment: fixed(&s.segname),
                                name: fixed(&s.sectname),
                                addr: (s.addr as isize + slide) as usize,
                                size: s.size as usize,
                            });
                        }
                    }
                    LC_FUNCTION_STARTS => {
                        let ld = &*(p as *const LinkeditDataCommand);
                        fstarts = Some((ld.dataoff, ld.datasize));
                    }
                    LC_DYLD_EXPORTS_TRIE => {
                        let ld = &*(p as *const LinkeditDataCommand);
                        trie = Some((ld.dataoff, ld.datasize));
                    }
                    _ => {}
                }
                p = p.add(lc.cmdsize as usize);
            }
        }

        let mut function_starts = Vec::new();
        if let (Some((dataoff, datasize)), Some((le_vm, le_off))) = (fstarts, linkedit) {
            let data = (le_vm as isize + slide + (dataoff as isize - le_off as isize)) as *const u8;
            let data = unsafe { std::slice::from_raw_parts(data, datasize as usize) };
            let mut addr = (text_vmaddr as isize + slide) as usize;
            let mut i = 0;
            while i < data.len() {
                let (delta, n) = uleb128(&data[i..]);
                i += n;
                if delta == 0 {
                    break;
                }
                addr += delta as usize;
                function_starts.push(addr);
            }
        }

        let exports_trie = match (trie, linkedit) {
            (Some((off, size)), Some((le_vm, le_off))) => Some(((le_vm as isize + slide + (off as isize - le_off as isize)) as usize, size as usize)),
            _ => None,
        };
        Image { path, header: h as usize, slide, sections, function_starts, exports_trie }
    }

    /// The export trie bytes (see [`super::symbols::SymbolTable::from_trie`]).
    pub fn exports_trie_bytes(&self) -> Option<&'static [u8]> {
        // SAFETY: __LINKEDIT of a loaded image stays mapped for its lifetime
        self.exports_trie.map(|(a, n)| unsafe { std::slice::from_raw_parts(a as *const u8, n) })
    }

    /// True if `addr` is the start of a function.
    pub fn is_function_start(&self, addr: usize) -> bool {
        self.function_starts.binary_search(&addr).is_ok()
    }

    pub fn section(&self, seg: &str, sect: &str) -> Option<&Section> {
        self.sections.iter().find(|s| s.segment == seg && s.name == sect)
    }

    pub fn text(&self) -> &Section {
        self.section("__TEXT", "__text").expect("image has no __TEXT,__text")
    }

    /// Unslid (on-disk vmaddr) form of a runtime address, for cross-referencing
    /// with `otool`/disassemblers. Logging only; never used to *find* things.
    pub fn unslide(&self, addr: usize) -> usize {
        (addr as isize - self.slide) as usize
    }

    /// Start of the function containing `addr`.
    pub fn function_containing(&self, addr: usize) -> Option<usize> {
        let idx = self.function_starts.partition_point(|&s| s <= addr);
        (idx > 0).then(|| self.function_starts[idx - 1])
    }

    /// Size of the function starting at `start` (distance to next start).
    pub fn function_len(&self, start: usize) -> Option<usize> {
        let idx = self.function_starts.binary_search(&start).ok()?;
        self.function_starts.get(idx + 1).map(|n| n - start)
    }
}

fn uleb128(b: &[u8]) -> (u64, usize) {
    let (mut v, mut shift, mut i) = (0u64, 0, 0);
    while i < b.len() {
        let byte = b[i];
        i += 1;
        v |= ((byte & 0x7f) as u64) << shift;
        if byte & 0x80 == 0 {
            break;
        }
        shift += 7;
    }
    (v, i)
}
