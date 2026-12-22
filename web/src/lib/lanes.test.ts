import { expect } from "bun:test";
import { gen, property, type Gen } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";
import {
  AGENT_STAGE_KINDS,
  expiryBand,
  expiryInfo,
  feedState,
  findingsParams,
  laneGroup,
  laneOverviewGroups,
  laneStripCounts,
  lanesByKind,
  unmappedKindLanes,
  type AnyObj,
} from "./lanes";

const DISPLAY_STATES = ["claimed", "working", "blocked", "open", "parked", "done", ""] as const;

const laneGen = gen.record({
  available: gen.oneOf([gen.bool(), gen.constant(null)]),
  display_state: gen.option(
    gen.oneOf([gen.constantFrom(...DISPLAY_STATES), gen.string({ maxLength: 8 })]),
  ),
  state: gen.option(gen.constantFrom(...DISPLAY_STATES)),
  expires_in_seconds: gen.option(
    gen.oneOf([
      gen.int({ min: -1000, max: 5000 }),
      gen.constantFrom(-1, 0, 1, 299, 300, 899, 900, 3600),
    ]),
  ),
  expiring: gen.option(gen.bool()),
});

const GROUPS = ["claimable", "working", "blocked", "other"];

propTest(
  "laneGroup: every lane lands in exactly one known group",
  property(laneGen, (lane, cx) => {
    const group = laneGroup(lane);
    cx.collect(group);
    expect(GROUPS.includes(group), "group-is-known").toBe(true);
  }),
);

const blockedLaneGen = gen.oneOf([
  laneGen.map((lane) => ({ ...lane, display_state: "blocked" })),
  laneGen.map((lane) => ({ ...lane, display_state: null, state: "blocked" })),
]);

propTest(
  "laneGroup: blocked lanes are blocked even when available",
  property(blockedLaneGen, (lane) => {
    expect(laneGroup(lane), "blocked-beats-available").toBe("blocked");
    expect(laneGroup({ ...lane, available: true }), "blocked-beats-available-true").toBe("blocked");
  }),
);

propTest(
  "laneGroup: available non-blocked lanes are claimable",
  property(
    laneGen.map((lane) => ({ ...lane, available: true, display_state: "open", state: "open" })),
    (lane) => {
      expect(laneGroup(lane), "available-nonblocked-is-claimable").toBe("claimable");
    },
  ),
);

const claimedLaneGen = gen.oneOf([
  laneGen.map((lane) => ({ ...lane, available: false, display_state: "claimed" })),
  laneGen.map((lane) => ({ ...lane, available: false, display_state: null, state: "claimed" })),
]);

propTest(
  "laneGroup: claimed lanes that are not available are working",
  property(claimedLaneGen, (lane) => {
    expect(laneGroup(lane), "claimed-not-available-is-working").toBe("working");
  }).example([
    { available: false, display_state: "claimed", state: null, expires_in_seconds: null, expiring: null },
  ]),
);

propTest(
  "expiryBand: absent expiry fields are none",
  property(
    laneGen.map((lane) => ({ ...lane, expires_in_seconds: null, expiring: null, display_state: "open", state: "open" })),
    (lane) => {
      expect(expiryBand(lane), "absent-expiry-is-none").toBe("none");
    },
  ),
);

propTest(
  "expiryBand: expiring false without seconds is normal with no badge",
  property(
    laneGen.map((lane) => ({ ...lane, expires_in_seconds: null, expiring: false, display_state: "open", state: "open" })),
    (lane) => {
      expect(expiryBand(lane), "expiring-false-is-normal").toBe("normal");
      expect(expiryInfo(lane), "expiring-false-shows-no-badge").toBeNull();
    },
  ),
);

function laneWithSeconds(secondsGen: Gen<number>) {
  return gen
    .tuple(laneGen, secondsGen)
    .map(([lane, secs]) => ({ ...lane, expires_in_seconds: secs, expiring: null, display_state: "open", state: "open" }));
}

propTest(
  "expiryBand: non-positive seconds are expired",
  property(laneWithSeconds(gen.int({ min: -1000, max: 0 })), (lane) => {
    expect(expiryBand(lane), "non-positive-seconds-are-expired").toBe("expired");
  }),
);

