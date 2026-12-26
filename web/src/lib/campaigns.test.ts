import { describe, expect, test } from "bun:test";

import {
  addMachineToDraft,
  budgetUsageLine,
  budgetsDraftOf,
  campaignButtons,
  campaignFormOf,
  currentCampaign,
  findingPath,
  formatBudgetAmount,
  formatCount,
  formatDuration,
  hasPreparedCampaign,
  machinesToAdd,
  MODE_LABELS,
  newCampaignButton,
  orderedCampaigns,
  parseBudgets,
  parseBudgetsDraft,
  parseCampaign,
  parseCampaignDetail,
  parseCampaignForm,
  parseCampaignChanges,
  parseCampaigns,
  parseProgramOptions,
  parseTargets,
  removeMachineFromDraft,
  stopCauseWords,
  stopScopeWords,
  type BudgetSettings,
  type Campaign,
} from "./campaigns";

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

const settings: BudgetSettings = {
  fleet: {
    time_seconds: { limit: 14400, mode: "warn" },
    tokens: { limit: 5000000, mode: "warn" },
    findings: { limit: 3, mode: "soft", min_severity: "high", counts_from: "poc_verified" },
    subagents: { limit: 4 },
  },
  machines: {
    "hunt-box-1": { tokens: { limit: 2000000, mode: "warn" } },
  },
  warn_grace: { percent: 120, seconds: 300 },
};

describe("parseCampaign", () => {
  test("reads a campaign answer", () => {
    expect(
      parseCampaign({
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
      }),
    ).toEqual(campaign());
  });

  test("a missing timeout reads as the default", () => {
    expect(parseCampaign({ id: "c-1", status: "prepared" })).toMatchObject({
      permission_timeout_minutes: 30,
      coordinator_machine: null,
      started_at: null,
    });
  });

  test.each([
    ["no id", { status: "running" }],
    ["an empty id", { id: "", status: "running" }],
    ["an unknown status", { id: "c-1", status: "paused" }],
    ["null", null],
    ["an array", []],
  ])("an answer with %s is not a campaign", (_name, value) => {
    expect(parseCampaign(value)).toBeNull();
  });
});

describe("parseCampaigns", () => {
  test("reads the list and skips malformed rows", () => {
    const answer = {
      count: 2,
      total: 2,
      campaigns: [{ id: "c-3", status: "running" }, { id: "c-2", status: "ended" }, { id: "c-1" }],
    };
    expect(parseCampaigns(answer)?.map((c) => c.id)).toEqual(["c-3", "c-2"]);
  });

  test.each([[{}], [{ campaigns: "none" }], [null]])("no campaigns list in %p is null", (body) => {
    expect(parseCampaigns(body)).toBeNull();
  });
});

test("ordered campaigns put current first, then prepared, then ended, keeping server order inside each", () => {
  const list = [
    campaign({ id: "old-1", status: "ended" }),
    campaign({ id: "prep-1", status: "prepared" }),
    campaign({ id: "old-2", status: "ended" }),
    campaign({ id: "run", status: "running" }),
  ];
  expect(orderedCampaigns(list).map((c) => c.id)).toEqual(["run", "prep-1", "old-1", "old-2"]);
});

test("current and prepared findings follow the status", () => {
  const list = [
    campaign({ id: "prep", status: "prepared" }),
    campaign({ id: "stop", status: "stopped" }),
    campaign({ id: "old", status: "ended" }),
  ];
  expect(currentCampaign(list)?.id).toBe("stop");
  expect(hasPreparedCampaign(list)).toBe(true);
  expect(currentCampaign([campaign({ status: "ended" })])).toBeNull();
  expect(hasPreparedCampaign([campaign({ status: "running" })])).toBe(false);
});

