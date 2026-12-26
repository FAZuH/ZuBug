import { expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import { budgetsDraftOf } from "@/lib/campaigns";

import { BudgetScopeFields } from "./budgets-view";

const settings = {
  fleet: {
    time_seconds: { limit: 14400, mode: "warn" as const },
    tokens: { limit: 5000000, mode: "warn" as const },
    findings: { limit: 3, mode: "soft" as const, min_severity: "high" as const, counts_from: "poc_verified" as const },
    subagents: { limit: 4 },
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
      errors: {},
      disabled: false,
      onChange: () => {},
      idPrefix: "fleet",
    }),
  );
  expect(html).toContain("Time (hours)");
  expect(html).toContain("Tokens (millions)");
  expect(html).toContain("Findings");
  expect(html).toContain("Subagents");
  expect(html).toContain("Counts from");
  expect(html).toContain('value="4"');
  expect(html).toContain('value="3"');
  expect(html).toContain('value="5"');
  expect(html).toContain("Min severity");
  expect(html).not.toMatch(/lane|expired|lapsed/i);
});

test("field errors are announced next to their field", () => {
  const draft = budgetsDraftOf(settings).fleet;
  const html = renderToStaticMarkup(
    createElement(BudgetScopeFields, {
      scopeKey: "fleet",
      scopeLabel: "Fleet",
      draft: { ...draft, findingsFilter: "price", findingsPrice: "" },
      errors: { "fleet.findings_price": "Enter a price of zero or more." },
      disabled: false,
      onChange: () => {},
      idPrefix: "fleet",
    }),
  );
  expect(html).toContain("Min price (USD)");
  expect(html).toContain("Enter a price of zero or more.");
});
