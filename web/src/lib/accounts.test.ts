import { expect, test } from "bun:test";

import {
  accountNameError,
  canVisit,
  findingsEmptyText,
  findingsTitle,
  loginBody,
  navLabel,
  parseMe,
  passwordChangeError,
  redirectFor,
  showsAccounts,
  showsAsk,
  showsBoardTimes,
  showsDuplicateLink,
  showsEvidenceZip,
  showsFindingById,
  showsHuntLink,
  showsLive,
  showsMcpToken,
  showsProgramFilter,
  showsProgramLink,
  showsReviewers,
  showsVersion,
  showsVideoFeedback,
  showsYourPassword,
  visibleNavIds,
  type Session,
} from "./accounts";
import type { RouteName } from "./router";

const oldAdmin: Session = { role: "admin", name: "", accounts: false };
const admin: Session = { role: "admin", name: "admin", accounts: true };
const reviewer: Session = { role: "reviewer", name: "dana", accounts: true };

test("an older server's /api/auth/me means admin and no accounts features", () => {
  expect(parseMe({ authenticated: true, credential_exists: true, needs_setup: false })).toEqual(oldAdmin);
});

test("a server with accounts sends name and role", () => {
  expect(parseMe({ authenticated: true, name: "admin", role: "admin" })).toEqual(admin);
  expect(parseMe({ authenticated: true, name: "dana", role: "reviewer" })).toEqual(reviewer);
});

test("a named account with a missing or unknown role fails closed as a reviewer", () => {
  const expected: Session = { role: "reviewer", name: "dana", accounts: true };
  expect(parseMe({ authenticated: true, name: "dana" })).toEqual(expected);
  expect(parseMe({ authenticated: true, name: "dana", role: "operator" })).toEqual(expected);
  expect(parseMe({ authenticated: true, name: "dana", role: "reviewer" })).toEqual(expected);
});

test("login omits an empty name so scripts keep logging in as admin", () => {
  expect(loginBody("", "secret")).toEqual({ password: "secret" });
  expect(loginBody("   ", "secret")).toEqual({ password: "secret" });
});

test("login sends a trimmed name when one is typed", () => {
  expect(loginBody(" dana ", "secret")).toEqual({ name: "dana", password: "secret" });
});

test.each([
  ["overview", false, "/findings"],
  ["active", false, "/findings"],
  ["agents", false, "/findings"],
  ["programs", false, "/findings"],
  ["programDetail", false, "/findings"],
  ["findings", true, null],
  ["findingDetail", true, null],
  ["findingReview", true, null],
  ["findingById", false, "/findings"],
  ["hunts", false, "/findings"],
  ["events", false, "/findings"],
  ["campaigns", false, "/findings"],
  ["campaignNew", false, "/findings"],
  ["campaignDetail", false, "/findings"],
  ["campaignBudgets", false, "/findings"],
  ["machines", false, "/findings"],
  ["permissions", false, "/findings"],
  ["settings", true, null],
] as [RouteName, boolean, string | null][])(
  "reviewer route %s: allowed=%s redirect=%s",
  (route, allowed, redirect) => {
    expect(canVisit("reviewer", route)).toBe(allowed);
    expect(redirectFor("reviewer", route)).toBe(redirect);
  },
);

test.each<RouteName>([
  "overview",
  "active",
  "agents",
  "programs",
  "programDetail",
  "findings",
  "findingDetail",
  "findingReview",
  "findingById",
  "hunts",
  "events",
  "campaigns",
  "campaignNew",
  "campaignDetail",
  "campaignBudgets",
  "machines",
  "permissions",
  "settings",
])("admin may visit %s and never redirects", (route) => {
  expect(canVisit("admin", route)).toBe(true);
  expect(redirectFor("admin", route)).toBeNull();
});

test("the reviewer navigation has only My findings and Settings", () => {
  expect(visibleNavIds("reviewer")).toEqual(["findings", "settings"]);
  expect(navLabel("reviewer", "findings", "Findings")).toBe("My findings");
  expect(navLabel("reviewer", "settings", "Settings")).toBe("Settings");
});