propTest(
  "expiryBand: positive seconds under 300 are urgent",
  property(laneWithSeconds(gen.int({ min: 1, max: 299 })), (lane) => {
    expect(expiryBand(lane), "under-300-seconds-are-urgent").toBe("urgent");
  }),
);

propTest(
  "expiryBand: seconds from 300 to 899 are soon",
  property(laneWithSeconds(gen.int({ min: 300, max: 899 })), (lane) => {
    expect(expiryBand(lane), "300-to-899-seconds-are-soon").toBe("soon");
  }),
);

const BAND_RANK = { none: 0, normal: 1, soon: 2, urgent: 3, expired: 4 } as const;
const orderedSecondsGen = gen
  .tuple(gen.int({ min: -100, max: 5000 }), gen.int({ min: 0, max: 5000 }))
  .map(([lo, delta]) => [lo, lo + delta] as const);

propTest(
  "expiryBand: bands are monotone in seconds",
  property(orderedSecondsGen, ([lo, hi]) => {
    const loRank = BAND_RANK[expiryBand({ expires_in_seconds: lo })];
    const hiRank = BAND_RANK[expiryBand({ expires_in_seconds: hi })];
    expect(hiRank <= loRank, "expiry-bands-monotone").toBe(true);
  }),
);

const filtersGen = gen.record({
  state: gen.constantFrom("", "all", "reportable", "triaged"),
  severity: gen.constantFrom("", "all", "high", "critical"),
  program: gen.constantFrom("", "bugcrowd/acme"),
});

propTest(
  "findingsParams: limit is always 50, offset follows page, sentinel/empty filters are omitted",
  property(gen.tuple(filtersGen, gen.int({ min: 1, max: 8 })), ([filters, page]) => {
    const qs = findingsParams(filters, page);
    expect(qs.get("limit"), "params-limit-50").toBe("50");
    expect(qs.get("offset"), "params-offset-follows-page").toBe(String((page - 1) * 50));
    expect(qs.has("state") === (filters.state !== "" && filters.state !== "all"), "state-param-presence").toBe(true);
    expect(qs.has("severity") === (filters.severity !== "" && filters.severity !== "all"), "severity-param-presence").toBe(true);
    expect(qs.has("program") === (filters.program !== ""), "program-param-presence").toBe(true);
  }),
);

const laneGenV2 = gen.record({
  available: gen.oneOf([
    gen.bool(),
    gen.constant(null),
    gen.constantFrom("true", "false"),
    gen.constant(1),
    gen.constant(0),
  ]),
  display_state: gen.option(
    gen.oneOf([
      gen.constantFrom(...DISPLAY_STATES, "in-review", "paused", "CLAIMED", "Working"),
      gen.string({ maxLength: 24 }),
    ]),
  ),
  state: gen.option(gen.constantFrom(...DISPLAY_STATES)),
  expires_in_seconds: gen.option(
    gen.oneOf([
      gen.float64({ min: -1000, max: 5000 }),
      gen.int({ min: -1000, max: 5000 }),
      gen.constantFrom(-1, 0, 299.5, 300, 899.9, 900),
    ]),
  ),
  expiring: gen.option(gen.bool()),
});

function displayStateOf(lane: AnyObj): string {
  const ds = lane.display_state ?? lane.state;
  if (ds == null) return "";
  if (typeof ds === "object") return JSON.stringify(ds);
  return String(ds);
}

propTest(
  "laneGroup: blocked first, then claimable exactly when available (widened inputs)",
  property(laneGenV2, (lane) => {
    const group = laneGroup(lane);
    const ds = displayStateOf(lane);
    expect(group === "blocked", "blocked-iff-display-state-blocked").toBe(ds === "blocked");
    expect(group === "claimable", "claimable-iff-available-and-not-blocked").toBe(
      lane.available === true && ds !== "blocked",
    );
  }),
);

