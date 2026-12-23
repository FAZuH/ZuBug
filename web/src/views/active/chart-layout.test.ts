import { describe, expect, test } from "bun:test";

import { STATE_ORDER, TRANSITIONS, type AgentStateId } from "@/lib/agent-machine";

import {
  GAP,
  LINE,
  chartLayout,
  slotsFor,
  type ChartLayout,
  type LayoutInput,
  type Rect,
  type SlotOptions,
} from "./chart-layout";

const WIDTHS = Array.from({ length: 1600 - 320 + 1 }, (_, i) => 320 + i);

const INPUTS: [string, LayoutInput][] = [
  ["quiet day", { online: 7, ready: 5, finished: 9 }],
  ["no history yet", { online: 0, ready: 0, finished: null }],
  ["crowded, big numbers", { online: 60, ready: 120, finished: 148 }],
  ["pause button in the middle", { online: 7, ready: 5, finished: 9, button: "paused" }],
  ["resume button in a cell", { online: 38, ready: 24, finished: 90, button: "working" }],
  ["several paused, with their button", { online: 7, ready: 5, finished: 9, paused: 3, button: "paused" }],
];

const rect = (x: number, y: number, w: number, h: number): Rect => ({ x, y, w, h });
const overlap = (a: Rect, b: Rect) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
const inside = (a: Rect, b: Rect) => a.x >= b.x && a.y >= b.y && a.x + a.w <= b.x + b.w && a.y + a.h <= b.y + b.h;

/** Every trail segment as a 2 px strip, every arrowhead as its 8 px box. */
function trailBoxes(layout: ChartLayout): Rect[] {
  return layout.edges.flatMap((edge) => {
    const segments = edge.points.slice(1).map((q, i) => {
      const p = edge.points[i];
      return rect(Math.min(p.x, q.x) - 1, Math.min(p.y, q.y) - 1, Math.abs(q.x - p.x) + 2, Math.abs(q.y - p.y) + 2);
    });
    const ends = [edge.points[edge.points.length - 1], ...(edge.twoWay ? [edge.points[0]] : [])];
    return [...segments, ...ends.map((p) => rect(p.x - 4, p.y - 4, 8, 8))];
  });
}

const labelBoxes = (layout: ChartLayout) => layout.labels.map((l) => ({ key: l.key, box: rect(l.x, l.y, l.w, LINE) }));
const cellList = (layout: ChartLayout) => STATE_ORDER.map((id) => ({ id, box: layout.cells[id] }));

function faults(layout: ChartLayout): string[] {
  const out: string[] = [];
  const page = rect(0, 0, layout.width, layout.height);
  const labels = labelBoxes(layout);
  const trails = trailBoxes(layout);
  for (const { id, box } of cellList(layout)) {
    if (!inside(box, page)) out.push(id + " leaves the chart");
    for (const other of cellList(layout)) if (other.id > id && overlap(box, other.box)) out.push(id + " overlaps " + other.id);
    if (trails.some((t) => overlap(t, box))) out.push("a trail runs into " + id);
  }
  for (const [i, label] of labels.entries()) {
    if (!inside(label.box, page)) out.push("label " + label.key + " leaves the chart");
    if (![label.box.x, label.box.y, label.box.w].every(Number.isInteger)) out.push("label " + label.key + " between pixels");
    for (const { id, box } of cellList(layout)) if (overlap(label.box, box)) out.push("label " + label.key + " on " + id);
    if (trails.some((t) => overlap(t, label.box))) out.push("label " + label.key + " on a trail");
    for (const other of labels.slice(i + 1)) if (overlap(label.box, other.box)) out.push(label.key + " on " + other.key);
  }
  for (const edge of layout.edges) {
    for (const [i, q] of edge.points.slice(1).entries()) {
      const p = edge.points[i];
      if (p.x !== q.x && p.y !== q.y) out.push(edge.key + " has a slanted segment");
    }
  }
  return out;
}

/** Distance from a point to the border of a box, 0 outside of reach. */
function fromBorder(p: { x: number; y: number }, box: Rect): number {
  const dx = Math.max(box.x - p.x, 0, p.x - box.x - box.w);
  const dy = Math.max(box.y - p.y, 0, p.y - box.y - box.h);
  return dx + dy;
}

function endFaults(layout: ChartLayout): string[] {
  const start = rect(layout.initial.x - 6, layout.initial.y - 6, 12, 12);
  const box = (end: string): Rect =>
    end === "online" || end === "loop" ? layout.online : end === "initial" ? start : layout.cells[end as AgentStateId];
  return layout.edges.flatMap((edge) => {
    const first = edge.points[0];
    const last = edge.points[edge.points.length - 1];
    const out: string[] = [];
    // The compact pause trail hangs under the four loop states, not a state.
    if (edge.from !== "loop") {
      const d = fromBorder(first, box(edge.from));
      // Inside the Online region the trail ends on its border line.
      if (edge.from === "initial" ? d > 1 : d !== GAP) out.push(edge.key + " does not start at " + edge.from);
    }
    if (fromBorder(last, box(edge.to)) !== GAP) out.push(edge.key + " does not end at " + edge.to);
    return out;
  });
}