test("the admin navigation keeps every page and its labels", () => {
  expect(visibleNavIds("admin")).toEqual([
    "overview",
    "active",
    "permissions",
    "campaigns",
    "machines",
    "agents",
    "programs",
    "findings",
    "hunts",
    "events",
    "settings",
  ]);
  expect(navLabel("admin", "findings", "Findings")).toBe("Findings");
});

test("the findings list says My findings for a reviewer", () => {
  expect(findingsTitle("reviewer")).toBe("My findings");
  expect(findingsEmptyText("reviewer")).toBe("No findings are assigned to you.");
  expect(findingsTitle("admin")).toBe("Findings");
});

test("a reviewer sees none of the operator-only pages or actions", () => {
  expect(
    [
      showsLive("reviewer"),
      showsVersion("reviewer"),
      showsBoardTimes("reviewer"),
      showsMcpToken("reviewer"),
      showsAsk("reviewer"),
      showsEvidenceZip("reviewer"),
      showsVideoFeedback("reviewer"),
      showsProgramFilter("reviewer"),
      showsFindingById("reviewer"),
      showsProgramLink("reviewer"),
      showsHuntLink("reviewer"),
      showsDuplicateLink("reviewer"),
    ],
  ).toEqual([false, false, false, false, false, false, false, false, false, false, false, false]);
});

test("an admin keeps the operator actions", () => {
  expect(
    [
      showsLive("admin"),
      showsVersion("admin"),
      showsBoardTimes("admin"),
      showsMcpToken("admin"),
      showsAsk("admin"),
      showsEvidenceZip("admin"),
      showsVideoFeedback("admin"),
      showsProgramFilter("admin"),
      showsFindingById("admin"),
      showsProgramLink("admin"),
      showsHuntLink("admin"),
      showsDuplicateLink("admin"),
    ],
  ).toEqual([true, true, true, true, true, true, true, true, true, true, true, true]);
});

test("Your password shows for any role only when the server sends a name", () => {
  expect([showsYourPassword(oldAdmin), showsYourPassword(admin), showsYourPassword(reviewer)]).toEqual([
    false,
    true,
    true,
  ]);
});

test("Accounts and Reviewers show only for an admin on an accounts server", () => {
  expect([showsAccounts(oldAdmin), showsAccounts(admin), showsAccounts(reviewer)]).toEqual([false, true, false]);
  expect([showsReviewers(oldAdmin), showsReviewers(admin), showsReviewers(reviewer)]).toEqual([
    false,
    true,
    false,
  ]);
});

test.each([
  ["dana", null],
  ["a", null],
  ["reviewer-1", null],
  ["abc_123", null],
  ["a".repeat(32), null],
  ["", "Enter a name."],
  ["a".repeat(33), "Use 1 to 32 lowercase letters, digits, hyphens or underscores, starting with a letter or digit."],
  ["Dana", "Use 1 to 32 lowercase letters, digits, hyphens or underscores, starting with a letter or digit."],
  ["-dana", "Use 1 to 32 lowercase letters, digits, hyphens or underscores, starting with a letter or digit."],
  ["_dana", "Use 1 to 32 lowercase letters, digits, hyphens or underscores, starting with a letter or digit."],
  ["da na", "Use 1 to 32 lowercase letters, digits, hyphens or underscores, starting with a letter or digit."],
  ["admin", "That name is taken."],
  ["operator", "That name is taken."],
  ["agent", "That name is taken."],
] as [string, string | null][])("account name %p is valid=%s", (name, error) => {
  expect(accountNameError(name)).toBe(error);
});

test.each([
  ["old-secret", "new-secret", "new-secret", null],
  ["old-secret", "new-secret", "other-secret", "The new passwords do not match."],
  ["old-secret", "new-secret", "", "The new passwords do not match."],
  ["", "new-secret", "new-secret", "Enter your current password and a new password."],
  ["old-secret", "", "", "Enter your current password and a new password."],
] as [string, string, string, string | null][])(
  "password change check for %p + %p / %p is %s",
  (current, next, confirm, error) => {
    expect(passwordChangeError(current, next, confirm)).toBe(error);
  },
);
