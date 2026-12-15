#!/usr/bin/env python3
"""ZuBug logo system builder. Regenerates every file under mark/, lockup/, favicon/ from the
geometry below. Geometry is the single source of truth; nothing is hand-edited downstream.

  pip install cairosvg pillow fonttools
  python3 build/build.py                      # uses build/wordmark-glyphs.json (outlines of JetBrains Mono)
  python3 build/build.py --font path/to/JetBrainsMono-ExtraBold.woff   # re-extract outlines from a font

Wordmark outlines come from JetBrains Mono ExtraBold (SIL OFL 1.1). Swap --font to change the
typeface; widths are computed from the font's advance, so any monospace face works.
"""
import argparse, io, json, math, struct
from pathlib import Path
import cairosvg
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
HERE = Path(__file__).resolve().parent

# ---------------------------------------------------------------- tokens
T = dict(
    tile="#09090B",    # zinc-950  tile / page
    ring="#27272A",    # zinc-800  tile hairline (master only, >=48px)
    zinc="#FAFAFA",    # zinc-50   lane on dark
    em="#34D399",      # emerald-400 fault module on dark
    zinc_l="#18181B",  # zinc-900  lane on light
    em_l="#059669",    # emerald-600 fault module on light
)

# ---------------------------------------------------------------- geometry (64-unit grid)
# 180deg point-symmetric about (32,32). All vertices are integers.
#   bars 8 thick; lane = 45deg band, 12 wide horizontally (8.49 perpendicular);
#   hooks 8x18; cut edges are perpendicular to the lane (y-x = +-14);
#   module = square rotated 45deg (half-diagonal 8) -> its edges are parallel to the lane/cuts.
UPPER = [(12, 10), (52, 10), (52, 18), (42, 28), (36, 22), (40, 18), (20, 18), (20, 28), (12, 28)]
LOWER = [(64 - x, 64 - y) for x, y in UPPER]
BIT = [(24, 32), (32, 24), (40, 32), (32, 40)]
TILE_R = 14


def fmt(v):
    s = f"{v:.2f}".rstrip("0").rstrip(".")
    return "0" if s in ("", "-0") else s


def poly_path(pts):
    out = [f"M{fmt(pts[0][0])} {fmt(pts[0][1])}"]
    px, py = pts[0]
    for x, y in pts[1:]:
        if y == py:
            out.append(f"H{fmt(x)}")
        elif x == px:
            out.append(f"V{fmt(y)}")
        else:
            out.append(f"L{fmt(x)} {fmt(y)}")
        px, py = x, y
    return "".join(out) + "Z"


LANE_D = poly_path(UPPER) + poly_path(LOWER)
BIT_D = poly_path(BIT)
TILE_D = (f"M{TILE_R} 0H{64-TILE_R}A{TILE_R} {TILE_R} 0 0 1 64 {TILE_R}V{64-TILE_R}A{TILE_R} {TILE_R} 0 0 1 {64-TILE_R} 64"
          f"H{TILE_R}A{TILE_R} {TILE_R} 0 0 1 0 {64-TILE_R}V{TILE_R}A{TILE_R} {TILE_R} 0 0 1 {TILE_R} 0Z")


def svg(inner, vb="0 0 64 64", w=None, h=None, title="ZuBug"):
    x0, y0, vw, vh = [float(v) for v in vb.split()]
    w = w or vw
    h = h or vh
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb}" width="{fmt(w)}" height="{fmt(h)}" '
            f'role="img" aria-label="{title}">\n<title>{title}</title>\n{inner}\n</svg>\n')


def glyph_inner(fg, bit):
    return f'<path fill="{fg}" d="{LANE_D}"/>\n<path fill="{bit}" d="{BIT_D}"/>'


