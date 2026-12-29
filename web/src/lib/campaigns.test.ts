import { describe, expect, test } from "bun:test";
import { gen, property } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";

import {
  addMachineToDraft,
  budgetGroups,
  budgetsDraftOf,
  campaignButtons,
  campaignFormOf,
  currentCampaign,
  editedFields,
  findingPath,
  formatBudgetAmount,
  formatCount,
  formatDuration,
  limitsByScope,
  machinesToAdd,
  orderedCampaigns,
  parseBudgets,
  parseBudgetsDraft,
  parseCampaign,
  parseCampaignChanges,
  parseCampaignDetail,
  parseCampaignForm,
  parseCampaignPage,
  parseCampaigns,
  parseProgramOptions,
  parseTargets,
  removeMachineFromDraft,
  stopWords,
  usageText,
  withCurrent,
  type BudgetSettings,
  type Campaign,
  type Limit,
  type Stop,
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
  },
  machines: {
    "hunt-box-1": { tokens: { limit: 2000000, mode: "warn" }, subagents: { limit: 2 } },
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

  test("a page keeps its count and total, when the server sends them", () => {
    expect(parseCampaignPage({ count: 2, total: 5, campaigns: [{ id: "c-3", status: "running" }] })).toEqual({
      campaigns: [expect.objectContaining({ id: "c-3" })],
      count: 2,
      total: 5,
    });
    expect(parseCampaignPage({ campaigns: [{ id: "c-3", status: "running" }] })).toMatchObject({
      count: 1,
      total: null,
    });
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

test("the current campaign is the running or stopped one", () => {
  const list = [
    campaign({ id: "prep", status: "prepared" }),
    campaign({ id: "stop", status: "stopped" }),
    campaign({ id: "old", status: "ended" }),
  ];
  expect(currentCampaign(list)?.id).toBe("stop");
  expect(currentCampaign([campaign({ status: "ended" })])).toBeNull();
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
    findings: ["example-platform/example-program/idor-export"],
    grants: [
      { id: "g-1", tool: "bash", target: "curl https://app.example.com/export", created_at: "2026-01-05T10:20:00Z" },
    ],
  };

  test("reads usage, limits, stops, findings and grants", () => {
    const detail = parseCampaignDetail(answer);
    expect(detail?.usage).toEqual({
      fleet: { time_seconds: 5400, tokens: 1250000, findings: 1 },
      machines: { "hunt-box-1": { time_seconds: 5400, tokens: 1250000, findings: 0, subagents: 0 } },
    });
    expect(detail?.limits).toHaveLength(2);
    expect(detail?.limits[1]).toMatchObject({ scope: "machine", machine: "hunt-box-1", budget: "tokens" });
    expect(detail?.stops[0]).toMatchObject({ cause: "budget", budget: "tokens", interrupt: false });
    expect(detail).not.toHaveProperty("waiting");
    expect(detail?.findings).toEqual(["example-platform/example-program/idor-export"]);
    expect(detail?.grants[0].target).toBe("curl https://app.example.com/export");
  });

  test("a missing usage reads as zeros", () => {
    const detail = parseCampaignDetail({ ...answer, usage: null });
    expect(detail?.usage).toEqual({
      fleet: { time_seconds: 0, tokens: 0, findings: 0 },
      machines: {},
    });
  });

  test("a waiting field from the server is ignored and bad entries are skipped", () => {
    const detail = parseCampaignDetail({
      ...answer,
      waiting: { reason: "quota", until: "2026-01-05T15:00:00Z" },
      limits: [
        { scope: "elsewhere", budget: "tokens", limit: 1, used: 0 },
        { scope: "machine", budget: "tokens", limit: 1, used: 0 },
      ],
      stops: [{ scope: "fleet", cause: "unknown" }],
      grants: [{ id: "g-2" }, null],
    });
    expect(detail).toMatchObject({ limits: [], stops: [] });
    expect(detail).not.toHaveProperty("waiting");
    expect(detail?.grants).toEqual([{ id: "g-2", tool: "", target: "", created_at: "" }]);
  });

  test("a detail without its campaign is null", () => {
    expect(parseCampaignDetail({ ...answer, campaign: null })).toBeNull();
  });

  test("a fleet subagents limit from the server is ignored, machine ones stay", () => {
    const detail = parseCampaignDetail({
      ...answer,
      limits: [
        { scope: "fleet", budget: "subagents", limit: 4, used: 2 },
        { scope: "machine", machine: "hunt-box-1", budget: "subagents", limit: 2, used: 1 },
      ],
    });
    expect(detail?.limits).toEqual([
      { scope: "machine", machine: "hunt-box-1", budget: "subagents", limit: 2, used: 1 },
    ]);
  });
});

test("findingPath encodes a three-part ref and refuses anything else", () => {
  expect(findingPath("example platform/example handle/idor export")).toBe(
    "/findings/example%20platform/example%20handle/idor%20export",
  );
  expect(findingPath("example/acme")).toBeNull();
  expect(findingPath("example//idor")).toBeNull();
  expect(findingPath("example/acme/..")).toBeNull();
  expect(findingPath("example/./idor")).toBeNull();
});

test.each<[Omit<Stop, "since" | "interrupt">, string]>([
  [{ scope: "fleet", cause: "admin" }, "stopped by you"],
  [{ scope: "machine", machine: "hunt-box-1", cause: "admin" }, "hunt-box-1 stopped by you"],
  [{ scope: "fleet", cause: "budget", budget: "time_seconds" }, "time budget reached"],
  [{ scope: "machine", machine: "hunt-box-1", cause: "budget", budget: "tokens" }, "hunt-box-1: tokens budget reached"],
])("the stop %p reads %p", (stop, words) => {
  expect(stopWords({ ...stop, since: "", interrupt: false })).toBe(words);
});

test("stop words never say lane, expired or lapsed", () => {
  const words = [
    stopWords({ scope: "fleet", cause: "admin", since: "", interrupt: false }),
    stopWords({ scope: "machine", machine: "hunt-box-1", cause: "budget", budget: "subagents", since: "", interrupt: false }),
  ].join(" ");
  expect(words).not.toMatch(/lane|expired|lapsed/i);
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

  test("a fleet subagents cap from the server is ignored", () => {
    const parsed = parseBudgets({
      fleet: { tokens: { limit: 10, mode: "warn" }, subagents: { limit: 4 } },
      machines: {},
    });
    expect(parsed?.fleet).toEqual({ tokens: { limit: 10, mode: "warn" } });
    expect(parsed?.fleet).not.toHaveProperty("subagents");
  });

  test.each(["__proto__", "constructor", "toString"])(
    "a machine named %s stays an ordinary key through a round trip",
    (name) => {
      const body = JSON.parse('{"fleet":{},"machines":{}}');
      body.machines = JSON.parse('{"' + name + '":{"tokens":{"limit":5,"mode":"warn"},"subagents":{"limit":1}}}');
      const fromApi = parseBudgets(body);
      expect(fromApi?.machines[name]).toEqual({ tokens: { limit: 5, mode: "warn" }, subagents: { limit: 1 } });
      expect(Object.prototype.hasOwnProperty.call(fromApi?.machines, name)).toBe(true);
      expect(parseBudgetsDraft(budgetsDraftOf(fromApi!)).settings?.machines[name]).toEqual({
        tokens: { limit: 5, mode: "warn" },
        subagents: { limit: 1 },
      });
    },
  );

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
      },
      machines: {
        "unknown-box": {
          time_seconds: { limit: 45, mode: "soft" },
          tokens: { limit: 1, mode: "warn" },
          subagents: { limit: 2 },
        },
      },
      warn_grace: { percent: 115, seconds: 301 },
    };
    const result = parseBudgetsDraft(budgetsDraftOf(odd));
    expect(result.errors).toEqual(new Map());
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
      },
      gracePercent: "110",
      graceMinutes: "7.5",
    };
    const result = parseBudgetsDraft(edited);
    expect(result.errors).toEqual(new Map());
    expect(result.settings?.fleet).toEqual({
      time_seconds: { limit: 5400, mode: "force" },
      tokens: { limit: 2500000, mode: "soft" },
      findings: { limit: 7, mode: "force", counts_from: "verified", min_price_usd: 250.5 },
    });
    expect(result.settings?.warn_grace).toEqual({ percent: 110, seconds: 450 });
  });

  test("a fleet subagents count is never sent", () => {
    const draft = budgetsDraftOf(settings);
    draft.fleet.subagentsCount = "9";
    const result = parseBudgetsDraft(draft);
    expect(result.errors).toEqual(new Map());
    expect(result.settings?.fleet).not.toHaveProperty("subagents");
  });

  test("an emptied limit leaves that budget out", () => {
    const draft = budgetsDraftOf(settings);
    const edited = {
      ...draft,
      fleet: { ...draft.fleet, timeHours: "", tokensMillions: "", findingsCount: "" },
    };
    expect(parseBudgetsDraft(edited).settings?.fleet).toEqual({});
  });

  test("values the form does not offer survive an edit elsewhere", () => {
    const fromApi: BudgetSettings = {
      fleet: {
        tokens: { limit: 10, mode: "warn" },
        findings: { limit: 2, mode: "soft", min_severity: "unknown", counts_from: "reportable" },
      },
      machines: {},
    };
    const draft = budgetsDraftOf(parseBudgets(fromApi)!);
    draft.fleet.tokensMillions = "2";

    expect(parseBudgetsDraft(draft).settings?.fleet.findings).toEqual(fromApi.fleet.findings);
  });

  test("a findings budget without counts_from is sent back without one", () => {
    const fromApi: BudgetSettings = { fleet: { findings: { limit: 2, mode: "soft" } }, machines: {} };

    expect(parseBudgetsDraft(budgetsDraftOf(fromApi)).settings).toEqual(fromApi);
  });

  test("an unknown or empty machine stays listed until it is removed", () => {
    const input: BudgetSettings = {
      fleet: {},
      machines: {
        "unknown-box": { tokens: { limit: 5, mode: "warn" }, subagents: { limit: 1 } },
        "idle-box": { subagents: { limit: 1 } },
      },
    };
    const draft = budgetsDraftOf(input);

    expect(parseBudgetsDraft(draft).settings?.machines).toEqual(input.machines);
    expect(parseBudgetsDraft(removeMachineFromDraft(draft, "unknown-box")).settings?.machines).toEqual({
      "idle-box": { subagents: { limit: 1 } },
    });
  });

  test.each([
    ["hours not a number", "not a number", "fleet.time_seconds", "Enter hours above zero."],
    ["hours zero", "0", "fleet.time_seconds", "Enter hours above zero."],
    ["hours too small to be a second", "0.0001", "fleet.time_seconds", "Enter hours above zero."],
    ["millions zero", "0", "fleet.tokens", "Enter millions above zero."],
    ["findings a fraction", "1.5", "fleet.findings", "Enter a whole count above zero."],
    ["findings zero", "0", "fleet.findings", "Enter a whole count above zero."],
  ])("%s is refused on the fleet budget", (_name, value, key, message) => {
    const draft = budgetsDraftOf(settings);
    draft.fleet = { ...draft.fleet, timeHours: "", tokensMillions: "", findingsCount: "" };
    if (key === "fleet.time_seconds") draft.fleet.timeHours = value;
    if (key === "fleet.tokens") draft.fleet.tokensMillions = value;
    if (key === "fleet.findings") draft.fleet.findingsCount = value;
    expect(parseBudgetsDraft(draft)).toEqual({ settings: null, errors: new Map([[key, message]]) });
  });

  test.each([
    ["zero", "0"],
    ["a fraction", "1.5"],
    ["not a number", "many"],
  ])("a filled machine subagents count that is %s is refused", (_name, value) => {
    const draft = budgetsDraftOf(settings);
    draft.machines[0].scope.subagentsCount = value;
    expect(parseBudgetsDraft(draft)).toEqual({
      settings: null,
      errors: new Map([["machines.hunt-box-1.subagents", "Enter a whole count above zero."]]),
    });
  });

  test("a machine with other budgets and no subagents loads and saves without subagents", () => {
    const input: BudgetSettings = {
      fleet: {},
      machines: { "hunt-box-1": { tokens: { limit: 5, mode: "warn" } } },
    };
    const draft = budgetsDraftOf(input);
    expect(draft.machines[0].scope.subagentsCount).toBe("");
    const result = parseBudgetsDraft(draft);
    expect(result.errors).toEqual(new Map());
    expect(result.settings?.machines["hunt-box-1"]).toEqual({ tokens: { limit: 5, mode: "warn" } });
    expect(result.settings?.machines["hunt-box-1"]).not.toHaveProperty("subagents");
  });

  test("a price filter without a price is refused", () => {
    const draft = budgetsDraftOf(settings);
    draft.fleet = { ...draft.fleet, findingsFilter: "price", findingsPrice: "" };
    expect(parseBudgetsDraft(draft).errors.get("fleet.findings_price")).toBe("Enter a price of zero or more.");
  });

  test.each([
    ["no percent", "grace.percent", "", "2", "Enter a whole percent, 100 or more."],
    ["a percent under 100", "grace.percent", "99", "5", "Enter a whole percent, 100 or more."],
    ["a fraction of a percent", "grace.percent", "120.5", "5", "Enter a whole percent, 100 or more."],
    ["no minutes", "grace.minutes", "120", "", "Enter minutes of zero or more."],
    ["negative minutes", "grace.minutes", "120", "-1", "Enter minutes of zero or more."],
  ])("warn grace with %s is refused", (_name, key, percent, minutes, message) => {
    const draft = { ...budgetsDraftOf(settings), gracePercent: percent, graceMinutes: minutes };
    expect(parseBudgetsDraft(draft)).toEqual({ settings: null, errors: new Map([[key, message]]) });
  });

  test("an empty warn grace is left out", () => {
    const draft = { ...budgetsDraftOf(settings), gracePercent: "", graceMinutes: "" };
    expect(parseBudgetsDraft(draft).settings).toEqual({ fleet: settings.fleet, machines: settings.machines });
  });
});