propTest(
  "laneGroup: group counts over random lane arrays sum to the total",
  property(gen.array(laneGenV2, { minLength: 0, maxLength: 12 }), (lanes) => {
    const counts = { claimable: 0, working: 0, blocked: 0, other: 0 };
    for (const lane of lanes) counts[laneGroup(lane)] += 1;
    const total = counts.claimable + counts.working + counts.blocked + counts.other;
    expect(total, "group-counts-sum-to-total").toBe(lanes.length);
    expect(counts.blocked, "blocked-count-matches-display-state").toBe(
      lanes.filter((lane) => displayStateOf(lane) === "blocked").length,
    );
    expect(counts.claimable, "claimable-count-matches-available-nonblocked").toBe(
      lanes.filter((lane) => lane.available === true && displayStateOf(lane) !== "blocked").length,
    );
  }),
);

const secondsBandGen = gen.oneOf([
  gen.int({ min: -1000, max: 0 }).map((n) => [n - 0.5, "expired"] as const),
  gen.int({ min: 0, max: 299 }).map((n) => [n + 0.5, "urgent"] as const),
  gen.int({ min: 300, max: 899 }).map((n) => [n + 0.5, "soon"] as const),
  gen.int({ min: 900, max: 5000 }).map((n) => [n + 0.5, "normal"] as const),
]);

propTest(
  "expiryBand: fractional seconds follow the same bands",
  property(secondsBandGen, ([secs, band]) => {
    expect(expiryBand({ expires_in_seconds: secs }), "fractional-seconds-band").toBe(band);
  }),
);

const nonFiniteSecondsGen = gen.oneOf([
  gen.constantFrom(Number.NaN, Number.POSITIVE_INFINITY).map((secs) => [secs, "normal"] as const),
  gen.constant(Number.NEGATIVE_INFINITY).map((secs) => [secs, "expired"] as const),
]);

propTest(
  "expiryBand: non-finite seconds keep the current bands",
  property(nonFiniteSecondsGen, ([secs, band]) => {
    expect(expiryBand({ expires_in_seconds: secs }), "non-finite-seconds-band").toBe(band);
  }),
);

const orderedFloatSecondsGen = gen
  .tuple(gen.float64({ min: -100, max: 5000 }), gen.float64({ min: 0, max: 5000 }))
  .map(([lo, delta]) => [lo, lo + delta] as const);

propTest(
  "expiryBand: fractional-second bands are monotone",
  property(orderedFloatSecondsGen, ([lo, hi]) => {
    const loRank = BAND_RANK[expiryBand({ expires_in_seconds: lo })];
    const hiRank = BAND_RANK[expiryBand({ expires_in_seconds: hi })];
    expect(hiRank <= loRank, "fractional-expiry-bands-monotone").toBe(true);
  }),
);

const filterStringGen = gen.oneOf([
  gen.constantFrom("", "all", " ", "  ", "reportable", "high", "ALL"),
  gen.string({ maxLength: 12 }),
]);
const programGen = gen.oneOf([
  gen.constantFrom("", " ", "bugcrowd/acme", "a/b c", "  padded  "),
  gen.string({ maxLength: 16 }),
]);

propTest(
  "findingsParams: never emits empty or sentinel params; program passes through",
  property(gen.record({ state: filterStringGen, severity: filterStringGen, program: programGen }), (filters) => {
    const qs = findingsParams(filters);
    for (const key of ["state", "severity", "program"] as const) {
      const value = qs.get(key);
      expect(
        value === null || (value !== "" && value.trim() !== "" && value !== "all"),
        "param-" + key + "-never-empty-or-sentinel",
      ).toBe(true);
    }
    expect(qs.get("program") === null || qs.get("program") === filters.program, "program-passthrough-unchanged").toBe(true);
    expect(qs.has("program") === (filters.program.trim() !== ""), "program-presence-matches-blankness").toBe(true);
    expect(qs.has("state") === (filters.state.trim() !== "" && filters.state !== "all"), "state-presence-matches-blankness").toBe(true);
    expect(qs.has("severity") === (filters.severity.trim() !== "" && filters.severity !== "all"), "severity-presence-matches-blankness").toBe(true);
  }),
);

const expiringFalseLaneGen = laneWithSeconds(gen.int({ min: 1, max: 5000 })).map((lane) => ({
  ...lane,
  expiring: false,
}));

