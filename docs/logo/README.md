# ZuBug logo system v1

Winner: **02 Fault Lane**, refined. A Z whose hunt lane is severed around one emerald diamond, with a scope-frame hook on two corners.
Deliverables below: final artwork, 16px favicon, monochrome/`currentColor`, wordmark lockup.

## Decision

- Ranked all 10. 02 scores 3.80, then 07 (3.30), 06 (3.15), 03 (3.05), 01 (2.90), 08, 09, 05, 10, 04 (1.90).
- 02 passes all four hard constraints (16px, single-colour via shape, no bug/lens, simple grid; so do 07 and 08) and has by far the largest fault element: diamond 4.5px @16 vs 2.5px (07) and 2.0px (08).
- **10 was dropped after rendering**: it reads as an I-beam below 32px. 03 has no fracture, 04's nodes fuse into its brackets, 05's "diamond" is a tilted square, 09 is clipped by its own viewBox.

## What changed vs concept 02

1. Strokes replaced by exact polygons with integer vertices. The mitered joins overshot (ink spanned x 0.8-63.2 of 64).
2. Proportions: lane 45deg, 12u wide (8.49u perpendicular vs 8u bars, +6% optical compensation), glyph 40x44, flush ends, 180deg point-symmetric about (32,32).
3. Cut edges perpendicular to the lane; module = square rotated 45deg so its edges run parallel to the lane and the cuts. Moat 4.24u to both lane stubs; the module clears bars and hooks by >=5.66u.
4. The moat is load-bearing: emerald-400 vs zinc-50 is only 1.84:1, so hue cannot carry the fault in mono. Glyph in one colour stays **3 connected shapes at 128/64/32/24/16px** (measured).
5. Added tile (64, r14, 2u `#27272A` ring, master only) and a separate hand-drawn 16px pixel favicon.
6. Module uses `#34D399` (10.35:1 on the tile); `#10B981` stays the UI accent.

## Files

| Path | Use |
|---|---|
| `mark/zubug-mark.svg` | Master. Tile + glyph. Avatars, app icons, >=48px |
| `mark/zubug-glyph.svg` / `-on-light.svg` | No tile. Dark / light backgrounds. Same 64 artboard as the tile, so swapping does not shift |
| `mark/zubug-glyph-mono.svg` | One path, `fill="currentColor"` |
| `mark/zubug-mark-mono.svg` | Solid tile with glyph knocked out, one `evenodd` path, `currentColor` |
| `mark/png/` | Master at 64/128/256/512 |
| `lockup/zubug-lockup.svg` / `-on-light.svg` / `-mono.svg` | Tile + `ZuBug`. 194x64 |
| `lockup/zubug-wordmark*.svg` | Text only, outlined. 118x43 |
| `lockup/png/` | Lockup @2x, dark and light |
| `favicon/favicon.svg`, `favicon.ico` (16/32/48), `favicon-{16,32,48}x*.png` | Pixel-snapped 16 grid, integer scaling only |
| `favicon/apple-touch-icon.png` (180, opaque), `icon-192/512.png`, `icon-maskable-512.png`, `site.webmanifest`, `head-snippet.html` | Platform icons |
| `build/` | `build.py` regenerates all of the above; `wordmark-glyphs.json` caches the outlines |

SVGs with `currentColor` only inherit when inlined. Via `<img>` they render black.

## Spec

```
grid      64 units, integer vertices, 180deg symmetric about (32,32)
upper     M12 10H52V18L42 28L36 22L40 18H20V28H12Z
lower     upper rotated 180deg about (32,32)
module    (24,32) (32,24) (40,32) (32,40)           half-diagonal 8
bars 8 | hooks 8x18 | lane 45deg, 12 wide | cuts y-x=+-14 | moat to stubs 4.24
glyph ink x 12-52, y 10-54
tile      64, r14, ring 2u at inset 1 (master only)
wordmark  JetBrains Mono ExtraBold, outlined; cap 28, baseline 46 on the 64 tile;
          20u from tile edge to Z ink; no tracking; "Zu" zinc, "Bug" emerald
```

| Token | Hex | Use | Contrast |
|---|---|---|---|
| tile | `#09090B` | tile, dark page | |
| ring | `#27272A` | tile hairline | 1.34:1 (decorative) |
| zinc | `#FAFAFA` | lane, "Zu" on dark | 19.06:1 on tile |
| emerald | `#34D399` | module, "Bug" on dark | 10.35:1 on tile |
| zinc-light | `#18181B` | lane, "Zu" on light | 17.72:1 on white |
| emerald-light | `#059669` | module, "Bug" on light | 3.77:1 on white: logo/large only, darken for small text |

16px favicon grid (`.` tile, `Z` zinc, `E` emerald; edit in `build/build.py`, `FAV`):

```
................
................
..ZZZZZZZZZZZ...
..ZZZZZZZZZZZ...
..ZZ......ZZZ...
..ZZ...E.ZZZ....
......EEE.......
.....EEEEE......
......EEE.......
...ZZZ.E...ZZ...
..ZZZ......ZZ...
..ZZZZZZZZZZZ...
..ZZZZZZZZZZZ...
................
................
................
```

## Rules

- Clearspace: 16u (a quarter of the tile) on every side.
- Min size: tile mark 48px, below that use `favicon.svg`/PNGs (never downscale the master); glyph 24px; lockup 128px wide; wordmark 80px wide.
- Dark UI: `zubug-glyph`, `zubug-lockup`. Light: `*-on-light`. Photos, emerald fills, one-colour print: `*-mono`.
- Do not recolour the module (emerald only), drop the moat, rotate or stretch, or retype `ZuBug` as live text.

```html
<!-- favicon/head-snippet.html -->
<link rel="icon" href="/favicon.ico" sizes="48x48">
<link rel="icon" href="/favicon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="/apple-touch-icon.png">
<link rel="manifest" href="/site.webmanifest">
<meta name="theme-color" content="#09090B">

<!-- GitHub README -->
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="lockup/zubug-lockup.svg">
  <img src="lockup/zubug-lockup-on-light.svg" alt="ZuBug" height="48">
</picture>
```

## Known weak points

- **Z-read at <=24px is the risk to test.** The diagonal is mostly replaced by the module; the Z is carried by two bars, hooks and two stubs. Checked by eye on the renders, not user-tested. If it fails, shrink the module (half-diagonal 8 -> 7) and move the cuts to y-x=+-12: stubs gain about 1.4u each, moat drops to 3.5u.
- Diamond can read as a caution lozenge (the concept's own flagged risk). Emerald plus lane alignment mitigates it; it does not remove it.
- Wordmark face is a stand-in (JetBrains Mono ExtraBold, SIL OFL 1.1, outlines only). Swap with `python3 build/build.py --font <file>`; the UI's actual mono face was not provided.
- `#059669` on white is 3.77:1.
- The 16px favicon is hand-drawn pixel art, optically adapted from the master (11x11 glyph, 1px moat), not a downsample.

## Rebuild

```
pip install -r build/requirements.txt
python3 build/build.py            # reproduces mark/, lockup/, favicon/ byte for byte
```