const amounts = gen.int({ min: 1, max: 1_000_000_000 });

propTest(
  "loading any amounts and saving them unchanged sends the same numbers",
  property(amounts, amounts, gen.int({ min: 0, max: 86_400 }), (seconds, tokens, grace) => {
    const loaded: BudgetSettings = {
      fleet: { time_seconds: { limit: seconds, mode: "warn" }, tokens: { limit: tokens, mode: "soft" } },
      machines: {},
      warn_grace: { percent: 120, seconds: grace },
    };
    expect(parseBudgetsDraft(budgetsDraftOf(loaded)).settings).toEqual(loaded);
  }),
);

test("a current value outside the offered choices is offered too", () => {
  expect(withCurrent(["poc_verified", "verified"], "reportable")).toEqual(["poc_verified", "verified", "reportable"]);
  expect(withCurrent(["poc_verified", "verified"], "verified")).toEqual(["poc_verified", "verified"]);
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
  ["prepared", ["start", "discard"]],
  ["running", ["stop"]],
  ["stopped", ["resume"]],
  ["ended", []],
] as const)("a %s campaign shows the buttons its state allows", (status, expected) => {
  const shown = Object.entries(campaignButtons(status))
    .filter(([, visible]) => visible)
    .map(([name]) => name);
  expect(shown).toEqual([...expected]);
});