def tile_inner(ring=True, rounded=True):
    r = f' rx="{TILE_R}"' if rounded else ""
    s = f'<rect width="64" height="64"{r} fill="{T["tile"]}"/>'
    if ring and rounded:
        s += f'\n<rect x="1" y="1" width="62" height="62" rx="{TILE_R-1}" fill="none" stroke="{T["ring"]}" stroke-width="2"/>'
    return s


# ---------------------------------------------------------------- mark variants
def mark_tile():            # master
    return svg(tile_inner() + "\n" + glyph_inner(T["zinc"], T["em"]))


def glyph_dark():           # no tile, for dark backgrounds
    return svg(glyph_inner(T["zinc"], T["em"]))


def glyph_light():          # no tile, for light backgrounds
    return svg(glyph_inner(T["zinc_l"], T["em_l"]))


def glyph_mono():           # single colour, inherits `color`
    return svg(f'<path fill="currentColor" d="{LANE_D}{BIT_D}"/>')


def mark_mono_tile():       # solid tile with the glyph knocked out (one path, evenodd)
    return svg(f'<path fill="currentColor" fill-rule="evenodd" d="{TILE_D}{LANE_D}{BIT_D}"/>')


def mark_square():          # opaque full-bleed square (apple-touch-icon)
    return svg(tile_inner(ring=False, rounded=False) + "\n" + glyph_inner(T["zinc"], T["em"]))


def mark_maskable():        # full-bleed, glyph inside the 80% safe circle
    g = glyph_inner(T["zinc"], T["em"])
    return svg(tile_inner(ring=False, rounded=False) + f'\n<g transform="translate(32 32) scale(.84) translate(-32 -32)">\n{g}\n</g>')


# ---------------------------------------------------------------- wordmark
def load_glyphs(font=None):
    cache = HERE / "wordmark-glyphs.json"
    if font:
        from fontTools.ttLib import TTFont
        from fontTools.pens.svgPathPen import SVGPathPen
        from fontTools.pens.boundsPen import BoundsPen
        f = TTFont(font)
        gs = f.getGlyphSet()
        cmap = f.getBestCmap()
        out = dict(upm=f["head"].unitsPerEm, cap=f["OS/2"].sCapHeight, font=str(Path(font).name), glyphs={})
        for ch in sorted(set("ZuBg")):
            name = cmap[ord(ch)]
            p = SVGPathPen(gs, ntos=lambda v: f"{v:.1f}".rstrip("0").rstrip("."))
            gs[name].draw(p)
            b = BoundsPen(gs)
            gs[name].draw(b)
            out["glyphs"][ch] = dict(d=p.getCommands(), adv=f["hmtx"][name][0], bounds=list(b.bounds))
        cache.write_text(json.dumps(out))
    return json.loads(cache.read_text())


def word_paths(G, text, cap, x0, baseline):
    """Return [(char, path_d)], total advance, (ymin, ymax) of ink, in output units."""
    from fontTools.svgLib.path import parse_path
    from fontTools.pens.svgPathPen import SVGPathPen
    from fontTools.pens.transformPen import TransformPen
    s = cap / G["cap"]
    out, x = [], x0
    ymin, ymax, xmin, xmax = 1e9, -1e9, 1e9, -1e9
    for ch in text:
        g = G["glyphs"][ch]
        pen = SVGPathPen(None, ntos=fmt)
        parse_path(g["d"], TransformPen(pen, (s, 0, 0, -s, x, baseline)))
        out.append((ch, pen.getCommands()))
        ymin = min(ymin, baseline - g["bounds"][3] * s)
        ymax = max(ymax, baseline - g["bounds"][1] * s)
        xmin = min(xmin, x + g["bounds"][0] * s)
        xmax = max(xmax, x + g["bounds"][2] * s)
        x += g["adv"] * s
    return out, x - x0, (ymin, ymax, xmin, xmax)


