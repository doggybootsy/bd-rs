#!/usr/bin/env python3
"""Find the functions in a Windows x64 Phoenix `Discord.exe` that reference a string literal.

Usage: locate-phoenix-win-function.py Discord.exe "Creating DirectX render pipelines" [...]
       locate-phoenix-win-function.py Discord.exe --layout-source path/to/gpui-pre/src/taffy.rs
       locate-phoenix-win-function.py Discord.exe --layout-callers LINE:COLUMN

Rust code loads a string literal with a RIP-relative `lea`. This finds the
literal, scans `.text` for `lea reg, [rip+disp]` landing in it, and maps each
hit to its function through the `.pdata` unwind table. A usable anchor resolves
to exactly one function.
"""
import bisect
import mmap
import re
import struct
import sys
from collections import Counter
from pathlib import Path


def sections(m):
    pe = struct.unpack_from("<I", m, 0x3C)[0]
    nsec, = struct.unpack_from("<H", m, pe + 6)
    opt = struct.unpack_from("<H", m, pe + 20)[0]
    base, = struct.unpack_from("<Q", m, pe + 24 + 24)
    dd = pe + 24 + 112  # data directories (PE32+)
    exc_rva, exc_size = struct.unpack_from("<II", m, dd + 3 * 8)
    out = []
    off = pe + 24 + opt
    for i in range(nsec):
        name, vsize, rva, rsize, raw = struct.unpack_from("<8sIIII", m, off + i * 40)
        out.append((name.rstrip(b"\0").decode(), rva, vsize, raw, rsize))
    return base, out, (exc_rva, exc_size)


def rva_to_off(secs, rva):
    for _, srva, vsize, raw, rsize in secs:
        if srva <= rva < srva + min(vsize, rsize):
            return raw + rva - srva
    return None


def layout_records(image, base, secs):
    suffix = re.compile(rb'gpui(?:-pre)?[\\/]src[\\/]taffy\.rs')
    for name, address, size, raw, disk_size in secs:
        if name != '.rdata':
            continue
        end = raw + min(size, disk_size)
        for path in suffix.finditer(image, raw, end):
            start = image.rfind(b'external/', max(raw, path.start() - 512), path.start())
            if start < 0 or not image[start:path.end()].isascii() or b'\0' in image[start:path.end()]:
                continue
            key = struct.pack('<QQ', base + address + start - raw, path.end() - start)
            record = image.find(key, raw, end)
            while record >= 0 and record + 24 <= end:
                line, column = struct.unpack_from('<II', image, record + 16)
                if line and column:
                    yield address + record - raw, line, column
                record = image.find(key, record + len(key), end)


def compare_layout(image, base, secs, source):
    locations = Counter((line, column) for _, line, column in layout_records(image, base, secs))
    lines = Path(source).read_text(encoding='utf-8').splitlines()
    if not locations:
        sys.exit('No GPUI Taffy source locations found; cannot compare builds.')
    for (line, column), count in sorted(locations.items()):
        text = lines[line - 1] if line <= len(lines) else ''
        matches = text.startswith('expect(', column - 1)
        print(f'taffy.rs:{line}:{column} ({count} records):',
              'expect site matches' if matches else 'no matching expect site')
    print('Source locations are diagnostic only; they do not establish ABI compatibility.')


def function_lookup(image, secs, exc_rva, exc_size):
    offset = rva_to_off(secs, exc_rva)
    functions = list(struct.iter_unpack('<III', image[offset:offset + exc_size]))
    starts = [begin for begin, _, _ in functions]

    def function_of(rva):
        index = bisect.bisect_right(starts, rva) - 1
        if index >= 0 and rva < functions[index][1]:
            return starts[index]

    return function_of


def relative_refs(image, text, pattern, displacement, size):
    _, address, length, raw, disk_size = text
    end = raw + min(length, disk_size)
    for match in pattern.finditer(image, raw, end):
        if match.start() + size > end:
            break
        site = address + match.start() - raw
        delta, = struct.unpack_from('<i', image, match.start() + displacement)
        yield site, site + size + delta


def layout_callers(image, base, secs, function_of, location):
    try:
        line, column = (int(value) for value in location.split(':'))
    except ValueError:
        sys.exit('Expected a Taffy source location in LINE:COLUMN format.')
    records = {rva for rva, row, col in layout_records(image, base, secs) if (row, col) == (line, column)}
    if not records:
        sys.exit(f'No Taffy source record for {location}.')
    text = next(section for section in secs if section[0] == '.text')
    lea = re.compile(rb'[\x48\x4c]\x8d[\x05\x0d\x15\x1d\x25\x2d\x35\x3d]')
    functions = set()
    for site, target in relative_refs(image, text, lea, 3, 7):
        if target in records and (function := function_of(site)) is not None:
            functions.add(function)
            print(f'taffy.rs:{location} record 0x{target:x}, reference 0x{site:x}, function 0x{function:x}')
    for site, target in relative_refs(image, text, re.compile(rb'\xe8'), 1, 5):
        if target in functions and (caller := function_of(site)) is not None:
            print(f'candidate call 0x{site:x} in 0x{caller:x} -> 0x{target:x}')
    print('Confirm instruction boundaries and arguments in a disassembler before using these RVAs.')


def main():
    path, anchors = sys.argv[1], sys.argv[2:]
    with open(path, "rb") as f:
        m = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
    base, secs, (exc_rva, exc_size) = sections(m)
    if anchors[:1] == ['--layout-source']:
        if len(anchors) != 2:
            sys.exit('Expected --layout-source path/to/gpui-pre/src/taffy.rs')
        return compare_layout(m, base, secs, anchors[1])
    function_of = function_lookup(m, secs, exc_rva, exc_size)
    if anchors[:1] == ['--layout-callers']:
        if len(anchors) != 2:
            sys.exit('Expected --layout-callers LINE:COLUMN.')
        return layout_callers(m, base, secs, function_of, anchors[1])
    text = next(s for s in secs if s[0] == ".text")
    _, trva, tsize, traw, _ = text

    lea = re.compile(rb"[\x48\x4c]\x8d[\x05\x0d\x15\x1d\x25\x2d\x35\x3d]", re.S)
    hits_by_target = {}
    code = m[traw : traw + tsize]
    for hit in lea.finditer(code):
        o = hit.start()
        disp, = struct.unpack_from("<i", code, o + 3)
        hits_by_target.setdefault(trva + o + 7 + disp, []).append(trva + o)

    for anchor in anchors:
        needle = anchor.encode()
        funcs = set()
        pos = m.find(needle)
        lits = 0
        while pos != -1:
            off_secs = [s for s in secs if s[3] <= pos < s[3] + s[4]]
            if off_secs and off_secs[0][0] != ".text":
                s = off_secs[0]
                lit = s[1] + pos - s[3]
                lits += 1
                # Rust packs literals together, so a reference may point a little before this one.
                for tgt in range(lit - 16, lit + 1):
                    for site in hits_by_target.get(tgt, []):
                        fn = function_of(site)
                        if fn is not None:
                            funcs.add(fn)
            pos = m.find(needle, pos + 1)
        print(f"{anchor!r}: {lits} literal(s), {len(funcs)} function(s)")
        for fn in sorted(funcs):
            print(f"  rva 0x{fn:x}  va 0x{base + fn:x}")


if __name__ == '__main__':
    main()