describe("parseCampaignDetail", () => {
  const answer = {
    campaign: { id: "c-3", status: "running", programs: [], targets: [] },
    usage: {
      fleet: { time_seconds: 5400, tokens: 1250000, findings: 1, subagents: 2 },
      machines: { "hunt-box-1": { time_seconds: 5400, tokens: 1250000 } },
    },
    limits: [
      { scope: "fleet", budget: "tokens", limit: 5000000, used: 1250000, mode: "warn" },
      { scope: "machine", machine: "hunt-box-1", budget: "tokens", limit: 2000000, used: 1250000, mode: "warn" },
    ],
    stops: [
      {
        scope: "machine",
        machine: "hunt-box-1",
        cause: "budget",
        budget: "tokens",
        mode: "warn",
        since: "2026-01-05T11:30:00Z",
        interrupt: false,
      },
    ],
    waiting: { reason: "quota", until: "2026-01-05T15:00:00Z" },
    findings: ["example-platform/example-program/idor-export"],
    grants: [
      { id: "g-1", tool: "bash", target: "curl https://app.example.com/export", created_at: "2026-01-05T10:20:00Z" },
    ],
  };

  test("reads limits, stops, waiting, findings and grants", () => {
    const detail = parseCampaignDetail(answer);
    expect(detail?.limits).toHaveLength(2);
    expect(detail?.limits[1]).toMatchObject({ scope: "machine", machine: "hunt-box-1", budget: "tokens" });
    expect(detail?.stops[0]).toMatchObject({ cause: "budget", budget: "tokens", interrupt: false });
    expect(detail?.waiting).toEqual({ reason: "quota", until: "2026-01-05T15:00:00Z" });
    expect(detail?.findings).toEqual(["example-platform/example-program/idor-export"]);
    expect(detail?.grants[0].target).toBe("curl https://app.example.com/export");
    expect(detail?.usage.machines["hunt-box-1"].tokens).toBe(1250000);
  });

  test("a null waiting stays null and bad entries are skipped", () => {
    const detail = parseCampaignDetail({
      ...answer,
      waiting: null,
      limits: [
        { scope: "elsewhere", budget: "tokens", limit: 1, used: 0 },
        { scope: "machine", budget: "tokens", limit: 1, used: 0 },
      ],
      stops: [{ scope: "fleet", cause: "unknown" }],
      grants: [{ id: "g-2" }, null],
    });
    expect(detail).toMatchObject({ waiting: null, limits: [], stops: [] });
    expect(detail?.grants).toEqual([{ id: "g-2", tool: "", target: "", created_at: "" }]);
  });

  test("a detail without its campaign is null", () => {
    expect(parseCampaignDetail({ ...answer, campaign: null })).toBeNull();
  });
});

test("findingPath encodes a three-part ref and refuses anything else", () => {
  expect(findingPath("example platform/example handle/idor export")).toBe(
    "/findings/example%20platform/example%20handle/idor%20export",
  );
  expect(findingPath("example/acme")).toBeNull();
  expect(findingPath("example//idor")).toBeNull();
});

test("stop words name the admin stop and the budget stop", () => {
  const admin = { scope: "fleet" as const, cause: "admin" as const, since: "", interrupt: true };
  const budget = {
    scope: "machine" as const,
    machine: "hunt-box-1",
    cause: "budget" as const,
    budget: "tokens" as const,
    since: "",
    interrupt: false,
  };
  expect([stopScopeWords(admin), stopCauseWords(admin)]).toEqual(["Fleet", "stopped by you"]);
  expect([stopScopeWords(budget), stopCauseWords(budget)]).toEqual(["hunt-box-1", "tokens budget"]);
  expect([stopCauseWords(admin), stopCauseWords(budget)].join(" ")).not.toMatch(/lane|expired|lapsed/i);
});

