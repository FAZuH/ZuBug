// Accounts, assignments and the account's own password, as the server API
// answers them. A server without those routes answers 404 or the web app's
// own page: that is null, so the sections hide quietly.
import { enc, notifyUnauthenticated, postJSON, type AnyObj } from "./api";
import type { Role } from "./accounts";
import type { FindingRef } from "./review";

export interface Account {
  name: string;
  role: Role;
  disabled: boolean;
  createdAt: string;
}

export interface Assignment {
  name: string;
  assignedBy: string;
  assignedAt: string;
  removedBy: string;
  removedAt: string | null;
}

const str = (v: unknown): string => (typeof v === "string" ? v : "");

export function parseAccount(value: unknown): Account | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const raw = value as AnyObj;
  if (typeof raw.name !== "string" || !raw.name) return null;
  return {
    name: raw.name,
    // Missing or unknown roles fail closed as reviewers; only admin is admin.
    role: raw.role === "admin" ? "admin" : "reviewer",
    disabled: raw.disabled === true,
    createdAt: str(raw.created_at),
  };
}

export function parseAccounts(body: AnyObj | null): Account[] | null {
  if (!body || !Array.isArray(body.accounts)) return null;
  return body.accounts.map(parseAccount).filter((a): a is Account => a !== null);
}

export function parseAssignments(body: AnyObj | null): Assignment[] | null {
  if (!body || !Array.isArray(body.assignments)) return null;
  const out: Assignment[] = [];
  for (const value of body.assignments) {
    if (!value || typeof value !== "object" || Array.isArray(value)) continue;
    const raw = value as AnyObj;
    if (typeof raw.name !== "string" || !raw.name) continue;
    out.push({
      name: raw.name,
      assignedBy: str(raw.assigned_by),
      assignedAt: str(raw.assigned_at),
      removedBy: str(raw.removed_by),
      removedAt: typeof raw.removed_at === "string" && raw.removed_at ? raw.removed_at : null,
    });
  }
  return out;
}

export const accountsUrl = "/api/accounts";
export const accountUrl = (name: string) => "/api/accounts/" + enc(name);
export const accountPasswordUrl = (name: string) => accountUrl(name) + "/password";
export const assignmentsUrl = (f: FindingRef) =>
  "/api/findings/" + enc(f.platform) + "/" + enc(f.handle) + "/" + enc(f.slug) + "/assignments";
export const removeAssignmentUrl = (f: FindingRef, name: string) =>
  assignmentsUrl(f) + "/" + enc(name) + "/remove";

async function getObject(url: string, signal?: AbortSignal): Promise<AnyObj | null> {
  const r = await fetch(url, { signal, credentials: "same-origin" });
  if (r.status === 401) notifyUnauthenticated();
  if (r.status === 404) return null;
  if (r.ok && (r.headers.get("content-type") ?? "").startsWith("text/html")) return null;
  if (!r.ok) throw new Error(r.status + " " + url);
  return (await r.json()) as AnyObj;
}

function messageOf(data: AnyObj): string {
  return typeof data.error === "string" ? data.error : "";
}

function failed(data: AnyObj, status: number, fallback: string): { kind: "failed"; message: string } {
  return { kind: "failed", message: messageOf(data) || fallback };
}

export type PasswordResult =
  | { kind: "ok" }
  | { kind: "missing" }
  | { kind: "failed"; message: string };

export async function changeOwnPassword(currentPassword: string, newPassword: string): Promise<PasswordResult> {
  try {
    const { status, data } = await postJSON("/api/auth/password", {
      current_password: currentPassword,
      new_password: newPassword,
    });
    if (status >= 200 && status < 300) return { kind: "ok" };
    if (status === 404) return { kind: "missing" };
    // 403 keeps the session: a 401 would sign the page out.
    if (status === 403) return { kind: "failed", message: "The current password is wrong, so it was not changed." };
    if (status === 400) return failed(data, status, "The password must be at least 8 characters.");
    return failed(data, status, `Could not change the password (${status}).`);
  } catch {
    return { kind: "failed", message: "Could not reach the server." };
  }
}