test("start cannot work while another campaign runs", () => {
  expect(campaignButtons("prepared", true)).toMatchObject({ start: true, startBlocked: true });
});

test("an open form holds only the touched fields, so the others follow the server", () => {
  const before = campaignFormOf(campaign());
  const edits = editedFields({ ...before, instruction: "Look at the uploads." }, before);
  const after = campaignFormOf(campaign({ targets: ["api.example.com"] }));

  expect({ ...after, ...edits }).toMatchObject({ instruction: "Look at the uploads.", targets: "api.example.com" });
});

test("a field typed back to the server's value is not an edit", () => {
  const server = campaignFormOf(campaign());
  expect(editedFields({ ...server, programs: [...server.programs] }, server)).toEqual({});
});

test("budget amounts are shown in human units", () => {
  expect(formatDuration(45)).toBe("45 s");
  expect(formatDuration(300)).toBe("5 min");
  expect(formatDuration(5400)).toBe("1 h 30 min");
  expect(formatDuration(14400)).toBe("4 h");
  expect(formatDuration(3661)).toBe("1 h 1 min");
  expect(formatCount(1250)).toBe("1,250");
});

test.each([
  [999, "999"],
  [50_000, "50k"],
  [1_250_000, "1.25M"],
  [1_999_999, "1.99M"],
  [2_000_000, "2M"],
])("%p tokens read %p, never rounded up to a limit", (tokens, words) => {
  expect(formatBudgetAmount("tokens", tokens)).toBe(words);
});