describe("parseBudgets", () => {
  test("reads the standing settings", () => {
    expect(parseBudgets(settings)).toEqual(settings);
  });

  test("keeps only budget entries the model knows", () => {
    const parsed = parseBudgets({
      fleet: { tokens: { limit: 10, mode: "soft" }, time_seconds: { limit: 60, mode: "warn" }, unknown: { limit: 1 } },
      machines: { "hunt-box-1": { subagents: { limit: 2 }, findings: { limit: 1 } }, "": {} },
      warn_grace: { percent: 110, seconds: 60 },
    });
    expect(parsed).toEqual({
      fleet: { tokens: { limit: 10, mode: "soft" }, time_seconds: { limit: 60, mode: "warn" } },
      machines: { "hunt-box-1": { subagents: { limit: 2 }, findings: { limit: 1, mode: "soft" } } },
      warn_grace: { percent: 110, seconds: 60 },
    });
  });

  test("a budget entry without a mode takes its kind's default", () => {
    const parsed = parseBudgets({
      fleet: { time_seconds: { limit: 60 }, tokens: { limit: 60 }, findings: { limit: 1 } },
      machines: {},
    });
    expect(parsed?.fleet).toEqual({
      time_seconds: { limit: 60, mode: "warn" },
      tokens: { limit: 60, mode: "warn" },
      findings: { limit: 1, mode: "soft" },
    });
  });

  test.each([[null], [{}], [{ fleet: "x" }]])("%p is not budget settings", (body) => {
    expect(parseBudgets(body)).toBeNull();
  });
});

describe("budgetsDraftOf and parseBudgetsDraft", () => {
  test("loading and saving unchanged sends an equal object, with no rounding loss", () => {
    const odd: BudgetSettings = {
      fleet: {
        time_seconds: { limit: 7199, mode: "warn" },
        tokens: { limit: 1234567, mode: "force" },
        findings: { limit: 2, mode: "soft", min_price_usd: 123.45, counts_from: "verified" },
        subagents: { limit: 3 },
      },
      machines: {
        "unknown-box": {
          time_seconds: { limit: 45, mode: "soft" },
          tokens: { limit: 1, mode: "warn" },
        },
      },
      warn_grace: { percent: 115, seconds: 301 },
    };
    const result = parseBudgetsDraft(budgetsDraftOf(odd));
    expect(result.errors).toEqual({});
    expect(result.settings).toEqual(odd);
  });

  test("the contract example also round-trips unchanged", () => {
    expect(parseBudgetsDraft(budgetsDraftOf(settings)).settings).toEqual(settings);
  });

  test("editing a budget converts hours, millions and minutes to server units", () => {
    const draft = budgetsDraftOf(settings);
    const edited = {
      ...draft,
      fleet: {
        ...draft.fleet,
        timeHours: "1.5",
        timeMode: "force" as const,
        tokensMillions: "2.5",
        tokensMode: "soft" as const,
        findingsCount: "7",
        findingsMode: "force" as const,
        findingsFilter: "price" as const,
        findingsPrice: "250.5",
        findingsCountsFrom: "verified" as const,
        subagentsCount: "9",
      },
      gracePercent: "110",
      graceMinutes: "7.5",
    };
    const result = parseBudgetsDraft(edited);
    expect(result.errors).toEqual({});
    expect(result.settings?.fleet).toEqual({
      time_seconds: { limit: 5400, mode: "force" },
      tokens: { limit: 2500000, mode: "soft" },
      findings: { limit: 7, mode: "force", counts_from: "verified", min_price_usd: 250.5 },
      subagents: { limit: 9 },
    });
    expect(result.settings?.warn_grace).toEqual({ percent: 110, seconds: 450 });
  });

  test("an emptied limit leaves that budget out", () => {
    const draft = budgetsDraftOf(settings);
    const edited = {
      ...draft,
      fleet: { ...draft.fleet, timeHours: "", tokensMillions: "", findingsCount: "", subagentsCount: "" },
    };
    expect(parseBudgetsDraft(edited).settings?.fleet).toEqual({});
  });

  test("a machine unknown to /api/machines stays when its row is unchanged", () => {
    const input: BudgetSettings = { fleet: {}, machines: { "unknown-box": { tokens: { limit: 5, mode: "warn" } } } };
    const draft = budgetsDraftOf(input);
    const result = parseBudgetsDraft(draft);
    expect(result.settings?.machines).toEqual(input.machines);
  });

  test("a machine row emptied of budgets leaves the settings unless it was an empty one loaded", () => {
    const draft = budgetsDraftOf({ fleet: {}, machines: { "hunt-box-1": { tokens: { limit: 5, mode: "warn" } } } });
    const edited = {
      ...draft,
      machines: draft.machines.map((m) => ({ ...m, scope: { ...m.scope, tokensMillions: "" } })),
    };
    expect(parseBudgetsDraft(edited).settings?.machines).toEqual({});
  });

  test.each([
    ["hours not a number", "not a number", "fleet.time_seconds", "Enter hours above zero."],
    ["hours zero", "0", "fleet.time_seconds", "Enter hours above zero."],
    ["hours too small to be a second", "0.0001", "fleet.time_seconds", "Enter hours above zero."],
    ["millions zero", "0", "fleet.tokens", "Enter millions above zero."],
    ["findings a fraction", "1.5", "fleet.findings", "Enter a whole count above zero."],
    ["findings zero", "0", "fleet.findings", "Enter a whole count above zero."],
    ["subagents zero", "0", "fleet.subagents", "Enter a whole count above zero."],
  ])("%s is refused on the fleet budget", (_name, value, key, message) => {
    const draft = budgetsDraftOf(settings);
    draft.fleet = { ...draft.fleet, timeHours: "", tokensMillions: "", findingsCount: "", subagentsCount: "" };
    if (key === "fleet.time_seconds") draft.fleet.timeHours = value;
    if (key === "fleet.tokens") draft.fleet.tokensMillions = value;
    if (key === "fleet.findings") draft.fleet.findingsCount = value;
    if (key === "fleet.subagents") draft.fleet.subagentsCount = value;
    draft.fleet.base = null;
    expect(parseBudgetsDraft(draft)).toEqual({ settings: null, errors: { [key]: message } });
  });

  test("a price filter without a price is refused", () => {
    const draft = budgetsDraftOf(settings);
    draft.fleet = { ...draft.fleet, findingsFilter: "price", findingsPrice: "", base: null };
    expect(parseBudgetsDraft(draft).errors["fleet.findings_price"]).toBe("Enter a price of zero or more.");
  });

  test.each([
    ["no percent", "grace.percent", "", "120", "Enter a percent above zero."],
    ["no minutes", "grace.minutes", "120", "", "Enter minutes of zero or more."],
    ["percent zero", "grace.percent", "0", "5", "Enter a percent above zero."],
    ["negative minutes", "grace.minutes", "120", "-1", "Enter minutes of zero or more."],
  ])("warn grace with %s is refused", (_name, key, percent, minutes, message) => {
    const draft = { ...budgetsDraftOf(settings), graceBase: null, gracePercent: percent, graceMinutes: minutes };
    expect(parseBudgetsDraft(draft)).toEqual({ settings: null, errors: { [key]: message } });
  });

  test("an empty warn grace is left out", () => {
    const draft = { ...budgetsDraftOf(settings), graceBase: null, gracePercent: "", graceMinutes: "" };
    expect(parseBudgetsDraft(draft).settings).toEqual({ fleet: settings.fleet, machines: settings.machines });
  });
});

