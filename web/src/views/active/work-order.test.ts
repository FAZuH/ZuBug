import { describe, expect, test } from "bun:test";
import { gen, property } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";

import type { WorkItem, WorkState } from "@/lib/work";

import { DEFAULT_STATES, facets, filterOf, filtersActive, groupWork, kindRow, matches, orderWork, readFilters, writeFilters } from "./work-order";

const NOW = Date.parse("2026-12-24T12:00:00Z");
const MIN = 60_000;

function item(id: string, extra: Partial<WorkItem> = {}): WorkItem {
  return { id, hunt: "h", kind: "poc", part: "", title: id, program: "", state: "ready", reason: "", holder: null, lapsed: null, leaseEndsAt: null, expiring: false, priority: "normal", focus: "", note: "", ...extra };
}

const ids = (list: WorkItem[]) => list.map((w) => w.id);

describe("orderWork", () => {
  test("shows blocked first, then claimed by time left, then ready, then done", () => {
    const list = [
      item("done", { state: "done" }),
      item("ready"),
      item("late", { state: "claimed", leaseEndsAt: NOW + 90 * MIN }),
      item("soon", { state: "claimed", leaseEndsAt: NOW + 5 * MIN }),
      item("stuck", { state: "blocked" }),
      item("odd", { state: "waiting" }),
    ];
    expect(ids(orderWork(list, NOW))).toEqual(["stuck", "soon", "late", "ready", "odd", "done"]);
  });

  test("puts a lease that ran out in the last day before the other ready work", () => {
    const list = [
      item("high", { priority: "high" }),
      item("old", { reason: "lease ended", lapsed: { agent: "a", at: NOW - 25 * 60 * MIN } }),
      item("fresh", { priority: "low", reason: "lease ended", lapsed: { agent: "a", at: NOW - 12 * MIN } }),
      item("older", { reason: "lease ended", lapsed: { agent: "a", at: NOW - 120 * MIN } }),
      item("low", { priority: "low" }),
    ];
    expect(ids(orderWork(list, NOW))).toEqual(["fresh", "older", "high", "old", "low"]);
  });

  const states: WorkState[] = ["ready", "waiting", "claimed", "blocked", "done", "failed", "canceled", "other"];
  propTest(
    "keeps every item and one block per filter",
    property(gen.array(gen.constantFrom(...states), { maxLength: 30 }), (picked) => {
      const list = picked.map((state, i) => item("w" + i, { state, thread: i % 2 ? "/board/c/hunts/h?thread=1" : undefined }));
      const out = orderWork(list, NOW);
      expect(ids(out).sort().join(), "same-items").toBe(ids(list).sort().join());
      const blocks = out.map((w) => filterOf(w)).filter((f, i, all) => f !== all[i - 1]);
      expect(blocks.length, "one-block-each").toBe(new Set(blocks).size);
    }),
  );
});

describe("groupWork", () => {
  test("makes one group per run of a state, in the order given", () => {
    const list = [item("a", { state: "blocked" }), item("b"), item("c"), item("d", { state: "failed" })];
    expect(groupWork(list).map((g) => [g.filter, ids(g.rows)])).toEqual([
      ["blocked", ["a"]],
      ["ready", ["b", "c"]],
      ["other", ["d"]],
    ]);
  });
});

describe("filters", () => {
  const written = (states: string[], kinds: string[] = [], start = "") => {
    const params = new URLSearchParams(start);
    writeFilters(params, new Set(states as never[]), kinds);
    return params.toString();
  };

  test("show all but done and canceled without a parameter", () => {
    const read = readFilters("");
    expect([[...read.states], read.kinds]).toEqual([[...DEFAULT_STATES], []]);
  });

  test("open a linked filter", () => {
    expect([...readFilters("?work=blocked").states]).toEqual(["blocked"]);
  });

  test("ignore values they do not know", () => {
    expect([...readFilters("?work=nonsense").states]).toEqual([...DEFAULT_STATES]);
  });

  test("leave the default out of the URL and keep other parameters", () => {
    expect(written([...DEFAULT_STATES], [], "agent=a&work=blocked")).toBe("agent=a");
  });

  test("remember that nothing is chosen", () => {
    expect([written([]), readFilters("?" + written([])).states.size]).toEqual(["work=none", 0]);
  });

  test("round trip states and kinds", () => {
    const read = readFilters("?" + written(["ready", "done"], ["poc", "scout"]));
    expect([[...read.states], read.kinds]).toEqual([["ready", "done"], ["poc", "scout"]]);
  });

  test("count as active only when they differ from the default", () => {
    expect([filtersActive(readFilters("")), filtersActive(readFilters("?kind=poc"))]).toEqual([false, true]);
  });

  test("match on state and, when one is chosen, on kind", () => {
    const filters = readFilters("?work=blocked&kind=poc");
    const list = [item("a", { state: "blocked" }), item("b", { state: "blocked", kind: "scout" }), item("c")];
    expect(ids(list.filter((w) => matches(w, filters)))).toEqual(["a"]);
  });

  test("count what each toggle would show under the other filters", () => {
    const list = [item("a", { state: "blocked" }), item("b", { kind: "scout" }), item("c"), item("d", { state: "done", kind: "scout" })];
    const counts = facets(list, readFilters("?kind=scout"));
    expect([counts.states, counts.kinds]).toEqual([
      { ready: 1, waiting: 0, claimed: 0, blocked: 0, failed: 0, done: 1, canceled: 0, other: 0 },
      [["poc", 2], ["scout", 1]],
    ]);
  });

  test("keeps a chosen kind that no longer exists, so it can be released", () => {
    expect(facets([item("a")], readFilters("?kind=gone")).kinds).toEqual([["poc", 1], ["gone", 0]]);
  });

  test("offers no kind without work in the chosen states", () => {
    const list = [item("a"), item("b", { kind: "scout", state: "done" })];
    expect(facets(list, readFilters("")).kinds).toEqual([["poc", 1]]);
  });

  test("lists the biggest kinds first, equal ones by name", () => {
    const list = [item("a", { kind: "scout" }), item("b", { kind: "drafter" }), item("c"), item("d")];
    expect(facets(list, readFilters("")).kinds).toEqual([["poc", 2], ["drafter", 1], ["scout", 1]]);
  });

  const names = ["poc", "scout", "drafter", "critic", "hunter"];
  propTest(
    "offers exactly the kinds with work in the chosen states and the chosen ones",
    property(
      gen.array(gen.tuple(gen.constantFrom(...names), gen.constantFrom<WorkState>("ready", "done")), { maxLength: 20 }),
      gen.array(gen.constantFrom(...names), { maxLength: 3 }),
      (work, chosen) => {
        const list = work.map(([kind, state], i) => item("w" + i, { kind, state }));
        const offered = facets(list, readFilters("?kind=" + chosen.join(","))).kinds.map(([kind]) => kind);
        const ready = work.filter(([, state]) => state === "ready").map(([kind]) => kind);
        expect(offered.sort(), "offered").toEqual([...new Set([...ready, ...chosen])].sort());
      },
    ),
  );
});