describe.each(INPUTS)("chart geometry, %s", (_name, input) => {
  test("cells, trails, arrowheads and labels stay inside and apart at every width", () => {
    const found = WIDTHS.flatMap((w) => faults(chartLayout(w, input)).map((f) => w + " " + f));
    expect(found.slice(0, 8)).toEqual([]);
  });

  test("every trail starts and ends at the border of the right thing at every width", () => {
    const found = WIDTHS.flatMap((w) => endFaults(chartLayout(w, input)).map((f) => w + " " + f));
    expect(found.slice(0, 8)).toEqual([]);
  });

  test("every transition of the machine has a trail", () => {
    const found = [320, 639, 640, 790, 1060, 1600].flatMap((w) => {
      const drawn = new Set(chartLayout(w, input).edges.flatMap((e) => e.ids));
      return TRANSITIONS.filter((t) => !drawn.has(t.id)).map((t) => w + " " + t.id);
    });
    expect(found).toEqual([]);
  });

  test("Busy and Working are as tall as each other, and Idle and Holding", () => {
    const found = WIDTHS.filter((w) => {
      const { cells } = chartLayout(w, input);
      return cells.busy.h !== cells.working.h || cells.idle.h !== cells.holding.h;
    });
    expect(found).toEqual([]);
  });
});

describe("height and crowd", () => {
  test("one agent changing its state does not change the chart", () => {
    // The layout only knows how many are online, never who is where.
    const before = chartLayout(790, { online: 26, ready: 5, finished: 9 });
    const after = chartLayout(790, { online: 26, ready: 4, finished: 10 });
    expect(after.height).toBe(before.height);
  });

  test("a second paused agent grows the Paused cell, not the chart", () => {
    const one = chartLayout(790, { online: 7, ready: 5, finished: 9, paused: 1 });
    const two = chartLayout(790, { online: 7, ready: 5, finished: 9, paused: 2 });
    expect([two.cells.paused.h > one.cells.paused.h, two.height]).toEqual([true, one.height]);
  });

  test("a crowd makes the rows taller than a quiet day", () => {
    const quiet = chartLayout(790, { online: 7, ready: 5, finished: 9 });
    const crowd = chartLayout(790, { online: 38, ready: 5, finished: 9 });
    expect(crowd.cells.working.h).toBeGreaterThan(quiet.cells.working.h);
  });
});

const COUNTS = Array.from({ length: 81 }, (_, i) => i);
const CELLS: [string, Rect, SlotOptions][] = [
  ["a phone cell", rect(11, 66, 132, 132), { head: 38, labels: true, step: 44 }],
  ["a phone cell for fingers", rect(11, 66, 151, 264), { head: 38, labels: true, step: 44, minPitch: 44 }],
  ["a phone cell with a button", rect(11, 66, 151, 132), { head: 71, labels: true, step: 44 }],
  ["a laptop cell", rect(22, 44, 251, 165), { head: 55, labels: true, step: 55 }],
  ["a wide crowded cell", rect(22, 44, 349, 297), { head: 55, labels: true, step: 55 }],
  ["the offline strip", rect(0, 600, 790, 88), { head: 22, left: 187, right: 66, labels: true, step: 55 }],
  ["the phone offline strip", rect(0, 500, 358, 88), { head: 21, left: 121, right: 55, labels: true, step: 44 }],
];

function slotFaults(cell: Rect, options: SlotOptions, count: number, extra: number): string[] {
  const got = slotsFor(cell, count, options, extra);
  const all = got.more ? [...got.slots, got.more] : got.slots;
  const out: string[] = [];
  for (const [i, a] of all.entries()) {
    if (!inside(a, cell)) out.push("slot " + i + " leaves the cell");
    if (all.slice(i + 1).some((b) => overlap(a, b))) out.push("slot " + i + " overlaps another");
  }
  if (got.slots.length + got.hidden !== count) out.push("agents got lost");
  if ((got.hidden > 0 || extra > 0) && !got.more) out.push("nothing says that more exist");
  if (options.minPitch && all.some((s) => s.h < options.minPitch!)) out.push("too small for a finger");
  return out;
}

describe.each(CELLS)("places in %s", (_name, cell, options) => {
  test.each([0, 3])("0 to 80 bugs stay inside and apart, %p older ones besides", (extra) => {
    const found = COUNTS.flatMap((n) => slotFaults(cell, options, n, extra).map((f) => n + " bugs: " + f));
    expect(found.slice(0, 8)).toEqual([]);
  });
});

describe("how bugs are shown", () => {
  const laptop = rect(22, 44, 251, 165);
  const options: SlotOptions = { head: 55, labels: true, step: 55 };

  test("two in a laptop cell carry their names", () => {
    expect(slotsFor(laptop, 2, options).mode).toBe("labelled");
  });

  test("one column while its rows are enough, so no name is cut for nothing", () => {
    const got = slotsFor(rect(22, 44, 351, 187), 3, options);
    expect(got.slots.map((s) => [s.x, s.w])).toEqual(Array(3).fill([33, 329]));
  });

  test("a second column when the rows are full", () => {
    const got = slotsFor(rect(22, 44, 351, 187), 4, options);
    expect([got.mode, new Set(got.slots.map((s) => s.x)).size]).toEqual(["labelled", 2]);
  });

  test("a cell a little taller names a third, with the rows closer together", () => {
    const got = slotsFor(rect(22, 44, 251, 187), 3, options);
    expect([got.mode, got.slots[2].y - got.slots[1].y]).toEqual(["labelled", 44]);
  });

  test("more than the names have room for become a grid of full-size bugs", () => {
    const got = slotsFor(laptop, 3, options);
    expect([got.mode, got.scale]).toEqual(["grid", 4]);
  });

  test("a crowd gets smaller bugs before any is hidden", () => {
    const got = slotsFor(laptop, 17, options);
    expect([got.scale, got.hidden]).toEqual([2, 0]);
  });
});
