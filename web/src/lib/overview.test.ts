import { describe, expect, test } from "bun:test";
import { gen, property } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";

import {
  SEVERITIES,
  alignSeries,
  datedNote,
  findingsInState,
  boardColumns,
  columnWidths,
  dayLabel,
  layoutBoard,
  parseFindings,
  squaresOf,
  stepSquare,
  summarySentence,
  waitingItems,
  type BoardLayout,
  type Finding,
  type Severity,
} from "./overview";

const STATES = [
  "provisional",
  "poc",
  "poc_verified",
  "verified",
  "draft",
  "reportable",
  "submitted",
  "resolved",
  "duplicate",
  "informative",
  "not_applicable",
  "blocked",
  "stale",
];

function finding(n: number, state: string, severity: Severity = "medium"): Finding {
  return {
    key: "quillbug/paperkite/finding-" + n,
    platform: "quillbug",
    handle: "paperkite",
    slug: "finding-" + n,
    id: "finding-" + n,
    title: "Old session stays valid after the invite link",
    program: "quillbug/paperkite",
    state,
    severity,
  };
}

/** `n` findings of one state and severity. */
function many(n: number, state: string, severity: Severity = "medium"): Finding[] {
  return Array.from({ length: n }, (_, i) => finding(i, state, severity));
}

const placed = (board: BoardLayout) => board.bands.flatMap((band) => band.columns);
const keysOn = (board: BoardLayout) =>
  placed(board)
    .flatMap((c) => c.squares)
    .flatMap((s) => s.findings)
    .map((f) => f.key)
    .sort();

describe("parseFindings", () => {
  test("reads the rows of the list and takes the bucket as severity", () => {
    const body = {
      total: 1,
      findings: [
        {
          platform: "nimbus",
          handle: "tinwhistle",
          slug: "f-1",
          id: "F-1",
          title: "Private file can be read",
          state: "draft",
          program: "nimbus/tinwhistle",
          severity_normalized: { label: "Moderate", bucket: "medium" },
        },
      ],
    };

    expect(parseFindings(body)).toEqual({
      total: 1,
      findings: [
        {
          key: "nimbus/tinwhistle/f-1",
          platform: "nimbus",
          handle: "tinwhistle",
          slug: "f-1",
          id: "F-1",
          title: "Private file can be read",
          state: "draft",
          program: "nimbus/tinwhistle",
          severity: "medium",
        },
      ],
    });
  });

  test("a bucket it does not know, or none, is unknown severity; no state is 'no state'", () => {
    const body = { total: 2, findings: [{ slug: "a", severity_normalized: { bucket: "apocalyptic" } }, { slug: "b" }] };

    expect(parseFindings(body).findings.map((f) => [f.severity, f.state])).toEqual([
      ["unknown", "no state"],
      ["unknown", "no state"],
    ]);
  });

  test("two rows with the same address stay two findings with their own keys", () => {
    const row = { platform: "p", handle: "h", slug: "s" };

    expect(new Set(parseFindings({ total: 2, findings: [row, row] }).findings.map((f) => f.key)).size).toBe(2);
  });

  test("a body without a list is an error, rows that are not objects are skipped", () => {
    expect(() => parseFindings({ error: "database error" })).toThrow("findings");
    expect(parseFindings({ findings: [null, 7, "x"] })).toEqual({ total: 0, findings: [] });
  });
});

describe("boardColumns", () => {
  test("the thirteen states keep their places even when empty", () => {
    expect(boardColumns([]).map((c) => c.id)).toEqual(STATES);
  });

  test("a state it does not know gets its own column at the end", () => {
    const columns = boardColumns([finding(1, "triaging")]);

    expect(columns[columns.length - 1]).toMatchObject({ id: "triaging", label: "triaging", group: "other" });
    expect(columns[columns.length - 1].findings).toHaveLength(1);
  });

  test("past three unknown states the rest share one column, so nothing vanishes", () => {
    const columns = boardColumns(["a", "b", "c", "d", "e"].map((state, i) => finding(i, state)));

    expect(columns.slice(13).map((c) => [c.label, c.findings.length])).toEqual([
      ["a", 1],
      ["b", 1],
      ["c", 1],
      ["Other", 2],
    ]);
  });

  test("the worst severity comes first, which is the bottom of the pile", () => {
    const columns = boardColumns([
      finding(1, "draft", "low"),
      finding(2, "draft", "critical"),
      finding(3, "draft", "unknown"),
      finding(4, "draft", "high"),
    ]);

    expect(columns[4].findings.map((f) => f.severity)).toEqual(["critical", "high", "low", "unknown"]);
  });
});

