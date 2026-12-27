// Calls for campaigns, budgets and machines. Every answer is read into the
// shaped model in ./campaigns or ./machines; a refusal keeps the server's error.
import { enc, isAbortError, notifyUnauthenticated, type AnyObj } from "./api";
import {
  parseBudgets,
  parseCampaign,
  parseCampaignDetail,
  parseCampaignPage,
  parseProgramOptions,
  type BudgetSettings,
  type Campaign,
  type CampaignCoreInput,
  type CampaignDetail,
  type CampaignFullInput,
  type ProgramOption,
} from "./campaigns";
import { parseMachines, type Machine, type ModelRef } from "./machines";

export const campaignsUrl = "/api/campaigns";
export const campaignUrl = (id: string) => "/api/campaigns/" + enc(id);
export const budgetsUrl = "/api/budgets";
export const machinesUrl = "/api/machines";
export const machineUrl = (name: string) => "/api/machines/" + enc(name);

const UNREACHABLE = "Could not reach the server.";
const NOT_UNDERSTOOD = "The server's answer was not understood.";

async function request(path: string, init: RequestInit): Promise<{ status: number; data: AnyObj }> {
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

const errorOf = (data: AnyObj, fallback: string): string =>
  typeof data.error === "string" && data.error ? data.error : fallback;

/** A read: throws the server's error, or says the answer is not the model. */
export async function load<T>(
  path: string,
  signal: AbortSignal | undefined,
  what: string,
  parse: (body: unknown) => T | null,
): Promise<T> {
  const { status, data } = await request(path, { signal }).catch((e) => {
    throw isAbortError(e) ? e : new Error(UNREACHABLE);
  });
  if (status < 200 || status >= 300) throw new Error(errorOf(data, `Could not load ${what} (${status}).`));
  const parsed = parse(data);
  if (parsed === null) throw new Error(NOT_UNDERSTOOD);
  return parsed;
}

const LIST_PAGE = 500;

export interface PagedPage<T> {
  items: T[];
  count: number;
  total: number | null;
}

export async function loadPaged<T>(
  baseUrl: string,
  signal: AbortSignal | undefined,
  what: string,
  parse: (body: unknown) => PagedPage<T> | null,
  keyOf: (item: T) => string,
): Promise<{ items: T[]; total: number }> {
  const out: T[] = [];
  const seen = new Set<string>();
  const separator = baseUrl.includes("?") ? "&" : "?";
  let offset = 0;
  let total: number | null = null;
  for (;;) {
    const page = await load(
      baseUrl + separator + "limit=" + LIST_PAGE + "&offset=" + offset,
      signal,
      what,
      parse,
    );
    total = page.total;
    const fresh = page.items.filter((item) => !seen.has(keyOf(item)));
    for (const item of page.items) {
      const key = keyOf(item);
      if (!seen.has(key)) {
        seen.add(key);
        out.push(item);
      }
    }
    const count = page.count > 0 ? page.count : page.items.length;
    if (page.total === null || out.length >= page.total) break;
    if (count <= 0 || fresh.length === 0) break;
    offset += count;
    if (offset >= page.total) break;
  }
  return { items: out, total: total ?? out.length };
}

export async function loadCampaigns(signal?: AbortSignal): Promise<Campaign[]> {
  const page = await loadPaged(
    campaignsUrl,
    signal,
    "campaigns",
    (body) => {
      const parsed = parseCampaignPage(body);
      return parsed ? { items: parsed.campaigns, count: parsed.count, total: parsed.total } : null;
    },
    (campaign) => campaign.id,
  );
  return page.items;
}
export const loadCampaignDetail = (id: string, signal?: AbortSignal): Promise<CampaignDetail> =>
  load(campaignUrl(id), signal, "the campaign", parseCampaignDetail);
export const loadBudgets = (signal?: AbortSignal): Promise<BudgetSettings> =>
  load(budgetsUrl, signal, "budgets", parseBudgets);
export const loadMachines = (signal?: AbortSignal): Promise<Machine[]> =>
  load(machinesUrl, signal, "machines", parseMachines);
export const loadProgramOptions = (signal?: AbortSignal): Promise<ProgramOption[]> =>
  load("/api/programs", signal, "programs", parseProgramOptions);

export type ActionResult<T = object> = ({ kind: "ok" } & T) | { kind: "failed"; message: string };

const failed = (message: string) => ({ kind: "failed" as const, message });

export async function send(
  method: "POST" | "DELETE",
  path: string,
  body: unknown,
  fallback: string,
): Promise<ActionResult<{ data: AnyObj }>> {
  try {
    const { status, data } = await request(path, {
      method,
      headers: body === undefined ? undefined : { "Content-Type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    if (status >= 200 && status < 300) return { kind: "ok", data };
    return failed(errorOf(data, fallback));
  } catch {
    return failed(UNREACHABLE);
  }
}

export async function createCampaign(input: CampaignFullInput): Promise<ActionResult<{ id: string }>> {
  const result = await send("POST", campaignsUrl, input, "Could not create the campaign.");
  if (result.kind === "failed") return result;
  const campaign = parseCampaign(result.data);
  return campaign ? { kind: "ok", id: campaign.id } : failed(NOT_UNDERSTOOD);
}

export async function updateCampaign(
  id: string,
  input: CampaignFullInput | CampaignCoreInput,
): Promise<ActionResult<{ campaign: Campaign | null }>> {
  const result = await send("POST", campaignUrl(id), input, "Could not save the campaign.");
  if (result.kind === "failed") return result;
  return { kind: "ok", campaign: parseCampaign(result.data) };
}

export const discardCampaign = (id: string) =>
  send("DELETE", campaignUrl(id), undefined, "Could not discard the campaign.");
export const startCampaign = (id: string) =>
  send("POST", campaignUrl(id) + "/start", undefined, "Could not start the campaign.");
export const stopCampaign = (id: string) =>
  send("POST", campaignUrl(id) + "/stop", { mode: "force" }, "Could not stop the campaign.");
export const resumeCampaign = (id: string) =>
  send("POST", campaignUrl(id) + "/resume", undefined, "Could not resume the campaign.");
export const revokeGrant = (campaign: string, grant: string) =>
  send("POST", campaignUrl(campaign) + "/grants/" + enc(grant) + "/revoke", undefined, "Could not revoke the grant.");

export async function saveBudgets(
  settings: BudgetSettings,
): Promise<ActionResult<{ settings: BudgetSettings }>> {
  const result = await send("POST", budgetsUrl, settings, "Could not save the budgets.");
  if (result.kind === "failed") return result;
  const saved = parseBudgets(result.data);
  return saved ? { kind: "ok", settings: saved } : failed(NOT_UNDERSTOOD);
}

export const setAutoAccept = (name: string, autoAccept: boolean) =>
  send("POST", machineUrl(name), { auto_accept: autoAccept }, "Could not change auto accept.");
export const setExcluded = (name: string, excluded: boolean) =>
  send("POST", machineUrl(name), { excluded }, "Could not change excluded.");
export const setMachineModel = (name: string, model: ModelRef | null) =>
  send("POST", machineUrl(name), { model }, "Could not change the model.");
export const resumeMachine = (name: string) =>
  send("POST", machineUrl(name), { resume: true }, "Could not resume the machine.");