export type AccountResult =
  | { kind: "ok"; account: Account }
  | { kind: "failed"; message: string };

export async function loadAccounts(signal?: AbortSignal): Promise<Account[] | null> {
  return parseAccounts(await getObject(accountsUrl, signal));
}

export async function createAccount(name: string, password: string): Promise<AccountResult> {
  try {
    const { status, data } = await postJSON(accountsUrl, { name, password });
    if (status === 200 || status === 201) {
      const account = parseAccount(data.account);
      if (account) return { kind: "ok", account };
      return { kind: "failed", message: "The server's answer was not understood." };
    }
    if (status === 409) return failed(data, status, "That name is taken.");
    if (status === 400) return failed(data, status, "Check the name and password.");
    return failed(data, status, `Could not create the reviewer (${status}).`);
  } catch {
    return { kind: "failed", message: "Could not reach the server." };
  }
}

export async function setAccountDisabled(name: string, disabled: boolean): Promise<AccountResult> {
  try {
    const { status, data } = await postJSON(accountUrl(name), { disabled });
    if (status >= 200 && status < 300) {
      const account = parseAccount(data.account);
      if (account) return { kind: "ok", account };
      return { kind: "failed", message: "The server's answer was not understood." };
    }
    if (status === 400) return failed(data, status, "The admin account cannot be disabled.");
    if (status === 404) return failed(data, status, "That account was not found.");
    return failed(data, status, `Could not update the account (${status}).`);
  } catch {
    return { kind: "failed", message: "Could not reach the server." };
  }
}

export type OkResult = { kind: "ok" } | { kind: "failed"; message: string };

export async function setAccountPassword(name: string, password: string): Promise<OkResult> {
  try {
    const { status, data } = await postJSON(accountPasswordUrl(name), { password });
    if (status >= 200 && status < 300) return { kind: "ok" };
    if (status === 400) return failed(data, status, "Set the admin password under Your password instead.");
    if (status === 404) return failed(data, status, "That account was not found.");
    return failed(data, status, `Could not set the password (${status}).`);
  } catch {
    return { kind: "failed", message: "Could not reach the server." };
  }
}

export async function loadAssignments(f: FindingRef, signal?: AbortSignal): Promise<Assignment[] | null> {
  return parseAssignments(await getObject(assignmentsUrl(f), signal));
}

export type AssignmentResult =
  | { kind: "ok"; assignments: Assignment[] }
  | { kind: "failed"; message: string };

function assignmentAnswer(status: number, data: AnyObj, fallback: string): AssignmentResult {
  if (status >= 200 && status < 300) {
    const assignments = parseAssignments(data);
    if (assignments) return { kind: "ok", assignments };
    return { kind: "failed", message: "The server's answer was not understood." };
  }
  return failed(data, status, fallback);
}

export async function assignReviewer(f: FindingRef, name: string): Promise<AssignmentResult> {
  try {
    const { status, data } = await postJSON(assignmentsUrl(f), { name });
    if (status === 404) return failed(data, status, "That account was not found.");
    if (status === 409) return failed(data, status, "That reviewer is disabled.");
    if (status === 400) return failed(data, status, "The admin account cannot be assigned.");
    return assignmentAnswer(status, data, `Could not assign the reviewer (${status}).`);
  } catch {
    return { kind: "failed", message: "Could not reach the server." };
  }
}

export async function removeAssignment(f: FindingRef, name: string): Promise<AssignmentResult> {
  try {
    const { status, data } = await postJSON(removeAssignmentUrl(f, name));
    if (status === 404) return failed(data, status, "That reviewer is not assigned to this finding.");
    return assignmentAnswer(status, data, `Could not take the finding back (${status}).`);
  } catch {
    return { kind: "failed", message: "Could not reach the server." };
  }
}