describe("squaresOf", () => {
  test("one square for n findings never mixes severities, so one critical still shows", () => {
    const [column] = boardColumns([...many(12, "provisional", "low"), finding(99, "provisional", "critical")]);

    expect(squaresOf(column.findings, 5).map((s) => [s.severity, s.findings.length])).toEqual([
      ["critical", 1],
      ["low", 5],
      ["low", 5],
      ["low", 2],
    ]);
  });
});

describe("columnWidths", () => {
  test("shares the width equally when every label fits", () => {
    expect(columnWidths([40, 70, 50], 300)).toEqual([100, 100, 100]);
  });

  test("a long label takes what it needs and the others share the rest", () => {
    expect(columnWidths([40, 120, 50], 300)).toEqual([90, 120, 90]);
  });
});

describe("layoutBoard", () => {
  test.each<[number, BoardLayout["mode"]]>([
    [1416, "columns"],
    [1092, "columns"],
    [800, "bands"],
    [759, "rows"],
    [320, "rows"],
  ])("at %p px it stands as %s", (width, mode) => {
    expect(layoutBoard(boardColumns(many(60, "draft")), width, 1).mode).toBe(mode);
  });

  test("few findings get the largest square", () => {
    expect(layoutBoard(boardColumns(many(9, "submitted")), 1092, 1)).toMatchObject({ size: 33, perSquare: 1 });
  });

  test("in rows the squares stay at 22, or a row would grow too tall", () => {
    expect(layoutBoard(boardColumns(many(3, "submitted")), 358, 1).size).toBe(22);
  });

  test("the square shrinks until the tallest pile is under the limit", () => {
    const board = layoutBoard(boardColumns(many(70, "submitted")), 1092, 1);

    expect(board).toMatchObject({ size: 11, perSquare: 1 });
    expect(board.bands[0].height).toBeLessThanOrEqual(220);
  });

  test("when the smallest square is too tall, one square stands for a round number of findings", () => {
    const board = layoutBoard(boardColumns(many(5000, "submitted")), 1092, 1);

    expect(board.perSquare).toBe(20);
    expect(board.bands[0].height).toBeLessThanOrEqual(220);
  });

  test("every pile is as wide as the others, so height compares counts", () => {
    // At this width two columns have room for one square more than the rest.
    const board = layoutBoard(boardColumns(many(9, "resolved")), 1092, 1);

    expect(new Set(placed(board).map((c) => c.across)).size).toBe(1);
  });

  test("an empty board still has its columns and a base height", () => {
    const board = layoutBoard(boardColumns([]), 1092, 1);

    expect(placed(board)).toHaveLength(13);
    expect(board.bands[0].height).toBeGreaterThan(0);
  });

  const stateArb = gen.constantFrom(...STATES, "triaging", "an-unknown-state-with-a-very-long-name");
  const pileArb = gen.tuple(gen.int({ min: 0, max: 700 }), stateArb, gen.constantFrom(...SEVERITIES));
  const boardArb = gen.tuple(
    gen.array(pileArb, { minLength: 0, maxLength: 7 }),
    gen.int({ min: 320, max: 1480 }),
    gen.constantFrom(1, 1.25, 1.5, 2),
  );

  const draw = ([piles, width, dpr]: [[number, string, Severity][], number, number]) => {
    const findings = piles
      .flatMap(([n, state, severity]) => Array<[string, Severity]>(n).fill([state, severity]))
      .map(([state, severity], i) => finding(i, state, severity));
    return { findings, board: layoutBoard(boardColumns(findings), width, dpr), width, dpr };
  };

  propTest(
    "every finding is in exactly one square",
    property(boardArb, (input) => {
      const { findings, board } = draw(input);

      expect(keysOn(board)).toEqual(findings.map((f) => f.key).sort());
    }),
  );

  propTest(
    "squares stay inside their column and pile, on whole device pixels, and never overlap",
    property(boardArb, (input) => {
      const { board, dpr } = draw(input);
      const whole = (v: number) => Math.abs(v * dpr - Math.round(v * dpr)) < 1e-6;
      const faults = board.bands.flatMap((band) =>
        band.columns.flatMap((column) => {
          const outside = column.squares.filter(
            (s) => s.x < 0 || s.y < 0 || s.x + board.size > column.width + 1e-6 || s.y + board.size > band.height + 1e-6,
          );
          const smeared = column.squares.filter((s) => !whole(s.x) || !whole(s.y) || !whole(board.size));
          // All one size on one grid: two overlap only if they share a cell.
          const cells = new Set(column.squares.map((s) => Math.round(s.x / board.pitch) + ":" + Math.round(s.y / board.pitch)));
          const shared = column.squares.length - cells.size;
          return outside.length + smeared.length + shared > 0 ? [column.column.id] : [];
        }),
      );

      expect(faults).toEqual([]);
      expect(board.pitch).toBeGreaterThan(board.size);
    }),
  );

  propTest(
    "columns do not overlap each other and stay inside the board",
    property(boardArb, (input) => {
      const { board, width } = draw(input);
      const faults = board.bands.flatMap((band) =>
        band.columns.filter((c, i) => {
          const next = band.columns[i + 1];
          const past = c.x < 0 || c.x + c.width > width + 1e-6;
          return past || (board.mode !== "rows" && next !== undefined && c.x + c.width > next.x);
        }),
      );

      expect(faults).toEqual([]);
    }),
  );

  propTest(
    "columns start on whole device pixels, so their squares and names stay sharp",
    property(boardArb, (input) => {
      const { board, dpr } = draw(input);
      const smeared = placed(board).filter((c) => Math.abs(c.x * dpr - Math.round(c.x * dpr)) > 1e-6);

      expect(smeared).toEqual([]);
      expect(board.bands.filter((b) => Math.abs(b.height * dpr - Math.round(b.height * dpr)) > 1e-6)).toEqual([]);
    }),
  );
});