propTest(
  "expiryBand: expiring false is normal regardless of seconds",
  property(expiringFalseLaneGen, (lane) => {
    expect(expiryBand(lane), "expiring-false-normal-any-seconds").toBe("normal");
    expect(expiryInfo(lane), "expiring-false-no-badge-any-seconds").toBeNull();
  }),
);

const expiringTrueSecondsGen = gen.oneOf([
  gen.int({ min: 1, max: 299 }).map((n) => [n, "urgent"] as const),
  gen.int({ min: 300, max: 5000 }).map((n) => [n, "soon"] as const),
]);

propTest(
  "expiryBand: expiring true is urgent under 300s and soon at or over 300s",
  property(gen.tuple(laneGen, expiringTrueSecondsGen), ([lane, [secs, band]]) => {
    expect(
      expiryBand({ ...lane, expires_in_seconds: secs, expiring: true, display_state: "open", state: "open" }),
      "expiring-true-band",
    ).toBe(band);
  }),
);

propTest(
  "expiryBand: expiring true without seconds is soon",
  property(
    laneGen.map((lane) => ({ ...lane, expires_in_seconds: null, expiring: true, display_state: "open", state: "open" })),
    (lane) => {
      expect(expiryBand(lane), "expiring-true-no-seconds-soon").toBe("soon");
    },
  ),
);

const dsExpiredLaneGen = gen.oneOf([
  laneGen.map((lane) => ({ ...lane, display_state: "expired", expiring: false })),
  laneGen.map((lane) => ({ ...lane, display_state: "expired", expires_in_seconds: null, expiring: null })),
  laneGen.map((lane) => ({ ...lane, display_state: null, state: "expired", expires_in_seconds: 5000, expiring: true })),
]);

propTest(
  "expiryBand: display_state expired is expired regardless of seconds or expiring",
  property(dsExpiredLaneGen, (lane) => {
    expect(expiryBand(lane), "display-state-expired-is-expired").toBe("expired");
  }),
);

const elapsedPairGen = gen
  .tuple(gen.int({ min: 0, max: 3000 }), gen.int({ min: 0, max: 3000 }))
  .map(([lo, delta]) => [lo, lo + delta] as const);

propTest(
  "expiryBand: bands never improve as elapsed time grows",
  property(gen.tuple(laneGenV2, elapsedPairGen), ([lane, [lo, hi]]) => {
    const loRank = BAND_RANK[expiryBand(lane, lo)];
    const hiRank = BAND_RANK[expiryBand(lane, hi)];
    expect(hiRank >= loRank, "elapsed-bands-monotone-worsening").toBe(true);
  }),
);

propTest(
  "laneOverviewGroups: buckets partition all lanes",
  property(gen.array(laneGenV2, { minLength: 0, maxLength: 12 }), (lanes) => {
    const g = laneOverviewGroups(lanes);
    const total = g.claimable + g.working + g.blocked + g.expired + g.other;
    expect(total, "overview-groups-sum-to-total").toBe(lanes.length);
    expect(g.claimable, "overview-claimable-matches-laneGroup").toBe(
      lanes.filter((l) => laneGroup(l) === "claimable").length,
    );
    expect(g.blocked, "overview-blocked-matches-laneGroup").toBe(
      lanes.filter((l) => laneGroup(l) === "blocked").length,
    );
  }),
);

propTest(
  "laneOverviewGroups: expired display_state lanes land in expired unless blocked or claimable",
  property(
    gen.array(
      gen
        .tuple(laneGenV2, gen.bool())
        .map(([lane, avail]) => ({ ...lane, available: avail, display_state: "expired", state: "expired" })),
      { minLength: 0, maxLength: 12 },
    ),
    (lanes) => {
      const g = laneOverviewGroups(lanes);
      const total = g.claimable + g.working + g.blocked + g.expired + g.other;
      expect(total, "expired-lanes-still-partition").toBe(lanes.length);
      expect(g.other, "expired-lanes-never-other").toBe(0);
    },
  ),
);

const laneWithKindGen = gen
  .tuple(
    laneGenV2,
    gen.oneOf([
      gen.constantFrom(...AGENT_STAGE_KINDS, "video", "kali-xss", ""),
      gen.string({ maxLength: 10 }),
      gen.constant(null),
    ]),
  )
  .map(([lane, kind]) => ({ ...lane, kind }));

