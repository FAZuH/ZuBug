import { expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import { AccountRow } from "./accounts-section";

const dana = { name: "dana", role: "reviewer" as const, disabled: false, createdAt: "2026-12-26T10:00:00Z" };
const html = renderToStaticMarkup(createElement(AccountRow, { account: dana, onChanged: () => {} }));

test("reviewer row labels the password and disabled buttons with the reviewer's name", () => {
  expect(html).toContain('aria-label="Set new password for dana"');
  expect(html).toContain(">Set new password<");
  expect(html).toContain('aria-label="Disable dana"');
});

test("a disabled reviewer row offers Enable", () => {
  const disabled = renderToStaticMarkup(
    createElement(AccountRow, { account: { ...dana, disabled: true }, onChanged: () => {} }),
  );
  expect(disabled).toContain('aria-label="Enable dana"');
});

test("the admin row has no disable or password controls", () => {
  const admin = renderToStaticMarkup(
    createElement(AccountRow, {
      account: { name: "admin", role: "admin", disabled: false, createdAt: "2026-12-26T10:00:00Z" },
      onChanged: () => {},
    }),
  );
  expect(admin).not.toContain("Set new password");
  expect(admin).not.toContain("Disable admin");
});
