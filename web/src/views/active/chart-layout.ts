// Geometry of the state chart. Pure: a width and a few counts in, everything out
// in CSS px. One grid unit is 11 px, the pixel font's native size and the
// sprite's column count.
import type { AgentStateId, TransitionEnd, TransitionId } from "@/lib/agent-machine";
import type { WalkEdge } from "@/lib/walk";

export const U = 11;
/** Advance of one character of the pixel font at 11 px. */
export const CHAR = 7;
/** Line box of the pixel font at 11 px. */
export const LINE = 14;
/** Between a cell border and the trail that meets it. */
export const GAP = 5;
/** Below this width the chart is the phone arrangement. */
export const COMPACT_BELOW = 640;

export interface Point {
  x: number;
  y: number;
}

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface ChartEdge extends WalkEdge {
  key: string;
  /** The transitions this trail stands for. */
  ids: TransitionId[];
  /** "loop": under the four online states at once (the phone pause trail). */
  from: TransitionEnd | "loop";
  to: TransitionEnd;
  twoWay: boolean;
}

export interface LabelPart {
  text: string;
  /** A number that leads somewhere. */
  link?: "ready" | "finished";
}

export interface ChartLabel {
  key: string;
  /** Lights up together with these. */
  ids: TransitionId[];
  x: number;
  y: number;
  w: number;
  parts: LabelPart[];
}

export interface ChartLayout {
  width: number;
  height: number;
  compact: boolean;
  online: Rect;
  cells: Record<AgentStateId, Rect>;
  edges: ChartEdge[];
  labels: ChartLabel[];
  initial: Point;
}

export interface LayoutInput {
  /** Agents online: the rows grow with them, never with one cell alone. */
  online: number;
  /** null while the work is not loaded. */
  ready: number | null;
  /** null while the history is not loaded. */
  finished: number | null;
  /** Agents in Paused: from two on the cell grows into the room below it. */
  paused?: number;
  /** The cell that holds a Pause or Resume button. */
  button?: AgentStateId | null;
}

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
const right = (r: Rect) => r.x + r.w;
const bottom = (r: Rect) => r.y + r.h;
const textWidth = (parts: LabelPart[]) => (parts.reduce((n, p) => n + p.text.length + 1, 0) - 1) * CHAR;
const at = (x: number, y: number): Point => ({ x, y });

/** Height of the two cell rows: taller for a crowd, in steps. */
function rowHeight(compact: boolean, cellW: number, online: number): number {
  // Wide: three named bugs fit, an ordinary day in Working.
  const base = (compact ? 12 : 17) * U;
  const max = (compact ? 24 : 27) * U;
  const columns = Math.max(1, Math.floor((cellW - U) / (4 * U)));
  // Working holds the most: room for a little under half of everyone.
  const need = Math.ceil(Math.ceil(online * 0.45) / 4) * 4;
  const head = (compact ? 3.5 : 5) * U;
  const height = head + Math.ceil(need / columns) * 4 * U + U / 2;
  return clamp(Math.ceil(height / U) * U, base, max);
}

