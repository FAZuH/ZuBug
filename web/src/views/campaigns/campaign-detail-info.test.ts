import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import type { CampaignDetail } from "@/lib/campaigns";

import { CampaignDetailInfo } from "./campaign-detail-info";

const detail: CampaignDetail = {
  campaign: {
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
  },
  limits: [
    { scope: "fleet", budget: "tokens", limit: 5000000, used: 1250000, mode: "warn" },
    { scope: "machine", machine: "hunt-box-1", budget: "tokens", limit: 2000000, used: 1250000, mode: "warn" },
  ],
  stops: [
    { scope: "fleet", cause: "admin", since: "2026-01-05T11:30:00Z", interrupt: true },
    { scope: "machine", machine: "hunt-box-1", cause: "budget", budget: "tokens", since: "2026-01-05T11:30:00Z", interrupt: false },
  ],
  waiting: { reason: "quota", until: "2026-01-05T15:00:00Z" },
  findings: ["example-platform/example-program/idor-export", "broken-ref"],
  grants: [
    {
      id: "g-1",
      tool: "shell",
      target: "curl https://app.example.com/export?token=example-token-full-target",
      created_at: "2026-01-05T10:20:00Z",
    },
  ],
};

const render = (over: Partial<CampaignDetail> = {}) =>
  renderToStaticMarkup(createElement(CampaignDetailInfo, { detail: { ...detail, ...over } }));

describe("CampaignDetailInfo", () => {
  test("shows fleet and machine limits and stop causes in the page's words", () => {
    const html = render();
    expect(html).toContain("Fleet");
    expect(html).toContain("hunt-box-1");
    expect(html).toContain("1.25M / 5M");
    expect(html).toContain("1.25M / 2M");
    expect(html).toContain("stopped by you");
    expect(html).toContain("hunt-box-1: tokens budget reached");
    expect(html).not.toMatch(/lane|expired|lapsed/i);
  });

  test("counted findings link by their three parts and bad refs stay plain text", () => {
    const html = render();
    expect(html).toContain('href="/findings/example-platform/example-program/idor-export"');
    expect(html).toContain("broken-ref");
    expect(html).not.toContain('href="/findings/broken-ref');
  });

  test("the grant target is shown in full as plain text, never a link", () => {
    const target = "curl https://app.example.com/export?token=" + "x".repeat(400);
    const html = render({ grants: [{ ...detail.grants[0], target }] });
    expect(html).toContain(target);
    expect(html).not.toContain('href="https://app.example.com');
    expect(html).toContain(">Revoke<");
  });

  test("an ended campaign has nothing left to wait for or revoke", () => {
    const html = render({ campaign: { ...detail.campaign, status: "ended" } });
    expect(html).toContain("curl https://app.example.com/export");
    expect(html).not.toContain(">Revoke<");
    expect(html).not.toContain("Waiting");
  });
});
