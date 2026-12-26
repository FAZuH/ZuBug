// Calls for campaigns, budgets and machines. Every answer is read into the
// shaped model in ./campaigns or ./machines; a refusal keeps the server's error.
import { enc, notifyUnauthenticated, type AnyObj } from "./api";
import {
  parseBudgets,
  parseCampaign,
  parseCampaignDetail,
  parseCampaigns,
  parseProgramOptions,
  type BudgetSettings,
  type Campaign,
  type CampaignDetail,
  type CampaignFullInput,
  type CampaignCoreInput,
  type ProgramOption,
} from "./campaigns";
import { parseMachines, type Machine } from "./machines";

export const campaignsUrl = "/api/campaigns";
export const campaignUrl = (id: string) => "/api/campaigns/" + enc(id);
export const budgetsUrl = "/api/budgets";
export const machinesUrl = "/api/machines";
export const machineUrl = (name: string) => "/api/machines/" + enc(name);

function messageOf(data: AnyObj): string {
  if (typeof data.error === "string" && data.error) return data.error;
  const nested = data.error;
  if (nested && typeof nested === "object" && !Array.isArray(nested)) {
    const message = (nested as AnyObj).message;
    if (typeof message === "string" && message) return message;
  }
  return "";
}

function failed(data: AnyObj, status: number, fallback: string): { kind: "failed"; message: string } {
  return { kind: "failed", message: messageOf(data) || fallback };
}

async function request(path: string, init: RequestInit = {}): Promise<{ status: number; data: AnyObj }> {
  const r = await fetch(path, { credentials: "same-origin", ...init });
  if (r.status === 401) notifyUnauthenticated();
  let data: AnyObj = {};
  try {
    data = (await r.json()) as AnyObj;
  } catch {
    // Empty or non-JSON body.
  }
  return { status: r.status, data };
}

class LoadError extends Error {}

function loadFailure(status: number, data: AnyObj, what: string): Error {
  return new LoadError(messageOf(data) || `Could not load ${what} (${status}).`);
}

async function get<T>(
  path: string,
  signal: AbortSignal | undefined,
  what: string,
  parse: (body: unknown) => T | null,
): Promise<T> {
  let status: number;
  let data: AnyObj;
  try {
    ({ status, data } = await request(path, { signal }));
  } catch (e) {
    if ((e as { name?: string } | null)?.name === "AbortError") throw e;
    throw new LoadError("Could not reach the server.");
  }
  if (status < 200 || status >= 300) throw loadFailure(status, data, what);
  const parsed = parse(data);
  if (parsed === null) throw new LoadError("The server's answer was not understood.");
  return parsed;
}

export function loadCampaigns(signal?: AbortSignal): Promise<Campaign[]> {
  return get(campaignsUrl, signal, "campaigns", parseCampaigns);
}

export function loadCampaignDetail(id: string, signal?: AbortSignal): Promise<CampaignDetail> {
  return get(campaignUrl(id), signal, "the campaign", parseCampaignDetail);
}

export function loadBudgets(signal?: AbortSignal): Promise<BudgetSettings> {
  return get(budgetsUrl, signal, "budgets", parseBudgets);
}

export function loadMachines(signal?: AbortSignal): Promise<Machine[]> {
  return get(machinesUrl, signal, "machines", parseMachines);
}

export function loadProgramOptions(signal?: AbortSignal): Promise<ProgramOption[]> {
  return get("/api/programs", signal, "programs", parseProgramOptions);
}

async function send(
  path: string,
  init: RequestInit,
  fallback: string,
): Promise<{ kind: "ok"; data: AnyObj } | { kind: "failed"; message: string }> {
  try {
    const { status, data } = await request(path, init);
    if (status >= 200 && status < 300) return { kind: "ok", data };
    return failed(data, status, fallback);
  } catch {
    return { kind: "failed", message: "Could not reach the server." };
  }
}

function jsonBody(method: string, body?: unknown): RequestInit {
  return {
    method,
    headers: body === undefined ? undefined : { "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  };
}

export type CampaignCreateResult =
  | { kind: "ok"; id: string }
  | { kind: "failed"; message: string };

export async function createCampaign(input: CampaignFullInput): Promise<CampaignCreateResult> {
  const result = await send(campaignsUrl, jsonBody("POST", input), "Could not create the campaign.");
  if (result.kind === "failed") return result;
  const campaign = parseCampaign(result.data.campaign ?? result.data);
  const id = campaign?.id ?? (typeof result.data.id === "string" ? result.data.id : "");
  if (!id) return { kind: "failed", message: "The server's answer was not understood." };
  return { kind: "ok", id };
}

export type CampaignUpdateResult =
  | { kind: "ok"; campaign: Campaign | null }
  | { kind: "failed"; message: string };

export async function updateCampaign(
  id: string,
  input: CampaignFullInput | CampaignCoreInput,
): Promise<CampaignUpdateResult> {
  const result = await send(campaignUrl(id), jsonBody("POST", input), "Could not save the campaign.");
  if (result.kind === "failed") return result;
  return { kind: "ok", campaign: parseCampaign(result.data.campaign ?? result.data) };
}

export type ActionResults =
  | { kind: "ok" }
  | { kind: "failed"; message: string };

export async function discardCampaign(id: string): Promise<ActionResults> {
  const result = await send(campaignUrl(id), jsonBody("DELETE"), "Could not discard the campaign.");
  return result.kind === "ok" ? { kind: "ok" } : result;
}

export async function startCampaign(id: string): Promise<ActionResults> {
  const result = await send(campaignUrl(id) + "/start", jsonBody("POST"), "Could not start the campaign.");
  return result.kind === "ok" ? { kind: "ok" } : result;
}

export async function stopCampaign(id: string): Promise<ActionResults> {
  const result = await send(campaignUrl(id) + "/stop", jsonBody("POST", { mode: "force" }), "Could not stop the campaign.");
  return result.kind === "ok" ? { kind: "ok" } : result;
}

export async function resumeCampaign(id: string): Promise<ActionResults> {
  const result = await send(campaignUrl(id) + "/resume", jsonBody("POST"), "Could not resume the campaign.");
  return result.kind === "ok" ? { kind: "ok" } : result;
}

export async function revokeGrant(campaign: string, grant: string): Promise<ActionResults> {
  const result = await send(
    campaignUrl(campaign) + "/grants/" + enc(grant) + "/revoke",
    jsonBody("POST"),
    "Could not revoke the grant.",
  );
  return result.kind === "ok" ? { kind: "ok" } : result;
}

export type BudgetSaveResult =
  | { kind: "ok"; settings: BudgetSettings | null }
  | { kind: "failed"; message: string };

export async function saveBudgets(settings: BudgetSettings): Promise<BudgetSaveResult> {
  const result = await send(budgetsUrl, jsonBody("POST", settings), "Could not save the budgets.");
  if (result.kind === "failed") return result;
  return { kind: "ok", settings: parseBudgets(result.data) };
}

export async function setAutoAccept(name: string, autoAccept: boolean): Promise<ActionResults> {
  const result = await send(
    machineUrl(name),
    jsonBody("POST", { auto_accept: autoAccept }),
    "Could not change auto accept.",
  );
  return result.kind === "ok" ? { kind: "ok" } : result;
}
