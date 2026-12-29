import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import { huntsSort, HuntsTable } from "./hunts-table";

const hunt = (over: Record<string, unknown> = {}) => ({
  id: "alpha-1",
  name: "2026-01-01-alpha-1",
  date: "2026-01-01",
  program: "example-platform/example-program",
  state: "open",
  asset: "app.example",
  ...over,
});

const render = (items: Record<string, unknown>[], search = "") =>
  renderToStaticMarkup(createElement(HuntsTable, { items, search }));

describe("HuntsTable", () => {
  test("shows the date in its own Date column, not inside the Hunt cell", () => {
    const html = render([hunt({ date: "2026-03-04", name: "2026-01-01-alpha-1" })]);
    expect(html).toContain(">Hunt<");
    expect(html).toContain(">Date<");
    expect(html.indexOf(">Date<")).toBeGreaterThan(html.indexOf(">Hunt<"));
    expect(html.match(/2026-03-04/g)).toHaveLength(1);
    expect(html).toContain(">2026-03-04</td>");
    expect(html).toContain(">alpha-1<");
  });

  test("falls back to the date in the hunt name when the record has none", () => {
    const html = render([hunt({ id: "", date: "", name: "2026-02-03-slug" })]);
    expect(html).toContain(">2026-02-03</td>");
    expect(html).toContain(">slug<");
  });

  test("sorts by date newest first when the URL has no sort param", () => {
    const html = render([
      hunt({ id: "alpha-1", date: "2026-01-01" }),
      hunt({ id: "gamma-3", date: "2026-01-03" }),
      hunt({ id: "beta-2", date: "2026-01-02" }),
    ]);
    const newest = html.indexOf(">gamma-3<");
    const middle = html.indexOf(">beta-2<");
    const oldest = html.indexOf(">alpha-1<");
    expect(newest).toBeGreaterThan(-1);
    expect(middle).toBeGreaterThan(newest);
    expect(oldest).toBeGreaterThan(middle);
    expect(html).toMatch(/<th[^>]*aria-sort="descending"[^>]*>[\s\S]*?Date/);
    expect(huntsSort("")).toEqual({ column: "date", dir: "desc", explicit: false });
  });

  test("an explicit URL sort wins over the date default", () => {
    const items = [
      hunt({ id: "alpha-1", date: "2026-01-01" }),
      hunt({ id: "gamma-3", date: "2026-01-03" }),
      hunt({ id: "beta-2", date: "2026-01-02" }),
    ];
    const asc = render(items, "?sort=date&dir=asc");
    expect(asc.indexOf(">alpha-1<")).toBeLessThan(asc.indexOf(">beta-2<"));
    expect(asc.indexOf(">beta-2<")).toBeLessThan(asc.indexOf(">gamma-3<"));
    expect(asc).toMatch(/<th[^>]*aria-sort="ascending"[^>]*>[\s\S]*?Date/);

    const byState = render(items, "?sort=state&dir=asc");
    expect(byState).toMatch(/<th[^>]*aria-sort="none"[^>]*>[\s\S]*?Date/);
  });
});
