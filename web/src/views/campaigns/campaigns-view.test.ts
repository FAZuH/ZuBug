import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import type { Campaign, CampaignDetail } from "@/lib/campaigns";

import { CampaignsBoard, PastCard, PreparedCard } from "./campaigns-view";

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

const detail = (over: Partial<CampaignDetail> = {}): CampaignDetail => ({
  campaign: campaign(),
  usage: {
    fleet: { time_seconds: 5400, tokens: 1250000, findings: 1 },
    machines: { "hunt-box-1": { time_seconds: 3600, tokens: 500000, findings: 0, subagents: 2 } },
  },
  limits: [
    { scope: "fleet", budget: "tokens", limit: 5000000, used: 1250000, mode: "warn" },
    { scope: "machine", machine: "hunt-box-1", budget: "tokens", limit: 2000000, used: 500000, mode: "warn" },
  ],
  stops: [],
  findings: [],
  grants: [],
  ...over,
});

const loaded = (over: Partial<CampaignDetail> = {}) => ({ data: detail(over), error: "", at: 1 });
const loading = { data: null, error: "", at: 0 };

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

  test("prepared and past cards show their limits and usage", () => {
    const prepared = campaign({ id: "c-4", status: "prepared" });
    const preparedHtml = renderToStaticMarkup(
      createElement(PreparedCard, { campaign: prepared, detail: loaded({ campaign: prepared }) }),
    );
    expect(preparedHtml).toContain("1.25M / 5M");
    expect(preparedHtml).toContain("500k / 2M");
    expect(preparedHtml).toContain("1 h 30 min");

    const past = campaign({ id: "c-2", status: "ended" });
    const pastHtml = renderToStaticMarkup(createElement(PastCard, { campaign: past, detail: loaded({ campaign: past }) }));
    expect(pastHtml).toContain("1.25M / 5M");
    expect(pastHtml).toContain("500k / 2M");
    expect(pastHtml).toContain("1 h 30 min");
  });

  test("prepared and past cards keep the current card's loading and error states", () => {
    for (const card of [PreparedCard, PastCard]) {
      const campaignCard = campaign({ id: "c-4", status: "prepared" });
      const loadingHtml = renderToStaticMarkup(createElement(card, { campaign: campaignCard, detail: loading }));
      expect(loadingHtml).toContain('data-slot="skeleton"');
      const failedHtml = renderToStaticMarkup(
        createElement(card, { campaign: campaignCard, detail: { data: null, error: "store is busy", at: 0 } }),
      );
      expect(failedHtml).toContain("store is busy");
      expect(failedHtml).not.toContain('data-slot="skeleton"');
    }
  });
});
