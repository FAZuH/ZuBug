import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import type { Campaign } from "@/lib/campaigns";

import { CampaignsBoard } from "./campaigns-view";

const campaign = (over: Partial<Campaign> = {}): Campaign => ({
  id: "c-3",
  status: "running",
  programs: ["example-platform/example-program"],
  instruction: "Look at the export features.",
  targets: ["app.example.com"],
  coordinator_machine: "hunt-box-1",
  permission_timeout_minutes: 30,
  created_at: "2026-01-05T09:50:00Z",
  started_at: "2026-01-05T10:00:00Z",
  ended_at: null,
  ...over,
});

const render = (over: Partial<Parameters<typeof CampaignsBoard>[0]> = {}) =>
  renderToStaticMarkup(
    createElement(CampaignsBoard, {
      data: [],
      error: "",
      onRetry: () => {},
      ...over,
    }),
  );

describe("CampaignsBoard", () => {
  test("puts the current card first, the prepared one next, then ended campaigns", () => {
    const html = render({
      data: [
        campaign({ id: "c-2", status: "ended" }),
        campaign({ id: "c-4", status: "prepared" }),
        campaign({ id: "c-3", status: "running" }),
      ],
      currentCard: createElement("div", { "aria-label": "current-card" }, "current"),
    });
    const current = html.indexOf('aria-label="current-card"');
    const prepared = html.indexOf('aria-label="Campaign c-4"');
    const ended = html.indexOf('aria-label="Campaign c-2"');
    expect(current).toBeGreaterThan(-1);
    expect(prepared).toBeGreaterThan(current);
    expect(ended).toBeGreaterThan(prepared);
    expect(html).toContain('href="/campaigns/budgets"');
    expect(html).toContain(">Start<");
    expect(html).toContain(">Edit<");
    expect(html).toContain(">Discard<");
    expect(html).not.toContain(">New campaign<");
  });

  test("offers a new campaign only when nothing is prepared", () => {
    const html = render({ data: [campaign({ id: "c-2", status: "ended" })] });
    expect(html).toContain(">New campaign<");
    expect(html).not.toContain(">Start<");
  });

  test("shows the empty, loading and error states", () => {
    expect(render({ data: [] })).toContain("No campaigns.");
    const loading = render({ data: null });
    expect(loading).not.toContain("No campaigns.");
    expect(loading).toContain('data-slot="skeleton"');
    const failed = render({ data: null, error: "store is busy" });
    expect(failed).toContain("Couldn&#x27;t load campaigns.");
    expect(failed).toContain("Retry");
    const stale = render({ data: [campaign({ status: "ended" })], error: "store is busy" });
    expect(stale).toContain("store is busy");
    expect(stale).toContain('aria-label="Campaign c-3"');
  });
});