def wordmark_parts(G, cap, x0, baseline, fg, em, mono=False):
    paths, adv, ext = word_paths(G, "ZuBug", cap, x0, baseline)
    if mono:
        return f'<path fill="currentColor" d="{"".join(d for _, d in paths)}"/>', adv, ext
    zu = "".join(d for c, d in paths[:2])
    bug = "".join(d for c, d in paths[2:])
    return f'<path fill="{fg}" d="{zu}"/>\n<path fill="{em}" d="{bug}"/>', adv, ext


CAP, GAP, BASE = 28, 20, 46      # cap height, tile-edge-to-ink gap, baseline (cap-height centred on the tile)


def lockup(G, kind):
    """kind: dark | light | mono"""
    x0 = 64 + GAP - G["glyphs"]["Z"]["bounds"][0] * CAP / G["cap"]
    if kind == "mono":
        tile = f'<path fill="currentColor" fill-rule="evenodd" d="{TILE_D}{LANE_D}{BIT_D}"/>'
        txt, adv, ext = wordmark_parts(G, CAP, x0, BASE, None, None, mono=True)
    else:
        tile = tile_inner() + "\n" + glyph_inner(T["zinc"], T["em"])
        fg, em = (T["zinc"], T["em"]) if kind == "dark" else (T["zinc_l"], T["em_l"])
        txt, adv, ext = wordmark_parts(G, CAP, x0, BASE, fg, em)
    W = math.ceil(ext[3])
    return svg(tile + "\n" + txt, vb=f"0 0 {W} 64")


def wordmark_only(G, kind):
    pad = 4
    x0 = pad - G["glyphs"]["Z"]["bounds"][0] * CAP / G["cap"]
    if kind == "mono":
        txt, adv, ext = wordmark_parts(G, CAP, x0, BASE, None, None, mono=True)
    else:
        fg, em = (T["zinc"], T["em"]) if kind == "dark" else (T["zinc_l"], T["em_l"])
        txt, adv, ext = wordmark_parts(G, CAP, x0, BASE, fg, em)
    top = math.floor(ext[0]) - pad
    h = math.ceil(ext[1]) + pad - top
    return svg(txt, vb=f"0 {top} {math.ceil(ext[3]) + pad} {h}")


# ---------------------------------------------------------------- 16px favicon (pixel-snapped, hand drawn)
# '.' tile   Z lane   E module.  Optical-size adaptation of the master: 11x11px glyph (odd, so the 5px gem is
# exactly centred on it), bars 2px, lane 3px, hooks 2px, 1px moat. Edit the grid, rerun build.py.
FAV = [
    "................",
    "................",
    "..ZZZZZZZZZZZ...",
    "..ZZZZZZZZZZZ...",
    "..ZZ......ZZZ...",
    "..ZZ...E.ZZZ....",
    "......EEE.......",
    ".....EEEEE......",
    "......EEE.......",
    "...ZZZ.E...ZZ...",
    "..ZZZ......ZZ...",
    "..ZZZZZZZZZZZ...",
    "..ZZZZZZZZZZZ...",
    "................",
    "................",
    "................",
]


def fav_svg(grid=FAV):
    rects = {"Z": [], "E": []}
    for ch in rects:
        runs = []
        for y, row in enumerate(grid):
            x = 0
            while x < len(row):
                if row[x] == ch:
                    x1 = x
                    while x1 < len(row) and row[x1] == ch:
                        x1 += 1
                    runs.append([x, y, x1 - x, 1])
                    x = x1
                else:
                    x += 1
        merged = []
        for r in runs:        # merge identical runs on consecutive rows
            for m in merged:
                if m[0] == r[0] and m[2] == r[2] and m[1] + m[3] == r[1]:
                    m[3] += 1
                    break
            else:
                merged.append(r)
        rects[ch] = merged
    def rr(ms, col):
        return "".join(f'<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{col}"/>' for x, y, w, h in ms)
    inner = (f'<rect width="16" height="16" rx="3.5" fill="{T["tile"]}"/>\n'
             f'<g shape-rendering="crispEdges">{rr(rects["Z"], T["zinc"])}{rr(rects["E"], T["em"])}</g>')
    return svg(inner, vb="0 0 16 16", w=16, h=16)


