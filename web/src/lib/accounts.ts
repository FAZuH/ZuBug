// Accounts, roles and what each role may see. Older servers send only
// authenticated/credential_exists/needs_setup: that is the admin with no
// account features shown.
import type { AnyObj } from "./api";
import type { RouteName } from "./router";

export type Role = "admin" | "reviewer";

export interface Session {
  role: Role;
  name: string;
  /** The server sends name and role: own password and account features exist. */
  accounts: boolean;
}

export function parseMe(me: AnyObj): Session {
  const hasName = typeof me.name === "string";
  const name = hasName ? (me.name as string) : "";
  // Only the old server's answer (no name) is the admin; a named account
  // without an explicit admin role fails closed as a reviewer.
  const role: Role = hasName && me.role !== "admin" ? "reviewer" : "admin";
  return { role, name, accounts: hasName };
}

export function passwordChangeError(current: string, next: string, confirm: string): string | null {
  if (!current || !next) return "Enter your current password and a new password.";
  if (next !== confirm) return "The new passwords do not match.";
  return null;
}

export function loginBody(name: string, password: string): AnyObj {
  const trimmed = name.trim();
  return trimmed ? { name: trimmed, password } : { password };
}

export const REVIEWER_LANDING = "/findings";

const ADMIN_NAV: RouteName[] = [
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
];

const REVIEWER_NAV: RouteName[] = ["findings", "settings"];
const REVIEWER_ROUTES: ReadonlySet<RouteName> = new Set([
  "findings",
  "findingDetail",
  "findingReview",
  "settings",
]);

export function visibleNavIds(role: Role): RouteName[] {
  return role === "admin" ? ADMIN_NAV : REVIEWER_NAV;
}

export function navLabel(role: Role, id: RouteName, label: string): string {
  return role === "reviewer" && id === "findings" ? "My findings" : label;
}

export function findingsTitle(role: Role): string {
  return role === "reviewer" ? "My findings" : "Findings";
}

export function findingsEyebrow(role: Role): string {
  return role === "reviewer" ? "Assigned" : "Triage";
}

export function findingsEmptyText(role: Role): string {
  return role === "reviewer" ? "No findings are assigned to you." : "No findings yet.";
}

export function canVisit(role: Role, route: RouteName): boolean {
  return role === "admin" || REVIEWER_ROUTES.has(route);
}

export function redirectFor(role: Role, route: RouteName): string | null {
  return canVisit(role, route) ? null : REVIEWER_LANDING;
}

// What a reviewer may not use: hidden controls, not only refused requests.
export const showsLive = (role: Role) => role === "admin";
export const showsVersion = (role: Role) => role === "admin";
export const showsBoardTimes = (role: Role) => role === "admin";
export const showsMcpToken = (role: Role) => role === "admin";
export const showsAsk = (role: Role) => role === "admin";
export const showsEvidenceZip = (role: Role) => role === "admin";
export const showsVideoFeedback = (role: Role) => role === "admin";
export const showsProgramFilter = (role: Role) => role === "admin";
export const showsFindingById = (role: Role) => role === "admin";
export const showsProgramLink = (role: Role) => role === "admin";
export const showsHuntLink = (role: Role) => role === "admin";
export const showsDuplicateLink = (role: Role) => role === "admin";

export const showsYourPassword = (session: Session) => session.accounts;
export const showsAccounts = (session: Session) => session.accounts && session.role === "admin";
export const showsReviewers = (session: Session) => session.accounts && session.role === "admin";

export const ACCOUNT_NAME_RE = /^[a-z0-9][a-z0-9_-]{0,31}$/;
const RESERVED_NAMES = ["admin", "operator", "agent"];

/** null: the name is allowed. A plain reason otherwise. */
export function accountNameError(name: string): string | null {
  if (!name) return "Enter a name.";
  if (!ACCOUNT_NAME_RE.test(name)) {
    return "Use 1 to 32 lowercase letters, digits, hyphens or underscores, starting with a letter or digit.";
  }
  if (RESERVED_NAMES.includes(name)) return "That name is taken.";
  return null;
}