describe("stepSquare", () => {
  // Five squares, two across: cells 0 1 on the floor, 2 3 above, 4 on top.
  test.each<[string, number, number | null]>([
    ["ArrowRight", 1, 2],
    ["ArrowLeft", 0, 0],
    ["ArrowUp", 1, 3],
    ["ArrowUp", 3, 3],
    ["ArrowDown", 0, 0],
    ["End", 0, 4],
    ["Home", 4, 0],
    ["Enter", 0, null],
  ])("%s from %p in a standing pile leads to %p", (key, from, to) => {
    expect(stepSquare(key, from, 5, 2, true)).toBe(to);
  });

  test("in a row, which runs from the top, ArrowDown goes to the next line", () => {
    expect(stepSquare("ArrowDown", 0, 5, 2, false)).toBe(2);
  });
});

const series = (dated: number, points: [string, number][]) => ({
  dated,
  total_records: dated,
  points: points.map(([date, count]) => ({ date, count })),
});

describe("alignSeries", () => {
  const input = {
    events_per_day: series(9, [
      ["2026-12-22", 4],
      ["2026-12-23", 5],
    ]),
    hunts_per_day: series(1, [["2026-12-10", 1]]),
    findings_submitted_per_day: series(3, [["2026-10-01", 3]]),
  };

  test("the window is 30 days ending at the newest day of all three", () => {
    const { dates } = alignSeries(input);

    expect([dates.length, dates[0], dates[29]]).toEqual([30, "2026-11-24", "2026-12-23"]);
  });

  test("each count lands on its own date and later days are zero", () => {
    const { dates, rows } = alignSeries(input);
    const hunts = rows.find((r) => r.id === "hunts")!;

    expect(hunts.counts).toHaveLength(30);
    expect(hunts.counts[dates.indexOf("2026-12-10")]).toBe(1);
    expect(hunts.total).toBe(1);
  });

  test("a series with nothing in the window knows when its last one was", () => {
    const submitted = alignSeries(input).rows.find((r) => r.id === "submitted")!;

    expect(submitted).toMatchObject({ total: 0, last: "2026-10-01" });
  });

  test("series without any dated record give no window", () => {
    const empty = series(0, []);

    expect(alignSeries({ events_per_day: empty, hunts_per_day: empty, findings_submitted_per_day: empty }).dates).toEqual([]);
  });

  test("missing or broken series count as empty", () => {
    const { rows } = alignSeries({ events_per_day: series(1, [["2026-12-23", 1]]), hunts_per_day: { points: "no" } });

    expect(rows.map((r) => [r.id, r.total, r.last])).toEqual([
      ["events", 1, "2026-12-23"],
      ["hunts", 0, null],
      ["submitted", 0, null],
    ]);
  });

  propTest(
    "nothing inside the window is lost",
    property(
      gen.array(gen.tuple(gen.int({ min: 0, max: 29 }), gen.int({ min: 1, max: 50 })), { minLength: 1, maxLength: 30 }),
      (spots) => {
        const points = spots.map(([back, count]): [string, number] => [
          new Date(Date.UTC(2026, 11, 23) - back * 86_400_000).toISOString().slice(0, 10),
          count,
        ]);
        const newest = series(1, [["2026-12-23", 0]]);

        const { rows } = alignSeries({ events_per_day: series(spots.length, points), hunts_per_day: newest });

        expect(rows[0].total).toBe(spots.reduce((sum, [, n]) => sum + n, 0));
      },
    ),
  );
});