propTest(
  "kind mapping: mapped kinds plus remainder reconcile to the lane total",
  property(gen.array(laneWithKindGen, { minLength: 0, maxLength: 12 }), (lanes) => {
    const mapped = AGENT_STAGE_KINDS.reduce((acc, k) => acc + lanesByKind(lanes, k).length, 0);
    const remainder = unmappedKindLanes(lanes).length;
    expect(mapped + remainder, "kind-counts-reconcile").toBe(lanes.length);
    for (const k of AGENT_STAGE_KINDS) {
      expect(lanesByKind(lanes, k).length, "kind-members-carry-kind-" + k).toBe(
        lanes.filter((l) => l.kind === k).length,
      );
    }
  }),
);


propTest(
  "laneStripCounts: display-state buckets match filters and claimable matches laneGroup",
  property(gen.array(laneGenV2, { minLength: 0, maxLength: 12 }), (lanes) => {
    const c = laneStripCounts(lanes);
    const ds = (l: AnyObj) => String(l.display_state ?? l.state ?? "");
    expect(c.claimed, "strip-claimed").toBe(lanes.filter((l) => ds(l) === "claimed").length);
    expect(c.working, "strip-working").toBe(lanes.filter((l) => ds(l) === "working").length);
    expect(c.blocked, "strip-blocked").toBe(lanes.filter((l) => ds(l) === "blocked").length);
    expect(c.expired, "strip-expired").toBe(lanes.filter((l) => ds(l) === "expired").length);
    expect(c.claimable, "strip-claimable-matches-laneGroup").toBe(
      lanes.filter((l) => laneGroup(l) === "claimable").length,
    );
    expect(
      c.claimed + c.working + c.blocked + c.expired,
      "strip-display-state-sum-within-total",
    ).toBeLessThanOrEqual(lanes.length);
  }),
);
propTest(
  "feedState: null is tick, zero is hollow, positive is filled",
  property(
    gen.tuple(
      gen.constant(null),
      gen.constant(0),
      gen.int({ min: 1, max: 100000 }),
      gen.int({ min: -100000, max: -1 }),
    ),
    ([none, zero, pos, neg]) => {
      expect(feedState(none), "feedState-null-tick").toBe("tick");
      expect(feedState(zero), "feedState-zero-hollow").toBe("hollow");
      expect(feedState(pos), "feedState-positive-filled").toBe("filled");
      expect(feedState(neg), "feedState-negative-tick").toBe("tick");
    },
  ),
);
propTest(
  "findingsParams: multiple token values repeat as params, one stays single",
  property(
    gen.tuple(
      gen.constantFrom("open", "draft"),
      gen.constantFrom("high", "low"),
    ),
    ([a, b]) => {
      const one = findingsParams({ state: [a], severity: [], program: "" });
      expect(one.getAll("state"), "one-value-single").toEqual([a]);
      const two = findingsParams({ state: [a, b], severity: [], program: "" });
      expect(two.getAll("state"), "two-values-repeated").toEqual([a, b]);
      const comma = findingsParams({ state: [a + "," + b], severity: [], program: "" });
      expect(comma.getAll("state"), "comma-string-splits").toEqual([a, b]);
    },
  ),
);

propTest(
  "findingsParams: sort/dir only when both are set; sentinels never leak",
  property(
    gen.record({
      state: gen.array(gen.constantFrom("", " ", "all", "open", "a,b"), { maxLength: 4 }),
      sort: gen.constantFrom("", "severity", "submitted"),
      dir: gen.constantFrom("", "asc", "desc"),
    }),
    (filters) => {
      const qs = findingsParams({ ...filters, severity: [], program: "" });
      expect(qs.has("sort"), "sort-needs-both").toBe(filters.sort !== "" && filters.dir !== "");
      for (const value of qs.getAll("state")) {
        expect(value, "no-blank-or-sentinel").not.toBe("");
        expect(value.trim(), "no-blank").not.toBe("");
        expect(value, "no-sentinel").not.toBe("all");
      }
    },
  ),
);