# ---------------------------------------------------------------- raster helpers
def to_png(svg_text, size, bg=None):
    b = cairosvg.svg2png(bytestring=svg_text.encode("utf8"), output_width=size, output_height=size,
                         background_color=bg)
    return b


def write(path, data):
    p = ROOT / path
    p.parent.mkdir(parents=True, exist_ok=True)
    (p.write_bytes if isinstance(data, bytes) else p.write_text)(data)


def write_ico(path, entries):
    n = len(entries)
    head = struct.pack("<HHH", 0, 1, n)
    off = 6 + 16 * n
    ents, blob = b"", b""
    for s, b in entries:
        ents += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(b), off + len(blob))
        blob += b
    write(path, head + ents + blob)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--font")
    a = ap.parse_args()
    G = load_glyphs(a.font)

    # marks
    write("mark/zubug-mark.svg", mark_tile())
    write("mark/zubug-mark-mono.svg", mark_mono_tile())
    write("mark/zubug-glyph.svg", glyph_dark())
    write("mark/zubug-glyph-on-light.svg", glyph_light())
    write("mark/zubug-glyph-mono.svg", glyph_mono())
    for s in (512, 256, 128, 64):
        write(f"mark/png/zubug-mark-{s}.png", to_png(mark_tile(), s))

    # lockups
    for kind, suffix in (("dark", ""), ("light", "-on-light"), ("mono", "-mono")):
        write(f"lockup/zubug-lockup{suffix}.svg", lockup(G, kind))
        write(f"lockup/zubug-wordmark{suffix}.svg", wordmark_only(G, kind))
    lk = lockup(G, "dark")
    W = float(lk.split('viewBox="0 0 ')[1].split()[0])
    write("lockup/png/zubug-lockup@2x.png", cairosvg.svg2png(bytestring=lk.encode(), output_width=int(W * 2)))
    lkl = lockup(G, "light")
    write("lockup/png/zubug-lockup-on-light@2x.png",
          cairosvg.svg2png(bytestring=lkl.encode(), output_width=int(W * 2), background_color="#FFFFFF"))

    # favicon set
    fv = fav_svg()
    write("favicon/favicon.svg", fv)
    ico = []
    for s in (16, 32, 48):
        b = to_png(fv, s)
        write(f"favicon/favicon-{s}x{s}.png", b)
        ico.append((s, b))
    write_ico("favicon/favicon.ico", ico)
    write("favicon/apple-touch-icon.png", to_png(mark_square(), 180))
    write("favicon/icon-192.png", to_png(mark_tile(), 192))
    write("favicon/icon-512.png", to_png(mark_tile(), 512))
    write("favicon/icon-maskable-512.png", to_png(mark_maskable(), 512))
    write("favicon/site.webmanifest", json.dumps({
        "name": "ZuBug", "short_name": "ZuBug", "theme_color": T["tile"], "background_color": T["tile"],
        "display": "standalone",
        "icons": [
            {"src": "/icon-192.png", "sizes": "192x192", "type": "image/png", "purpose": "any"},
            {"src": "/icon-512.png", "sizes": "512x512", "type": "image/png", "purpose": "any"},
            {"src": "/icon-maskable-512.png", "sizes": "512x512", "type": "image/png", "purpose": "maskable"}]},
        indent=2) + "\n")
    write("favicon/head-snippet.html",
          '<link rel="icon" href="/favicon.ico" sizes="48x48">\n'
          '<link rel="icon" href="/favicon.svg" type="image/svg+xml">\n'
          '<link rel="apple-touch-icon" href="/apple-touch-icon.png">\n'
          '<link rel="manifest" href="/site.webmanifest">\n'
          f'<meta name="theme-color" content="{T["tile"]}">\n')
    print("built")


if __name__ == "__main__":
    main()
