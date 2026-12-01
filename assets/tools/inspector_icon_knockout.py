"""Cut the inspector's magnifier (plus a gap) out of the B and D layers.

Icon Composer ignores SVG <mask>/<clip-path>, so the knockout is computed as
real geometry: (B or D shape) minus (lens ring + handle, widened by GAP).

Reads the original layers from assets/BetterDiscord.icon/Assets and writes
plain-path SVGs into assets/BetterDiscordInspector.icon/Assets.

	python3 -m venv /tmp/v && /tmp/v/bin/pip install skia-pathops
	/tmp/v/bin/python assets/tools/inspector_icon_knockout.py
"""
import math
import pathlib
import re

import pathops

ROOT = pathlib.Path(__file__).resolve().parents[1]
SRC = ROOT / "BetterDiscord.icon" / "Assets"
DST = ROOT / "BetterDiscordInspector.icon" / "Assets"

# must match assets/BetterDiscordInspector.icon/Assets/lens.svg
LENS_CX, LENS_CY, LENS_R, RING_W = 1440, 1380, 330, 150
HANDLE = ((1690, 1630), (1880, 1820))
HANDLE_W = 200
GAP = 60  # clearance around the lens, in the 2000-unit canvas


def parse_d(d: str) -> pathops.Path:
	"""Absolute M/L/H/V/C/Z path data (what Figma/Icon Composer export)."""
	toks = re.findall(r"[MLHVCZmlhvcz]|-?\d*\.?\d+(?:e-?\d+)?", d)
	p, i, cmd, cur, start = pathops.Path(), 0, None, (0.0, 0.0), (0.0, 0.0)
	nums = lambda n: [float(t) for t in toks[i:i + n]]
	while i < len(toks):
		if toks[i].isalpha():
			cmd = toks[i]
			i += 1
			if cmd in "Zz":
				p.close()
				cur = start
				continue
		if cmd in "mlhvc":
			raise ValueError("relative path commands not supported")
		if cmd == "M":
			x, y = nums(2); i += 2; p.moveTo(x, y); cur = start = (x, y); cmd = "L"
		elif cmd == "L":
			x, y = nums(2); i += 2; p.lineTo(x, y); cur = (x, y)
		elif cmd == "H":
			(x,) = nums(1); i += 1; p.lineTo(x, cur[1]); cur = (x, cur[1])
		elif cmd == "V":
			(y,) = nums(1); i += 1; p.lineTo(cur[0], y); cur = (cur[0], y)
		elif cmd == "C":
			a, b, c, e, x, y = nums(6); i += 6; p.cubicTo(a, b, c, e, x, y); cur = (x, y)
		else:
			raise ValueError(f"unsupported command {cmd}")
	return p


def circle(cx: float, cy: float, r: float) -> pathops.Path:
	k = 0.5522847498 * r
	p = pathops.Path()
	p.moveTo(cx + r, cy)
	p.cubicTo(cx + r, cy + k, cx + k, cy + r, cx, cy + r)
	p.cubicTo(cx - k, cy + r, cx - r, cy + k, cx - r, cy)
	p.cubicTo(cx - r, cy - k, cx - k, cy - r, cx, cy - r)
	p.cubicTo(cx + k, cy - r, cx + r, cy - k, cx + r, cy)
	p.close()
	return p


def knockout() -> pathops.Path:
	# the whole lens disc (ring + glass) plus GAP, so no slivers of the logo
	# show through the glass
	ring = circle(LENS_CX, LENS_CY, LENS_R + RING_W / 2 + GAP)
	handle = pathops.Path()
	handle.moveTo(*HANDLE[0])
	handle.lineTo(*HANDLE[1])
	handle.stroke(HANDLE_W + 2 * GAP, pathops.LineCap.ROUND_CAP, pathops.LineJoin.ROUND_JOIN, 4)
	# stroking emits conics; boolean ops need lines/quads/cubics
	handle.convertConicsToQuads()
	return pathops.op(ring, handle, pathops.PathOp.UNION)


def to_d(p: pathops.Path) -> str:
	f = lambda v: f"{v:.1f}".rstrip("0").rstrip(".")
	out = []
	for verb, pts in p.segments:
		if verb == "moveTo":
			out.append(f"M{f(pts[0][0])} {f(pts[0][1])}")
		elif verb == "lineTo":
			out.append(f"L{f(pts[0][0])} {f(pts[0][1])}")
		elif verb == "curveTo":
			out.append("C" + " ".join(f"{f(x)} {f(y)}" for x, y in pts))
		elif verb == "qCurveTo":
			out.append("Q" + " ".join(f"{f(x)} {f(y)}" for x, y in pts))
		elif verb == "closePath":
			out.append("Z")
	return "".join(out)


def main() -> None:
	k = knockout()
	for src in sorted(SRC.glob("[bd] *.svg")):
		text = src.read_text()
		d = re.search(r'<path d="([^"]+)"', text).group(1)
		fill = re.search(r'fill="(#[0-9A-Fa-f]{6}|white|black)"', text.split("<path", 1)[1]).group(1)
		cut = pathops.op(parse_d(d), k, pathops.PathOp.DIFFERENCE)
		(DST / src.name).write_text(
			'<svg width="2000" height="2000" viewBox="0 0 2000 2000" fill="none" '
			'xmlns="http://www.w3.org/2000/svg">\n'
			f'<path d="{to_d(cut)}" fill="{fill}" fill-rule="evenodd"/>\n</svg>\n'
		)
		print(f"{src.name}: cut")


if __name__ == "__main__":
	main()
