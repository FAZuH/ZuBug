// Every agent is a pixel bug: its shape comes from its name. 11 columns by 10
// rows, body mirrored around column 5. Cells: 1 = body, 2 = shade, 0 = empty.
// Half rows are written as columns 0..5 (column 5 is the centre line).

const ANTENNAE = [
  ["..#...", "...#.."],
  [".#....", "..##.."],
  ["...#..", "...#.."],
  ["..##..", "...#.."],
];
const HEADS = [
  ["...###", "...#.#"], // wide head, eyes at columns 4 and 6
  ["....##", "...#.#"], // narrow top
];
// Rows 4..9: pronotum, then the shell. Column 5 stays open where the wings meet.
const SHELLS = [
  ["..####", "..###.", "..###.", "..###.", "...##.", "....#."], // round
  ["..####", "..###.", "..###.", "..###.", "..###.", "...##."], // long
  ["...###", "..###.", "..###.", "...##.", "...##.", "....#."], // tapered
];
// Shade masks over shell rows 5..8, columns 2..4.
const PATTERNS = [
  ["...", "...", "...", "..."],
  ["...", "+++", "...", "+++"], // bands
  [".+.", "...", ".+.", "..."], // two spots
  ["+..", "..+", "+..", "..+"], // checker
  [".+.", ".+.", ".+.", ".+."], // stripe
  ["+++", "+++", "...", "..."], // saddle
  ["+..", "+..", "+..", "+.."], // rim
  ["...", ".++", ".++", "..."], // patch
];
const LEG_ROWS = [
  [4, 6, 8],
  [4, 6, 7],
  [5, 6, 8],
];

export const SPRITE_COLUMNS = 11;
export const SPRITE_ROWS = 10;

export function hashName(name: string): number {
  let h = 2166136261;
  for (let i = 0; i < name.length; i++) {
    h ^= name.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  h ^= h >>> 15;
  h = Math.imul(h, 2246822507);
  h ^= h >>> 13;
  return h >>> 0;
}

export type Cell = 0 | 1 | 2;

export interface Sprite {
  body: Cell[][];
  /** Leg pixels as [column, row], one list per animation frame. */
  frames: [number, number][][];
}

export function bugSprite(name: string): Sprite {
  const h = hashName(name);
  const pick = <T,>(list: T[], shift: number): T => list[(h >>> shift) % list.length];
  const rows = [...pick(ANTENNAE, 0), ...pick(HEADS, 3), ...pick(SHELLS, 5)];
  const pattern = pick(PATTERNS, 9);
  const legs = pick(LEG_ROWS, 14);
  const body = rows.map((half, y) => {
    const row: Cell[] = new Array<Cell>(SPRITE_COLUMNS).fill(0);
    for (let x = 0; x < 6; x++) {
      if (half[x] !== "#") continue;
      const shade = y >= 5 && y <= 8 && x >= 2 && x <= 4 && pattern[y - 5][x - 2] === "+";
      row[x] = row[10 - x] = shade ? 2 : 1;
    }
    return row;
  });
  // Alternating tripod gait: left-front, right-middle and left-hind move together.
  const frame = (phase: number) =>
    legs.flatMap((base, i) => {
      const rest = base + (i === 0 ? -1 : i === 2 ? 1 : 0);
      return [0, 1].flatMap((side): [number, number][] => {
        const lifted = (i + side) % 2 === phase;
        const foot = Math.max(2, Math.min(9, rest + (lifted ? -1 : 0)));
        return [
          [side === 0 ? 1 : 9, base],
          [side === 0 ? 0 : 10, foot],
        ];
      });
    });
  return { body, frames: [frame(0), frame(1)] };
}

export interface SpritePaths {
  /** Rows 0 and 1, apart so they can twitch. */
  antennae: string;
  solid: string;
  shade: string;
  legs: [string, string];
  /** The body split into its rim and the rest, for the offline ghost. */
  outline: string;
  inner: string;
}

const pixel = (x: number, y: number) => `M${x} ${y}h1v1h-1z`;
const cache = new Map<string, SpritePaths>();

export function spritePaths(name: string): SpritePaths {
  const hit = cache.get(name);
  if (hit) return hit;
  const { body, frames } = bugSprite(name);
  const paths = { antennae: "", solid: "", shade: "", outline: "", inner: "" };
  body.forEach((row, y) =>
    row.forEach((cell, x) => {
      if (!cell) return;
      if (y < 2) paths.antennae += pixel(x, y);
      else if (cell === 1) paths.solid += pixel(x, y);
      else paths.shade += pixel(x, y);
      const inside = body[y - 1]?.[x] && body[y + 1]?.[x] && row[x - 1] && row[x + 1];
      if (inside) paths.inner += pixel(x, y);
      else paths.outline += pixel(x, y);
    }),
  );
  const [a, b] = frames.map((f) => f.map(([x, y]) => pixel(x, y)).join(""));
  const out: SpritePaths = { ...paths, legs: [a, b] };
  cache.set(name, out);
  return out;
}
