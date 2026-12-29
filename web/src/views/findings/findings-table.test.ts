import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import type { SortState } from "@/lib/filters";

import { FindingsTable, findingTimeText } from "./findings-table";

const sort: SortState = { column: "program", dir: "asc", explicit: false };

const finding = {
  platform: "hackerone",
  handle: "acme",
  slug: "export-idor",
  id: "export-idor",
  title: "Export IDOR",
  state: "reportable",
  program: "hackerone/acme",
  cwe: "CWE-639",
  submitted: "2026-01-02T03:04:05Z",
  updated_at: "2026-01-03T04:05:06.789Z",
  severity_normalized: { label: "High", bucket: "high", score: 7.5 },
};

describe("FindingsTable", () => {
  test("shows a Last updated column with the timestamp formatted like Submitted", () => {
    const html = renderToStaticMarkup(
      createElement(FindingsTable, { items: [finding], role: "admin", sort, emptyRow: null }),
    );
    expect(html).toContain("Last updated");
    expect(html).toContain("2026-01-03 04:05");
    expect(html).toContain("2026-01-02 03:04");
    expect(html).toContain('title="2026-01-03T04:05:06.789Z"');
  });

  test("shows the Last updated header with no findings", () => {
    const html = renderToStaticMarkup(
      createElement(FindingsTable, {
        items: [],
        role: "admin",
        sort,
        emptyRow: createElement("tr", null, createElement("td", null, "No findings yet.")),
      }),
    );
    expect(html).toContain("Last updated");
    expect(html).toContain("No findings yet.");
  });

  test("shows a dash when updated_at is missing", () => {
    const html = renderToStaticMarkup(
      createElement(FindingsTable, {
        items: [{ ...finding, updated_at: "" }],
        role: "admin",
        sort,
        emptyRow: null,
      }),
    );
    expect(html).not.toContain('title="2026-01-03T04:05:06.789Z"');
    expect(html).toContain(">—<");
  });

  test("formats timestamps to the minute and blanks as a dash", () => {
    expect(findingTimeText("2026-01-03T04:05:06.789Z")).toBe("2026-01-03 04:05");
    expect(findingTimeText("")).toBe("—");
    expect(findingTimeText(null)).toBe("—");
  });
});