test("limits are grouped by scope, fleet and each machine, with used against limit", () => {
  const limits: Limit[] = [
    { scope: "fleet", budget: "tokens", limit: 5_000_000, used: 1_250_000 },
    { scope: "machine", machine: "hunt-box-1", budget: "time_seconds", limit: 14_400, used: 5400 },
    { scope: "fleet", budget: "findings", limit: 3, used: 1 },
  ];
  const groups = limitsByScope(limits).map((group) => [group.scope, group.limits.map(usageText)]);

  expect(groups).toEqual([
    ["Fleet", ["1.25M / 5M", "1 / 3"]],
    ["hunt-box-1", ["1 h 30 min / 4 h"]],
  ]);
});

test("a machine named Fleet keeps its own group and key", () => {
  const limits: Limit[] = [
    { scope: "fleet", budget: "tokens", limit: 5_000_000, used: 1_250_000 },
    { scope: "machine", machine: "Fleet", budget: "tokens", limit: 2_000_000, used: 500_000 },
  ];
  const groups = limitsByScope(limits);
  expect(groups.map((group) => [group.key, group.scope, group.limits.length])).toEqual([
    ["fleet", "Fleet", 1],
    ["machine:Fleet", "Fleet", 1],
  ]);
});

test("usage fills only the budgets without a limit, per fleet and machine", () => {
  const limits: Limit[] = [{ scope: "fleet", budget: "tokens", limit: 5_000_000, used: 1_250_000, mode: "warn" }];
  const groups = budgetGroups(limits, {
    fleet: { time_seconds: 5400, tokens: 1_250_000, findings: 1 },
    machines: {
      "hunt-box-2": { time_seconds: 3600, tokens: 0, findings: 0, subagents: 2 },
      "hunt-box-1": { time_seconds: 0, tokens: 0, findings: 0, subagents: 0 },
    },
  });
  expect(
    groups.map((group) => [
      group.key,
      group.entries.map((entry) => [entry.budget, entry.used, entry.limit ? "limit" : "usage"]),
    ]),
  ).toEqual([
    [
      "fleet",
      [
        ["time_seconds", 5400, "usage"],
        ["tokens", 1_250_000, "limit"],
        ["findings", 1, "usage"],
      ],
    ],
    [
      "machine:hunt-box-2",
      [
        ["time_seconds", 3600, "usage"],
        ["subagents", 2, "usage"],
      ],
    ],
  ]);
});
