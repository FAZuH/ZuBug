import { describe, expect, test } from "bun:test";
import { gen, property } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";

import type { LiveAgent } from "@/lib/agent-machine";
import type { ClaimSpan } from "@/lib/work";

import {
  CHAR,
  MAX_TRACKS,
  MIN_BAR,
  assignTracks,
  axisTicks,
  barGeometry,
  spanSentence,
  tally,
  timeWindow,
  timelineRows,
  unloadedWidth,
  type Bar,
} from "./timeline-layout";

const HOUR = 3_600_000;
const DAY = 24 * HOUR;
// Built from local fields, so the tests read the same in every time zone.
const NOW = new Date(2026, 11, 24, 16, 20).getTime();
const at = (hours: number) => NOW - hours * HOUR;

function span(agent: string, from: number | null, to: number | null, extra: Partial<ClaimSpan> = {}): ClaimSpan {
  return {
    agent,
    workId: "2026-12-23-wave-03/poc",
    kind: "poc",
    hunt: "2026-12-23-wave-03",
    start: from === null ? null : at(from),
    end: to === null ? null : at(to),
    outcome: to === null ? "open" : "done",
    note: "",
    ...extra,
  };
}

function agent(name: string, state: LiveAgent["state"]): LiveAgent {
  return { name, state, machine: "", session: "", project: "", firstSeen: null, lastSeen: null, work: [], stopped: false, resumeTo: null, reports: true, broken: false };
}

const day = timeWindow(NOW, 1);

describe("timelineRows", () => {
  test("orders who is active now first, in roster order, then by last activity", () => {
    const rows = timelineRows(
      [span("gone-old", 9, 8), span("idle", 3, 2), span("working", 20, 19), span("gone-new", 2, 1), span("holding", 5, null)],
      [agent("idle", "idle"), agent("working", "working"), agent("holding", "holding")],
      day,
    );
    expect(rows.map((r) => r.agent)).toEqual(["working", "holding", "idle", "gone-new", "gone-old"]);
  });

  test("leaves out agents whose claims all ended before the window", () => {
    expect(timelineRows([span("old", 30, 25), span("new", 30, 23)], [], day).map((r) => r.agent)).toEqual(["new"]);
  });

  test("clips a span that started before the window and says so", () => {
    const [row] = timelineRows([span("a", 30, 23)], [], day);
    expect([row.bars[0].from, row.bars[0].to, row.bars[0].cut]).toEqual([day.start, at(23), true]);
  });

  test("lets a held claim run to now", () => {
    const [row] = timelineRows([span("a", 2, null)], [], day);
    expect(row.bars[0].to).toBe(NOW);
  });

  test("draws an unknown start as a short stub before the end, not as a day of work", () => {
    const [row] = timelineRows([span("a", null, 3, { outcome: "lapsed" })], [], day);
    expect([row.bars[0].to - row.bars[0].from, row.bars[0].cut]).toEqual([HOUR, false]);
  });

  test("puts overlapping claims of one agent on two tracks", () => {
    const [row] = timelineRows([span("a", 5, 3), span("a", 4, 2), span("a", 2, 1)], [], day);
    expect([row.tracks, row.bars.map((b) => b.track)]).toEqual([2, [0, 1, 0]]);
  });
});

describe("assignTracks", () => {
  const intervals = gen.array(
    gen.tuple(gen.int({ min: 0, max: 200 }), gen.int({ min: 1, max: 60 })).map(([from, length]) => ({ from, to: from + length })),
    { maxLength: 40 },
  );

  propTest(
    "intervals on one track never overlap while there are tracks left",
    property(intervals, (list) => {
      const sorted = [...list].sort((a, b) => a.from - b.from);
      const tracks = assignTracks(sorted);
      const clashes = sorted.flatMap((a, i) =>
        sorted.slice(i + 1).filter((b, j) => tracks[i] === tracks[i + 1 + j] && tracks[i] < MAX_TRACKS - 1 && b.from < a.to),
      );
      expect(clashes.length, "clashes").toBe(0);
      expect(tracks.every((t) => t >= 0 && t < MAX_TRACKS), "in-range").toBe(true);
    }),
  );
});

describe("barGeometry", () => {
  const bar = (from: number, to: number): Bar => ({ span: span("a", from, to), from: at(from), to: at(to), cut: false, track: 0 });

  test("places a bar on whole pixels", () => {
    expect(barGeometry(bar(12, 6), null, day, 960)).toMatchObject({ left: 480, width: 240 });
  });

  test("keeps a very short claim visible as a 3 px mark", () => {
    expect(barGeometry(bar(12, 11.999), null, day, 960).width).toBe(MIN_BAR);
  });

  test("sets the result glyph after a bar that is too narrow for it, when there is room", () => {
    expect(barGeometry(bar(12, 11.8), null, day, 960).glyph).toBe("after");
    expect(barGeometry(bar(12, 11.8), bar(11.7, 10), day, 960).glyph).toBe("none");
  });

  test("leaves short bars bare where an hour is narrow", () => {
    expect(barGeometry(bar(12, 11.8), null, day, 320).glyph).toBe("none");
    expect(barGeometry(bar(12, 11.8), null, timeWindow(NOW, 7), 960).glyph).toBe("none");
  });

  test("shows the kind only when it fits beside the glyph", () => {
    expect([barGeometry(bar(12, 6), null, day, 960).label, barGeometry(bar(12, 11), null, day, 960).label]).toEqual([true, false]);
  });

  propTest(
    "every bar stays inside the plot and is at least 3 px wide",
    property(
      gen.tuple(gen.float64({ min: 0, max: 24 }), gen.float64({ min: 0, max: 24 }), gen.int({ min: 40, max: 2000 })),
      ([a, b, width]) => {
        const g = barGeometry(bar(Math.max(a, b), Math.min(a, b)), null, day, width);
        expect(Number.isInteger(g.left) && Number.isInteger(g.width), "whole").toBe(true);
        expect(g.left >= 0 && g.left + g.width <= width, "inside").toBe(true);
        expect(g.width >= MIN_BAR, "visible").toBe(true);
      },
    ),
  );
});

