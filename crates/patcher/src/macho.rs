//! Mach-O file editing: insert an `LC_LOAD_DYLIB` into the header padding.

use anyhow::{Context, Result, bail};
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

const MH_MAGIC_64: u32 = 0xfeed_facf;
const FAT_MAGIC: u32 = 0xcafe_babe;
const LC_SEGMENT_64: u32 = 0x19;
const LC_LOAD_DYLIB: u32 = 0xc;
const LC_LOAD_WEAK_DYLIB: u32 = 0x8000_0018;

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

/// Returns `true` if inserted, `false` if `install_name` was already present.
pub fn insert_load_dylib(path: &Path, install_name: &str) -> Result<bool> {
    let mut f = OpenOptions::new().read(true).write(true).open(path).with_context(|| format!("open {path:?}"))?;
    let mut head = vec![0u8; 256 * 1024];
    let n = f.read(&mut head)?;
    head.truncate(n);

    let magic = u32_at(&head, 0);
    if magic.swap_bytes() == FAT_MAGIC || magic == FAT_MAGIC {
        bail!("fat Mach-O not supported yet: {path:?}");
    }
    if magic != MH_MAGIC_64 {
        bail!("not a 64-bit Mach-O: {path:?}");
    }
    let ncmds = u32_at(&head, 16);
    let sizeofcmds = u32_at(&head, 20) as usize;
    let cmds_start = 32usize;
    let cmds_end = cmds_start + sizeofcmds;

    // find already-present dylib + lowest section file offset (end of padding)
    let mut min_sect_off = usize::MAX;
    let mut off = cmds_start;
    for _ in 0..ncmds {
        let cmd = u32_at(&head, off);
        let size = u32_at(&head, off + 4) as usize;
        if cmd == LC_LOAD_DYLIB || cmd == LC_LOAD_WEAK_DYLIB {
            let name_off = u32_at(&head, off + 8) as usize;
            let raw = &head[off + name_off..off + size];
            let name = &raw[..raw.iter().position(|&b| b == 0).unwrap_or(raw.len())];
            if name == install_name.as_bytes() {
                return Ok(false);
            }
        }
        if cmd == LC_SEGMENT_64 {
            let nsects = u32_at(&head, off + 64) as usize;
            for s in 0..nsects {
                let so = off + 72 + s * 80;
                let file_off = u32_at(&head, so + 48) as usize;
                if file_off != 0 {
                    min_sect_off = min_sect_off.min(file_off);
                }
            }
        }
        off += size;
    }

    let mut cmd = Vec::new();
    let cmdsize = (24 + install_name.len() + 1).next_multiple_of(8);
    cmd.extend_from_slice(&LC_LOAD_DYLIB.to_le_bytes());
    cmd.extend_from_slice(&(cmdsize as u32).to_le_bytes());
    cmd.extend_from_slice(&24u32.to_le_bytes()); // name offset
    cmd.extend_from_slice(&2u32.to_le_bytes()); // timestamp
    cmd.extend_from_slice(&0x0001_0000u32.to_le_bytes()); // current_version 1.0.0
    cmd.extend_from_slice(&0x0001_0000u32.to_le_bytes()); // compatibility_version
    cmd.extend_from_slice(install_name.as_bytes());
    cmd.resize(cmdsize, 0);

    if cmds_end + cmdsize > min_sect_off {
        bail!("not enough header padding ({} bytes free, need {cmdsize})", min_sect_off.saturating_sub(cmds_end));
    }
    if head[cmds_end..cmds_end + cmdsize].iter().any(|&b| b != 0) {
        bail!("header padding is not empty");
    }

    f.seek(SeekFrom::Start(cmds_end as u64))?;
    f.write_all(&cmd)?;
    f.seek(SeekFrom::Start(16))?;
    f.write_all(&(ncmds + 1).to_le_bytes())?;
    f.write_all(&((sizeofcmds + cmdsize) as u32).to_le_bytes())?;
    Ok(true)
}