test("machine row helpers add once, remove by name and offer only machines not yet listed", () => {
  const draft = budgetsDraftOf({ fleet: {}, machines: { "hunt-box-1": { tokens: { limit: 5, mode: "warn" } } } });
  const added = addMachineToDraft(draft, "hunt-box-2");
  expect(added.machines.map((m) => m.name)).toEqual(["hunt-box-1", "hunt-box-2"]);
  expect(addMachineToDraft(added, "hunt-box-2").machines).toHaveLength(2);
  expect(machinesToAdd(added, ["hunt-box-1", "hunt-box-2", "hunt-box-3"])).toEqual(["hunt-box-3"]);
  expect(removeMachineFromDraft(added, "hunt-box-1").machines.map((m) => m.name)).toEqual(["hunt-box-2"]);
});

test("the campaign form reads a campaign and parses back to its inputs", () => {
  const c = campaign({ coordinator_machine: null, targets: ["app.example.com", "api.example.com"] });
  const draft = campaignFormOf(c);
  expect(draft).toEqual({
    programs: ["example-platform/example-program"],
    instruction: "Look at the export features.",
    targets: "app.example.com\napi.example.com",
    coordinator: "",
    permissionTimeout: "30",
  });
  expect(parseCampaignForm(draft)).toEqual({
    value: {
      programs: ["example-platform/example-program"],
      instruction: "Look at the export features.",
      targets: ["app.example.com", "api.example.com"],
      coordinator_machine: null,
      permission_timeout_minutes: 30,
    },
    errors: {},
  });
});