describe("axisTicks", () => {
  const labelled = (width: number, days: 1 | 7 = 1) => axisTicks(timeWindow(NOW, days), width).filter((t) => t.labelX !== null);

  test("marks every three hours of local time and dates midnight", () => {
    expect(labelled(1000).map((t) => t.label)).toEqual(["18:00", "21:00", "24 Dec", "03:00", "06:00", "09:00", "12:00", "15:00"]);
  });

  test("marks each midnight of a week", () => {
    const ticks = axisTicks(timeWindow(NOW, 7), 900);
    expect(ticks.map((t) => new Date(t.at).getHours())).toEqual([0, 0, 0, 0, 0, 0, 0]);
  });

  test("thins the labels on a narrow plot but keeps the lines", () => {
    const narrow = axisTicks(timeWindow(NOW, 1), 260);
    expect([narrow.length, narrow.filter((t) => t.labelX !== null).length < 5]).toEqual([8, true]);
  });

  propTest(
    "labels never overlap each other or leave the plot, at any time and width",
    property(
      gen.tuple(gen.int({ min: 0, max: 400 * 24 }), gen.int({ min: 60, max: 2400 }), gen.constantFrom(1 as const, 7 as const)),
      ([hours, width, days]) => {
        const ticks = axisTicks(timeWindow(NOW + hours * HOUR, days), width);
        const boxes = ticks.filter((t) => t.labelX !== null).map((t) => [t.labelX!, t.labelX! + t.label.length * CHAR]);
        const sorted = boxes.sort((a, b) => a[0] - b[0]);
        expect(sorted.every(([l, r]) => l >= 0 && r <= width), "inside").toBe(true);
        expect(sorted.every(([l], i) => i === 0 || l >= sorted[i - 1][1] + CHAR), "apart").toBe(true);
      },
    ),
  );
});

describe("unloadedWidth", () => {
  test("is nothing when everything is loaded", () => {
    expect(unloadedWidth(timeWindow(NOW, 7), 0, 700)).toBe(0);
  });

  test("covers the part of the window before what is loaded", () => {
    expect(unloadedWidth(timeWindow(NOW, 7), NOW - DAY, 700)).toBe(600);
  });
});

describe("tally", () => {
  test("counts each claim once by how it ended", () => {
    const rows = timelineRows(
      [span("a", 9, 8), span("a", 7, 6, { outcome: "blocked" }), span("b", 5, 4, { outcome: "lapsed" }), span("b", 3, null), span("b", 4, 3.5, { outcome: "unknown" })],
      [],
      day,
    );
    expect(tally(rows)).toEqual({ total: 5, done: 1, blocked: 1, failed: 0, canceled: 0, lapsed: 1, open: 1, unknown: 1 });
  });
});

describe("failed and canceled claims", () => {
  const rows = timelineRows([span("a", 9, 8, { outcome: "failed" }), span("a", 7, 6, { outcome: "canceled" })], [], day);

  test("are counted under their own words", () => {
    expect([tally(rows).failed, tally(rows).canceled]).toEqual([1, 1]);
  });

  // The kind fits a plain bar of this width, but not beside the warm end block.
  test.each([
    ["failed", false],
    ["canceled", true],
  ] as const)("%s: room for the kind is %p on a short bar", (outcome, label) => {
    const bar = rows[0].bars[0];
    const wide = { ...bar, from: at(2.6), to: at(1), span: { ...bar.span, outcome } };
    expect(barGeometry(wide, null, day, 600).label).toBe(label);
  });

  test("say their reason", () => {
    expect(spanSentence(span("a", 2, 1, { outcome: "failed", note: "target is gone" }), NOW, "")).toBe(
      "poc, 14:20 to 15:20, 1 h, failed, note: target is gone",
    );
  });
});

describe("spanSentence", () => {
  test("says kind, time and result", () => {
    expect(spanSentence(span("a", 2, 1), NOW, "")).toBe("poc, 14:20 to 15:20, 1 h, done");
  });

  test("dates a time that is not today and runs a held claim to now", () => {
    expect(spanSentence(span("a", 20, null), NOW, "ferrostack/copperkettle")).toBe(
      "poc, 23 Dec 20:20 to now, 20 h, still held, ferrostack/copperkettle",
    );
  });

  test("says the day of an older claim once", () => {
    expect(spanSentence(span("a", 30, 29), NOW, "")).toBe("poc, 23 Dec 10:20 to 11:20, 1 h, done");
  });

  test("admits an unknown start and adds the note", () => {
    expect(spanSentence(span("a", null, 1, { outcome: "blocked", note: "Rate limited" }), NOW, "")).toBe(
      "poc, ended 15:20, blocked, note: Rate limited",
    );
  });
});