export function chartLayout(width: number, input: LayoutInput): ChartLayout {
  const W = Math.max(300, Math.floor(width));
  const compact = W < COMPACT_BELOW;
  const pad = compact ? U : 2 * U;
  const gapX = compact ? 3 * U : clamp(Math.round(W * 0.32), 22 * U, 30 * U);
  const cellW = Math.floor((W - 2 * pad - gapX) / 2);
  const cellH = rowHeight(compact, cellW, input.online);
  const gapY = (compact ? 5 : 10) * U;
  const y1 = (compact ? 6 : 4) * U;
  const y2 = y1 + cellH + gapY;
  const xl = pad;
  const xr = W - pad - cellW;
  const loopBottom = y2 + cellH;

  const busy = { x: xl, y: y1, w: cellW, h: cellH };
  const working = { x: xr, y: y1, w: cellW, h: cellH };
  const idle = { x: xl, y: y2, w: cellW, h: cellH };
  const holding = { x: xr, y: y2, w: cellW, h: cellH };
  const extra = input.button === "paused" ? 4 * U : 0;
  let paused: Rect;
  let onlineH: number;
  if (compact) {
    paused = { x: xl, y: loopBottom + 4 * U, w: W - 2 * pad, h: 8 * U + extra };
    onlineH = bottom(paused) + U;
  } else {
    const pw = clamp(gapX - 6 * U, 16 * U, 20 * U);
    const ph = ((input.paused ?? 0) > 1 ? 13 : 9) * U;
    paused = { x: Math.round((W - pw) / 2), y: Math.round((y1 + loopBottom - 9 * U) / 2), w: pw, h: ph + extra };
    onlineH = loopBottom + 5 * U;
  }
  const online = { x: 0, y: 0, w: W, h: onlineH };
  const offline = { x: 0, y: onlineH + (compact ? 4 : 5) * U, w: W, h: 8 * U };
  const cells: Record<AgentStateId, Rect> = { busy, working, idle, holding, paused, offline };

  const edges: ChartEdge[] = [];
  const labels: ChartLabel[] = [];
  const edge = (
    key: TransitionId,
    from: TransitionEnd,
    to: TransitionEnd,
    points: Point[],
    more: Partial<ChartEdge> = {},
  ) => edges.push({ key, ids: [key], from, to, points, twoWay: false, ...more });
  /** `x` is the left end, the right end or the middle of the text. */
  const label = (
    key: string,
    ids: TransitionId[],
    x: number,
    y: number,
    anchor: "start" | "middle" | "end",
    parts: LabelPart[],
  ) => {
    const w = textWidth(parts);
    const left = anchor === "start" ? x : anchor === "end" ? x - w : x - w / 2;
    labels.push({ key, ids, x: Math.round(left), y: Math.round(y), w, parts });
  };

  const ready: LabelPart[] = input.ready === null ? [] : [{ text: input.ready + " ready", link: "ready" }];
  const finished: LabelPart[] = input.finished === null ? [] : [{ text: input.finished + " in 24 h", link: "finished" }];
  const vx = (c: Rect, f: number) => Math.round(c.x + c.w * f);
  const middle = W / 2;

  label("online", [], 2 * U, U + 3, "start", [{ text: "Online" }]);

  // The loop. Two lanes per side, one per direction.
  const laneTop = busy.y + 5 * U;
  const laneTop2 = laneTop + (compact ? 3 : 4) * U;
  edge("claim", "busy", "working", [at(right(busy) + GAP, laneTop), at(working.x - GAP, laneTop)]);
  edge("finish", "working", "busy", [at(working.x - GAP, laneTop2), at(right(busy) + GAP, laneTop2)]);
  if (compact) {
    // The gap is too narrow for words: a key above the cells names both arrows.
    label("claim", ["claim"], U, 3 * U, "start", [{ text: "→ claims" }, ...ready]);
    label("finish", ["finish"], W - U, 3 * U, "end", [{ text: "← finishes" }, ...finished]);
  } else {
    label("claim", ["claim"], middle, laneTop - LINE - 6, "middle", [{ text: "claims work" }, ...ready]);
    label("finish", ["finish"], middle, laneTop2 + 7, "middle", [{ text: "finishes" }, ...finished]);
  }

  const labelY = bottom(busy) + gapY / 2 - LINE / 2;
  const f1 = compact ? 0.16 : 0.2;
  const f2 = 0.6;
  const vertical = (key: TransitionId, from: AgentStateId, to: AgentStateId, x: number, word: string) => {
    const up = cells[to].y < cells[from].y;
    const [a, b] = up ? [cells[from].y - GAP, bottom(cells[to]) + GAP] : [bottom(cells[from]) + GAP, cells[to].y - GAP];
    edge(key, from, to, [at(x, a), at(x, b)]);
    label(key, [key], x + 10, labelY, "start", [{ text: word }]);
  };
  vertical("start", "idle", "busy", vx(idle, f1), "starts");
  vertical("stop", "busy", "idle", vx(idle, f2), "stops");
  vertical("start-claimed", "holding", "working", vx(holding, f1), "starts");
  vertical("stop-claimed", "working", "holding", vx(holding, f2), "stops");

  const laneBottom = compact ? idle.y + 2 * U : idle.y + Math.round(cellH * 0.62);
  edge("expire", "holding", "idle", [at(holding.x - GAP, laneBottom), at(right(idle) + GAP, laneBottom)]);
  if (compact) {
    label("expire", ["expire"], middle, idle.y - 2 * LINE - 2, "middle", [{ text: "lease" }]);
    label("expire-2", ["expire"], middle, idle.y - LINE - 2, "middle", [{ text: "ends" }]);
  } else {
    label("expire", ["expire"], middle, laneBottom + 7, "middle", [{ text: "lease ends" }]);
  }

  // Pause is yours alone. Resume returns to the state it was paused from.
  const pauses: TransitionId[] = ["pause-busy", "pause-idle", "pause-working", "pause-holding"];
  if (compact) {
    const x = vx(holding, 0.5);
    edges.push({
      key: "pause",
      ids: pauses,
      from: "loop",
      to: "paused",
      points: [at(x, loopBottom + GAP), at(x, paused.y - GAP)],
      twoWay: true,
      corridor: { at: "start", y: loopBottom + 2 * U },
    });
    label("pause", pauses, x - 10, loopBottom + 8, "end", [{ text: "pause / resume" }]);
  } else {
    const inL = Math.round((right(busy) + paused.x) / 2);
    const inR = W - inL;
    const pu = paused.y + 3 * U;
    const pd = paused.y + 6 * U;
    const outU = bottom(busy) - U;
    const outD = idle.y + U;
    const spoke = (key: TransitionId, from: AgentStateId, x0: number, x1: number, x2: number, y0: number, y3: number) =>
      edge(key, from, "paused", [at(x0, y0), at(x1, y0), at(x1, y3), at(x2, y3)], { twoWay: true });
    spoke("pause-busy", "busy", right(busy) + GAP, inL, paused.x - GAP, outU, pu);
    spoke("pause-idle", "idle", right(idle) + GAP, inL, paused.x - GAP, outD, pd);
    spoke("pause-working", "working", working.x - GAP, inR, right(paused) + GAP, outU, pu);
    spoke("pause-holding", "holding", holding.x - GAP, inR, right(paused) + GAP, outD, pd);
    // One label under the Paused cell names all four spokes.
    label("pause", pauses, middle, bottom(paused) + 7, "middle", [{ text: "pause / resume" }]);
  }

  // The heartbeat: the border of the whole Online region.
  const hx = Math.round(W / 2);
  const hy = onlineH + (offline.y - onlineH) / 2 - LINE / 2;
  const corridor = compact ? onlineH - U / 2 : onlineH - 2 * U;
  edge("lost", "online", "offline", [at(hx - 2 * U, onlineH + GAP), at(hx - 2 * U, offline.y - GAP)], {
    corridor: { at: "start", y: Math.round(corridor) },
  });
  edge("back", "offline", "online", [at(hx + 2 * U, offline.y - GAP), at(hx + 2 * U, onlineH + GAP)], {
    corridor: { at: "end", y: Math.round(corridor) },
  });
  label("lost", ["lost"], hx - 2 * U - 10, hy, "end", [{ text: compact ? "no heartbeat" : "no heartbeat for 2 min" }]);
  label("back", ["back"], hx + 2 * U + 10, hy, "start", [{ text: "heartbeat" }]);

  const initial = at(vx(idle, 0.2), loopBottom + 3 * U + (compact ? 0 : 5));
  edge("first", "initial", "idle", [at(initial.x, initial.y - 6), at(initial.x, loopBottom + GAP)]);
  label("first", ["first"], initial.x + 14, initial.y - LINE / 2, "start", [{ text: "first heartbeat" }]);

  return { width: W, height: bottom(offline), compact, online, cells, edges, labels, initial };
}