test("changes to a running campaign carry only instruction, targets and timeout", () => {
  const draft = campaignFormOf(campaign());
  expect(parseCampaignChanges(draft)).toEqual({
    value: {
      instruction: "Look at the export features.",
      targets: ["app.example.com"],
      permission_timeout_minutes: 30,
    },
    errors: {},
  });
});

test("targets split one per line, trimming blanks", () => {
  expect(parseTargets(" app.example.com \n\napi.example.com\r\n")).toEqual(["app.example.com", "api.example.com"]);
});

test.each(["", "0", "-5", "30.5", "thirty"])("permission timeout %p is refused", (value) => {
  const draft = { ...campaignFormOf(campaign()), permissionTimeout: value };
  expect(parseCampaignForm(draft)).toEqual({
    value: null,
    errors: { permissionTimeout: "Enter whole minutes above zero." },
  });
});

test("program options become platform/handle values with their names", () => {
  expect(
    parseProgramOptions({
      programs: [
        { platform: "example-platform", handle: "example-program", name: "Example program" },
        { platform: "example-platform" },
        null,
      ],
    }),
  ).toEqual([{ value: "example-platform/example-program", name: "Example program" }]);
  expect(parseProgramOptions({})).toBeNull();
});

test.each([
  ["prepared", false],
  ["running", false],
  ["stopped", false],
  ["ended", false],
] as const)("a %s campaign shows the buttons its state allows", (status, busy) => {
  const b = campaignButtons(status, busy);
  const visible = Object.entries(b)
    .filter(([key, value]) => typeof value === "object" && (value as { visible: boolean }).visible)
    .map(([key]) => key)
    .sort();
  const expected =
    status === "prepared"
      ? ["discard", "edit", "save", "start"]
      : status === "running"
        ? ["save", "stop"]
        : status === "stopped"
          ? ["resume", "save"]
          : [];
  expect(visible).toEqual(expected);
  expect(b.canChangeFields).toBe(status !== "ended");
  expect(b.canChangeAssignment).toBe(status === "prepared");
});

test("while busy the visible campaign buttons are disabled", () => {
  const b = campaignButtons("prepared", true);
  expect([b.start, b.edit, b.discard, b.save]).toEqual([
    { visible: true, disabled: true },
    { visible: true, disabled: true },
    { visible: true, disabled: true },
    { visible: true, disabled: true },
  ]);
});

test("new campaign is offered only when nothing is prepared", () => {
  expect(newCampaignButton(false, false)).toEqual({ visible: true, disabled: false });
  expect(newCampaignButton(true, false)).toEqual({ visible: false, disabled: false });
  expect(newCampaignButton(false, true)).toEqual({ visible: true, disabled: true });
});

test("budget amounts are shown in human units", () => {
  expect(formatDuration(45)).toBe("45 s");
  expect(formatDuration(300)).toBe("5 min");
  expect(formatDuration(5400)).toBe("1 h 30 min");
  expect(formatDuration(14400)).toBe("4 h");
  expect(formatDuration(3661)).toBe("1 h 1 min");
  expect(formatBudgetAmount("tokens", 1250000)).toBe("1,250,000");
  expect(formatCount(12)).toBe("12");
  expect(budgetUsageLine("tokens", 1250000, 5000000)).toBe("1,250,000 / 5,000,000 tokens");
  expect(budgetUsageLine("time_seconds", 5400, 14400)).toBe("1 h 30 min / 4 h time");
  expect(MODE_LABELS).toEqual({
    warn: "Warn, then stop",
    soft: "Finish running",
    force: "Stop at once",
  });
});
