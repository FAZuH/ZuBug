import { expect } from "bun:test";
import { gen, property } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";
import {
  appendMulti,
  appendSort,
  findingsParams,
  multiValues,
  nextSort,
  sortOf,
  writeMulti,
  writeSort,
  type SortDir,
} from "./filters";

const tokenGen = gen.oneOf([
  gen.constantFrom("", " ", "open", "draft", "poc_verified", "critical", "unknown", "all"),
  gen.constantFrom("a,b", " x ", "web, api", "tag with space", "UPPER"),
  gen.string({ maxLength: 10 }),
]);

const tokensGen = gen.array(tokenGen, { minLength: 0, maxLength: 6 });

/** First-occurrence order of trimmed, non-empty, comma-split values. */
function expected(values: string[]): string[] {
  const out: string[] = [];
  for (const raw of values) {
    for (const part of raw.split(",")) {
      const value = part.trim();
      if (value && !out.includes(value)) out.push(value);
    }
  }
  return out;
}

propTest(
  "writeMulti/multiValues: round-trip keeps order, drops blanks, dedupes",
  property(tokensGen, (values) => {
    const params = new URLSearchParams();
    writeMulti(params, "state", values);
    expect(multiValues(params, "state"), "round-trip").toEqual(expected(values));
  }),
);

propTest(
  "writeMulti: one selected value stays a single legacy param",
  property(tokensGen, (values) => {
    const one = expected(values).slice(0, 1);
    const params = new URLSearchParams();
    writeMulti(params, "state", one);
    expect(params.getAll("state").length, "single-param-compat").toBe(one.length);
    if (one.length === 1) expect(params.get("state"), "single-value").toBe(one[0]);
  }),
);

propTest(
  "multiValues: repeated and comma-joined params read the same set",
  property(tokensGen, (values) => {
    const unique = expected(values);
    const repeated = new URLSearchParams();
    const comma = new URLSearchParams();
    for (const value of unique) {
      repeated.append("sev", value);
      comma.append("sev", value);
    }
    expect(multiValues(repeated, "sev"), "repeated").toEqual(unique);
    const joined = new URLSearchParams();
    joined.set("sev", unique.join(","));
    expect(multiValues(joined, "sev"), "comma-joined").toEqual(unique);
  }),
);

const dirGen = gen.constantFrom<SortDir>("asc", "desc");

propTest(
  "sortOf/writeSort: explicit round-trip, absent sort keeps the page default",
  property(gen.tuple(gen.string({ maxLength: 8 }), dirGen), ([column, dir]) => {
    const params = new URLSearchParams();
    const fallback = sortOf(params, "date", "desc");
    expect(fallback.explicit, "no-param-is-default").toBe(false);
    expect(fallback.column, "default-column").toBe("date");
    expect(fallback.dir, "default-dir").toBe("desc");

    const clean = column.trim();
    writeSort(params, { column: clean, dir, explicit: true });
    const read = sortOf(params, "date", "desc");
    if (clean === "") {
      expect(read.explicit, "empty-column-writes-nothing").toBe(false);
    } else {
      expect(read.column, "column-round-trip").toBe(clean);
      expect(read.dir, "dir-round-trip").toBe(dir);
      expect(read.explicit, "explicit-round-trip").toBe(true);
    }

    writeSort(params, null);
    expect(params.has("sort"), "clear-sort").toBe(false);
    expect(params.has("dir"), "clear-dir").toBe(false);
  }),
);

propTest(
  "nextSort: new column starts at its default dir, active column flips",
  property(gen.tuple(gen.constantFrom("a", "b"), dirGen, dirGen), ([column, current, def]) => {
    const active = nextSort({ column, dir: current, explicit: true }, column, def);
    expect(active.column, "same-column").toBe(column);
    expect(active.dir, "flips-active").toBe(current === "asc" ? "desc" : "asc");
    expect(active.explicit, "click-is-explicit").toBe(true);

    const other = nextSort({ column, dir: current, explicit: true }, column + "x", def);
    expect(other.column, "new-column").toBe(column + "x");
    expect(other.dir, "new-column-default-dir").toBe(def);
  }),
);

propTest(
  "appendMulti/appendSort: API query repeats values and only sends explicit sorts",
  property(gen.tuple(tokensGen, dirGen), ([values, dir]) => {
    const params = new URLSearchParams();
    appendMulti(params, "severity", values);
    expect(params.getAll("severity"), "api-repeats").toEqual(
      values.map((v) => v.trim()).filter(Boolean),
    );

    appendSort(params, { column: "title", dir, explicit: false });
    expect(params.has("sort"), "implicit-sort-omitted").toBe(false);
    appendSort(params, { column: "title", dir, explicit: true });
    expect(params.get("sort"), "explicit-sort-column").toBe("title");
    expect(params.get("dir"), "explicit-sort-dir").toBe(dir);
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