export interface SlotOptions {
  /** From the cell's top to the first bug. */
  head: number;
  /** From the cell's left and right borders. */
  left?: number;
  right?: number;
  /** Kept free at the bottom. */
  foot?: number;
  /** Few bugs may carry their names. */
  labels?: boolean;
  /** Distance between two labelled rows. */
  step?: number;
  /** Smallest distance between two bugs, for fingers. */
  minPitch?: number;
}

export interface Slots {
  mode: "empty" | "labelled" | "grid";
  /** CSS px per sprite cell. */
  scale: 2 | 3 | 4;
  slots: Rect[];
  /** How many of `count` got no place. */
  hidden: number;
  /** Where "+12" goes. */
  more: Rect | null;
}

/** Narrowest and widest column that shows a bug with its name beside it. */
const LABEL_COLUMN = 15 * U;
const LABEL_COLUMN_MAX = 23 * U;
const LABELLED_HEIGHT = 40;

/**
 * Where the bugs of one cell stand. `extra` are agents that never get a bug
 * here (offline for long) but must be counted in the "+n".
 */
export function slotsFor(cell: Rect, count: number, options: SlotOptions, extra = 0): Slots {
  const { head, left = U, right: rightPad = U, foot = 0, minPitch = 0 } = options;
  const area = { x: cell.x + left, y: cell.y + head, w: cell.w - left - rightPad, h: cell.h - head - foot };
  if (count === 0 && extra === 0) return { mode: "empty", scale: 4, slots: [], hidden: 0, more: null };

  if (options.labels && extra === 0 && area.w >= 120) {
    const h = Math.max(LABELLED_HEIGHT, minPitch);
    const rowsAt = (step: number) => (area.h >= h ? Math.floor((area.h - h) / step) + 1 : 0);
    // Airy rows while they are enough, else as close as they go.
    const airy = Math.max(options.step ?? 5 * U, h + 4);
    const most = Math.max(1, Math.floor((area.w + U) / LABEL_COLUMN));
    // As few columns as will do: a second one halves the room for every name.
    for (let columns = 1; columns <= most; columns++) {
      const step = [airy, h + 4].find((s) => count <= columns * rowsAt(s));
      if (step === undefined) continue;
      const column = Math.floor((area.w + U) / columns);
      // Side by side, bugs stay near each other rather than spread across.
      const pitch = columns > 1 ? Math.min(column, LABEL_COLUMN_MAX) : column;
      const slots = Array.from({ length: count }, (_, i) => ({
        x: area.x + (i % columns) * pitch,
        y: area.y + Math.floor(i / columns) * step,
        w: pitch - U,
        h,
      }));
      return { mode: "labelled", scale: 4, slots, hidden: 0, more: null };
    }
  }

  const wanted = count + (extra > 0 ? 1 : 0);
  for (const scale of [4, 3, 2] as const) {
    const w = Math.max(11 * scale, minPitch);
    // Room for the lease notches under the sprite.
    const h = Math.max(10 * scale + 6, minPitch);
    const px = Math.max(11 * scale + U, minPitch);
    const py = Math.max(10 * scale + U + 3, minPitch);
    const columns = Math.max(1, Math.floor((area.w - w) / px) + 1);
    const rows = Math.max(1, Math.floor((area.h - h) / py) + 1);
    const fits = columns * rows;
    if (wanted > fits && scale !== 2) continue;
    const slot = (i: number): Rect => ({
      x: area.x + (i % columns) * px,
      y: area.y + Math.floor(i / columns) * py,
      w,
      h,
    });
    const shown = wanted > fits ? Math.min(count, fits - 1) : count;
    const hidden = count - shown;
    return {
      mode: "grid",
      scale,
      slots: Array.from({ length: shown }, (_, i) => slot(i)),
      hidden,
      more: hidden > 0 || extra > 0 ? slot(shown) : null,
    };
  }
  throw new Error("unreachable");
}
