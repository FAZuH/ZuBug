import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import type { CampaignDetail } from "@/lib/campaigns";
import type { Machine } from "@/lib/machines";

import { CampaignDetailInfo } from "./campaign-detail-info";
import { MachineStops } from "./parts";

const modelA = { providerID: "example-provider", id: "example-model-a" };

const machine = (over: Partial<Machine> = {}): Machine => ({
  name: "hunt-box-1",
  healthy: true,
  problems: [],
  last_check_in: "2026-01-05T11:30:05Z",
  zb_version: "9.9.9",
  auto_accept: false,
  excluded: false,
  assignment: { coordinator: false, orchestrator: false },
  warnings: [],
  subagent_cap: 2,
  work_blocked: null,
  model: modelA,
  current_model: modelA,
  models: [modelA],
  stop: null,
  ...over,
});

const machines: Machine[] = [
  machine({ name: "hunt-box-1", stop: { reason: "model", since: "2026-01-05T11:20:00Z", detail: "switch failed" } }),
  machine({ name: "hunt-box-2", stop: { reason: "quota", since: "2026-01-05T11:20:00Z", detail: "quota reached" } }),
  machine({ name: "hunt-box-3" }),
];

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
  usage: {
    fleet: { time_seconds: 5400, tokens: 1250000, findings: 1 },
    machines: { "hunt-box-1": { time_seconds: 3600, tokens: 1250000, findings: 0, subagents: 2 } },
  },
  limits: [
    { scope: "fleet", budget: "tokens", limit: 5000000, used: 1250000, mode: "warn" },
    { scope: "machine", machine: "hunt-box-1", budget: "tokens", limit: 2000000, used: 1250000, mode: "warn" },
  ],
  stops: [
    { scope: "fleet", cause: "admin", since: "2026-01-05T11:30:00Z", interrupt: true },
    { scope: "machine", machine: "hunt-box-1", cause: "budget", budget: "tokens", since: "2026-01-05T11:30:00Z", interrupt: false },
  ],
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

const render = (over: Partial<CampaignDetail> = {}, machineList: Machine[] | null = machines) =>
  renderToStaticMarkup(createElement(CampaignDetailInfo, { detail: { ...detail, ...over }, machines: machineList }));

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

  test("a limit shows its mode next to the amount", () => {
    const html = render({
      limits: [
        { scope: "fleet", budget: "tokens", limit: 5000000, used: 1250000, mode: "warn" },
        { scope: "fleet", budget: "findings", limit: 3, used: 1, mode: "force" },
      ],
      usage: { fleet: { time_seconds: 0, tokens: 0, findings: 0 }, machines: {} },
    });
    expect(html).toContain("1.25M / 5M");
    expect(html).toContain(">warn<");
    expect(html).toContain(">force<");
    expect(html).not.toContain("undefined");
  });

  test("usage shows for budgets without a limit and never duplicates a limit", () => {
    const html = render({
      limits: [{ scope: "fleet", budget: "tokens", limit: 5000000, used: 1250000, mode: "warn" }],
      usage: {
        fleet: { time_seconds: 5400, tokens: 1250000, findings: 3 },
        machines: { "hunt-box-1": { time_seconds: 3600, tokens: 0, findings: 0, subagents: 2 } },
      },
    });
    expect(html).toContain("1 h 30 min");
    expect(html).toContain(">3<");
    expect(html).toContain(">2<");
    expect(html.match(/1\.25M/g)).toHaveLength(1);
    expect(html).not.toContain(">0 s<");
  });

  test("a campaign with no budget limits still shows its usage", () => {
    const html = render({
      limits: [],
      usage: {
        fleet: { time_seconds: 5400, tokens: 1250000, findings: 3 },
        machines: {},
      },
    });
    expect(html).toContain("Fleet");
    expect(html).toContain("1 h 30 min");
    expect(html).toContain("1.25M");
    expect(html).toContain(">3<");
    expect(html).not.toContain(" / ");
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

  test("a running campaign shows one line per stopped machine", () => {
    const html = render();
    expect(html).toContain("hunt-box-1: model stopped working");
    expect(html).toContain("hunt-box-2: provider quota ran out");
    expect(html).not.toContain("hunt-box-3:");
    expect(html).not.toMatch(/lane|expired|lapsed/i);
  });

  test("a failed machines load leaves the campaign page intact", () => {
    const html = render({}, null);
    expect(html).toContain("1.25M / 5M");
    expect(html).toContain("stopped by you");
    expect(html).not.toContain("Machine stops");
  });

  test("stopped, ended and prepared campaigns show no machine stops", () => {
    for (const status of ["stopped", "ended", "prepared"] as const) {
      const html = render({ campaign: { ...detail.campaign, status } });
      expect(html).not.toContain("Machine stops");
      expect(html).not.toContain("model stopped working");
    }
  });

  test("an ended campaign has nothing left to revoke", () => {
    const html = render({ campaign: { ...detail.campaign, status: "ended" } });
    expect(html).toContain("curl https://app.example.com/export");
    expect(html).not.toContain(">Revoke<");
  });

  test("MachineStops renders nothing without a machines list or stops", () => {
    expect(renderToStaticMarkup(createElement(MachineStops, { machines: null }))).toBe("");
    expect(renderToStaticMarkup(createElement(MachineStops, { machines: [machine()] }))).toBe("");
  });
});
