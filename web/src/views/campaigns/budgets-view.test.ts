import { expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import { budgetsDraftOf, parseBudgets } from "@/lib/campaigns";
import { saveBudgets } from "@/lib/campaigns-api";

import { BudgetScopeFields, BudgetsForm, budgetSaveOutcome } from "./budgets-view";

const settings = {
  fleet: {
    time_seconds: { limit: 14400, mode: "warn" as const },
    tokens: { limit: 5000000, mode: "warn" as const },
    findings: { limit: 3, mode: "soft" as const, min_severity: "high" as const, counts_from: "poc_verified" as const },
  },
  machines: {},
  warn_grace: { percent: 120, seconds: 300 },
};

test("the fleet budget fields label every budget and show the loaded values", () => {
  const draft = budgetsDraftOf(settings).fleet;
  const html = renderToStaticMarkup(
    createElement(BudgetScopeFields, {
      scopeKey: "fleet",
      scopeLabel: "Fleet",
      draft,
      errors: new Map(),
      disabled: false,
      withSubagents: false,
      onChange: () => {},
    }),
  );
  expect(html).toContain("Time (hours)");
  expect(html).toContain("Tokens (millions)");
  expect(html).toContain("Findings");
  expect(html).not.toContain("Subagents");
  expect(html).toContain("Counts from");
  expect(html).toContain('value="4"');
  expect(html).toContain('value="3"');
  expect(html).toContain('value="5"');
  expect(html).toContain('aria-label="Fleet minimum severity"');
  expect(html).not.toMatch(/lane|expired|lapsed/i);
});

test("field errors are announced next to their field", () => {
  const draft = budgetsDraftOf(settings).fleet;
  const html = renderToStaticMarkup(
    createElement(BudgetScopeFields, {
      scopeKey: "fleet",
      scopeLabel: "Fleet",
      draft: { ...draft, findingsFilter: "price", findingsPrice: "" },
      errors: new Map([["fleet.findings_price", "Enter a price of zero or more."]]),
      disabled: false,
      withSubagents: false,
      onChange: () => {},
    }),
  );
  expect(html).toContain('aria-label="Fleet minimum price in USD"');
  expect(html).toContain("Enter a price of zero or more.");
});

test("a budget with no amount has its mode off and no findings filter", () => {
  const html = renderToStaticMarkup(
    createElement(BudgetScopeFields, {
      scopeKey: "fleet",
      scopeLabel: "Fleet",
      draft: budgetsDraftOf({ fleet: {}, machines: {} }).fleet,
      errors: new Map(),
      disabled: false,
      withSubagents: false,
      onChange: () => {},
    }),
  );
  expect(html.match(/<button[^>]*disabled[^>]*mode"/g)).toHaveLength(3);
  expect(html).not.toContain("Counts from");
});

test("the fleet section has no Subagents field and each machine has one", () => {
  const parsed = parseBudgets({
    fleet: {},
    machines: { "hunt-box-1": { subagents: { limit: 2 } } },
  })!;
  const html = renderToStaticMarkup(createElement(BudgetsForm, { settings: parsed, machines: ["hunt-box-1"] }));
  expect(html).not.toContain('id="fleet-subagents"');
  expect(html).toContain('id="machines.hunt-box-1-subagents"');
  expect(html.match(/>Subagents</g)).toHaveLength(1);
});

test("a machine subagents count error is shown next to the field", () => {
  const draft = budgetsDraftOf({ fleet: {}, machines: { "hunt-box-1": { subagents: { limit: 2 } } } }).machines[0].scope;
  const html = renderToStaticMarkup(
    createElement(BudgetScopeFields, {
      scopeKey: "machines.hunt-box-1",
      scopeLabel: "hunt-box-1",
      draft: { ...draft, subagentsCount: "0" },
      errors: new Map([["machines.hunt-box-1.subagents", "Enter a whole count above zero."]]),
      disabled: false,
      withSubagents: true,
      onChange: () => {},
    }),
  );
  expect(html).toContain("Enter a whole count above zero.");
});

test("a machine with other budgets and no subagents loads with an empty Subagents field", () => {
  const parsed = parseBudgets({
    fleet: {},
    machines: { "hunt-box-1": { tokens: { limit: 5, mode: "warn" } } },
  })!;
  const html = renderToStaticMarkup(createElement(BudgetsForm, { settings: parsed, machines: ["hunt-box-1"] }));
  expect(html).toContain('id="machines.hunt-box-1-tokens"');
  expect(html).toContain('id="machines.hunt-box-1-subagents"');
  expect(html).not.toContain("Enter a whole count above zero.");
});

test("the budgets form renders prototype-like machine names", () => {
  const names = ["__proto__", "constructor", "toString"];
  const parsed = parseBudgets(
    JSON.parse(
      '{"fleet":{},"machines":{"__proto__":{"tokens":{"limit":5,"mode":"warn"}},"constructor":{"tokens":{"limit":6,"mode":"warn"}},"toString":{"tokens":{"limit":7,"mode":"warn"}}}}',
    ),
  )!;
  const html = renderToStaticMarkup(createElement(BudgetsForm, { settings: parsed, machines: names }));
  for (const name of names) {
    expect(html).toContain(name);
    expect(html).toContain('id="machines.' + name + '-tokens"');
  }
  const scope = renderToStaticMarkup(
    createElement(BudgetScopeFields, {
      scopeKey: "machines.toString",
      scopeLabel: "toString",
      draft: budgetsDraftOf(parsed).machines.find((machine) => machine.name === "toString")!.scope,
      errors: new Map([["machines.toString.tokens", "Enter millions above zero."]]),
      disabled: false,
      withSubagents: true,
      onChange: () => {},
    }),
  );
  expect(scope).toContain("Enter millions above zero.");
});

test("a failed or unreadable budget save becomes an error, not saved", async () => {
  const realFetch = globalThis.fetch;
  try {
    globalThis.fetch = (async () =>
      new Response(JSON.stringify({ error: "store is busy" }), { status: 409 })) as unknown as typeof fetch;
    expect(budgetSaveOutcome(await saveBudgets(settings))).toEqual({ next: null, error: "store is busy" });

    globalThis.fetch = (async () => new Response(JSON.stringify({}), { status: 200 })) as unknown as typeof fetch;
    expect(budgetSaveOutcome(await saveBudgets(settings))).toEqual({
      next: null,
      error: "The server's answer was not understood.",
    });
  } finally {
    globalThis.fetch = realFetch;
  }
});

test("a readable budget save replaces the stored draft", async () => {
  const realFetch = globalThis.fetch;
  try {
    globalThis.fetch = (async () =>
      new Response(JSON.stringify(settings), { status: 200 })) as unknown as typeof fetch;
    expect(budgetSaveOutcome(await saveBudgets(settings))).toEqual({
      next: budgetsDraftOf(settings),
      error: "",
    });
  } finally {
    globalThis.fetch = realFetch;
  }
});
