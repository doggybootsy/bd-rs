"""Generate CDB commands for a single Friends layout comparison on Phoenix x64."""

import argparse
import hashlib
from pathlib import Path


IMAGE = "12419bc30b7ed74ed5d02dbbf6da0a9ae6df7266c8d2153a9c93f461b2737085"
IDS = {"friends-main": 0x1440C208, "friends-list": 0x1440C1B0}


def commands(base, element):
    dimensions = "".join(
        f".if (dwo(@r8+{offset:x})==2) {{.echo {name}_FRACTION; df @r8+{offset+4:x} L1}}; "
        for name, offset in [("WIDTH", 0x1D8), ("HEIGHT", 0x1E0)]
    )
    start = (
        "r @$t0=@$t0+1; "
        ".if ((@$t6==0) & (by(@r13+3c8)==2) & (by(@r13+3d0)==18) & "
        f"(poi(@r13+3d8)=={base + IDS[element]:x}) & (poi(@r13+3e0)==c)) "
        f"{{.echo MATCH {element}; r @$t6=@rsp; r @$t4=@r8; k 4}}; "
        ".if (@$t0<0n500) {gc} .else {.echo INCONCLUSIVE; bc *; qd}"
    )
    compare = (
        ".if ((@$t6!=0) & (@rsp+778==@$t6) & "
        f"(poi(@rsp)=={base + 0xB83F033:x}) & (poi(@rsp+770)=={base + 0xB8899C1:x})) "
        "{ .echo SAME_FRAME; r @$t7=0; "
        ".for (r @$t8=0; @$t8<278; r @$t8=@$t8+8) "
        "{ .if (poi(@$t4+@$t8)!=poi(@r8+@$t8)) {r @$t7=@$t7+1} }; "
        ".echo DIFFERENCES; ? @$t7; .echo CHILDREN; ? poi(@rsp+38); "
        f".if (@$t7==0) {{ {dimensions} }}; k 6; bc *; qd "
        "} .else {gc}"
    )
    return "\n".join([
        "r @$t0=0",
        "r @$t6=0",
        f'bp {base + 0xCFA8C50:x} "{compare}"',
        f'bp {base + 0xB8899BC:x} "{start}"',
        f'bp {base + 0xB8899C1:x} ".if (@rsp==@$t6) {{r @$t6=0}}; gc"',
        "g",
        ".echo INCONCLUSIVE",
        "bc *",
        "qd",
    ])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    parser.add_argument("base", type=lambda value: int(value, 0))
    parser.add_argument("element", choices=IDS)
    args = parser.parse_args()
    with args.image.open("rb") as stream:
        digest = hashlib.sha256()
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    if digest.hexdigest() != IMAGE:
        parser.error("Expected the verified 2.0.101989 x64 executable")
    print(commands(args.base, args.element))