describe("kindRow", () => {
  const kinds: [string, number][] = [["poc", 5], ["scout", 3], ["drafter", 2], ["critic", 1]];
  const shown = (list: [string, number][]) => list.map(([kind]) => kind);

  test("shows as many of the biggest kinds as fit, and keeps the others", () => {
    const { row, rest } = kindRow(kinds, new Set(), 200);
    expect([shown(row), shown(rest)]).toEqual([["poc", "scout"], ["drafter", "critic"]]);
  });

  test("adds a kept kind after the biggest ones", () => {
    const { row, rest } = kindRow(kinds, new Set(["critic"]), 200);
    expect([shown(row), shown(rest)]).toEqual([["poc", "scout", "critic"], ["drafter"]]);
  });

  test("leaves a kept kind that is among the biggest where it is", () => {
    expect(shown(kindRow(kinds, new Set(["scout"]), 200).row)).toEqual(["poc", "scout"]);
  });

  test("shows one kind when even that does not fit", () => {
    expect(shown(kindRow(kinds, new Set(), 0).row)).toEqual(["poc"]);
  });

  test("shows no more than eight, however wide", () => {
    const many = Array.from({ length: 20 }, (_, i): [string, number] => ["k" + i, 1]);
    expect(kindRow(many, new Set(), 10_000).row.length).toBe(8);
  });

  test("keeps the place of a kept kind that has nothing left", () => {
    expect(kindRow(kinds, new Set(["gone"]), 200).row).toEqual([["poc", 5], ["scout", 3], ["gone", 0]]);
  });

  propTest(
    "splits the offered and the kept kinds without losing or doubling one",
    property(
      gen.array(gen.constantFrom(...Array.from({ length: 30 }, (_, i) => "kind-" + i)), { maxLength: 30 }),
      gen.array(gen.constantFrom<string>("kind-1", "kind-12", "kind-29"), { maxLength: 3 }),
      gen.constantFrom(0, 200, 700, 3000),
      (picked, kept, room) => {
        const offered = [...new Set(picked)].map((kind): [string, number] => [kind, 1]);
        const { row, rest } = kindRow(offered, new Set(kept), room);
        expect(shown([...row, ...rest]).sort(), "same-kinds").toEqual([...new Set([...shown(offered), ...kept])].sort());
        expect(shown(rest).filter((kind) => kept.includes(kind)), "kept-in-row").toEqual([]);
      },
    ),
  );
});

describe("board tasks", () => {
  const task = (id: string, extra: Partial<WorkItem> = {}) => item(id, { thread: "/board/c/hunts/h?thread=1", ...extra });
  const ended = (at: number) => ({ by: "a", you: false, at });

  test.each(["waiting", "failed", "canceled"] as const)("give %s work its own filter", (state) => {
    expect(filterOf(task("a", { state }))).toBe(state);
  });

  test.each(["waiting", "failed", "canceled"] as const)("leave %s work of lanes under other, as before", (state) => {
    expect(filterOf(item("a", { state }))).toBe("other");
  });

  test("list failures with what is stuck, and the newest ending of each kind first", () => {
    const list = [
      task("canceled", { state: "canceled", ended: ended(NOW) }),
      task("early", { state: "done", ended: ended(NOW - 60 * MIN) }),
      task("waits", { state: "waiting" }),
      task("late", { state: "done", ended: ended(NOW - MIN) }),
      task("ready"),
      task("failed", { state: "failed", ended: ended(NOW) }),
    ];
    expect(ids(orderWork(list, NOW))).toEqual(["failed", "ready", "waits", "late", "early", "canceled"]);
  });

  test("show failed work by default and canceled work only when asked", () => {
    const filters = readFilters("");
    expect(["waiting", "failed", "canceled"].map((state) => matches(task("a", { state: state as WorkState }), filters))).toEqual([true, true, false]);
  });
});