describe("datedNote", () => {
  const rows = (events: [number, number], hunts: [number, number], submitted: [number, number]) =>
    alignSeries({
      events_per_day: { dated: events[0], total_records: events[1], points: [] },
      hunts_per_day: { dated: hunts[0], total_records: hunts[1], points: [] },
      findings_submitted_per_day: { dated: submitted[0], total_records: submitted[1], points: [] },
    }).rows;

  test("names only the kinds that have records without a date", () => {
    expect(datedNote(rows([40, 61], [0, 1], [3, 3]))).toBe("Dated: 40 of 61 events, 0 of 1 hunt.");
  });

  test("says nothing about findings that were never submitted", () => {
    expect(datedNote(rows([61, 61], [3, 3], [2, 9]))).toBe("");
  });

  test("says nothing when every record has a date", () => {
    expect(datedNote(rows([61, 61], [3, 3], [0, 0]))).toBe("");
  });
});

describe("dayLabel", () => {
  test.each([
    ["2026-12-03", "2026-12-24", "3 Dec"],
    ["2025-01-31", "2026-12-24", "31 Jan 2025"],
    ["soon", "2026-12-24", "soon"],
  ])("%s seen on %s is %s", (date, today, label) => {
    expect(dayLabel(date, today)).toBe(label);
  });
});

describe("waitingItems", () => {
  const nothing = { requests: 0, ready: 0, blockedFindings: 0, blockedHunts: 0, blockedWork: 0, agents: 0 };

  test("leaves zero entries out and keeps the order", () => {
    const items = waitingItems({ ...nothing, ready: 5, blockedHunts: 1, agents: 2 });

    expect(items.map((i) => [i.n, i.words, i.to])).toEqual([
      [5, "findings ready to submit", "/findings?state=reportable"],
      [1, "blocked hunt", "/hunts?state=blocked"],
      [2, "agents need a look", "/active"],
    ]);
  });

  test("the sentence says what is ready and what is blocked", () => {
    expect(summarySentence({ ...nothing, ready: 5, blockedFindings: 4, blockedHunts: 3 })).toBe(
      "5 findings are ready to submit. 4 findings and 3 hunts are blocked.",
    );
  });

  test("one of a thing is singular", () => {
    expect(summarySentence({ ...nothing, ready: 1, blockedHunts: 1 })).toBe("1 finding is ready to submit. 1 hunt is blocked.");
  });

  test("blocked work and agents are named when nothing else waits", () => {
    expect(summarySentence({ ...nothing, blockedWork: 2, agents: 1 })).toBe("2 pieces of work are blocked. 1 agent needs a look.");
  });

  test("requests for the admin come first and lead to the permissions page", () => {
    const waiting = { ...nothing, requests: 2, ready: 1 };

    expect(waitingItems(waiting)[0]).toMatchObject({ n: 2, words: "requests waiting for you", to: "/permissions" });
    expect(summarySentence(waiting)).toBe("2 requests are waiting for you. 1 finding is ready to submit.");
  });

  test("says so when nothing waits", () => {
    expect(summarySentence(nothing)).toBe("Nothing is waiting for you.");
  });
});

describe("findingsInState", () => {
  const listed = parseFindings({
    total: 7000,
    findings: [{ platform: "acme", handle: "shop", slug: "slow-export", title: "Slow export", state: "reportable" }],
  }).findings;

  test("takes the server's count, which the capped list cannot reach", () => {
    expect(findingsInState("reportable", { reportable: 12 }, listed)).toBe(12);
  });

  test("a state the server does not name has no findings", () => {
    expect(findingsInState("blocked", { reportable: 12 }, listed)).toBe(0);
  });

  test("counts the list when the overview is missing", () => {
    expect(findingsInState("reportable", null, listed)).toBe(1);
  });

  test("is unknown while neither has answered", () => {
    expect(findingsInState("reportable", null, null)).toBeNull();
  });
});
