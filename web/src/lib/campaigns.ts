// Campaigns, budgets and their pure rules: parsing server answers, the budget
// form <-> API round trip, unit conversions and which button each state shows.
import { enc, type AnyObj } from "./api";

const rec = (v: unknown): AnyObj | null =>
  v !== null && typeof v === "object" && !Array.isArray(v) ? (v as AnyObj) : null;
const text = (v: unknown): string => (typeof v === "string" ? v : "");
const strings = (v: unknown): string[] =>
  Array.isArray(v) ? v.filter((item): item is string => typeof item === "string") : [];
const finite = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);
const optionalString = (v: unknown): string | null => (typeof v === "string" && v ? v : null);

// ------- campaign shapes -------

export const CAMPAIGN_STATUSES = ["prepared", "running", "stopped", "ended"] as const;
export type CampaignStatus = (typeof CAMPAIGN_STATUSES)[number];

export const CAMPAIGN_STATUS_LABELS: Record<CampaignStatus, string> = {
  prepared: "Prepared",
  running: "Running",
  stopped: "Stopped",
  ended: "Ended",
};

export interface Campaign {
  id: string;
  status: CampaignStatus;
  programs: string[];
  instruction: string;
  targets: string[];
  coordinator_machine: string | null;
  permission_timeout_minutes: number;
  created_at: string;
  started_at: string | null;
  ended_at: string | null;
}

export const DEFAULT_PERMISSION_TIMEOUT = 30;

function statusOf(v: unknown): CampaignStatus | null {
  return CAMPAIGN_STATUSES.find((status) => status === v) ?? null;
}

export function parseCampaign(value: unknown): Campaign | null {
  const raw = rec(value);
  if (!raw) return null;
  const id = text(raw.id);
  const status = statusOf(raw.status);
  if (!id || !status) return null;
  return {
    id,
    status,
    programs: strings(raw.programs),
    instruction: text(raw.instruction),
    targets: strings(raw.targets),
    coordinator_machine: optionalString(raw.coordinator_machine),
    permission_timeout_minutes: finite(raw.permission_timeout_minutes)
      ? raw.permission_timeout_minutes
      : DEFAULT_PERMISSION_TIMEOUT,
    created_at: text(raw.created_at),
    started_at: optionalString(raw.started_at),
    ended_at: optionalString(raw.ended_at),
  };
}

export function parseCampaigns(body: unknown): Campaign[] | null {
  const list = rec(body)?.campaigns;
  if (!Array.isArray(list)) return null;
  return list.map(parseCampaign).filter((c): c is Campaign => c !== null);
}

/** The running or stopped one first, then the prepared one, then past ones. */
export function orderedCampaigns(campaigns: Campaign[]): Campaign[] {
  const rank = (status: CampaignStatus): number =>
    status === "running" || status === "stopped" ? 0 : status === "prepared" ? 1 : 2;
  return campaigns
    .map((campaign, index) => ({ campaign, index, rank: rank(campaign.status) }))
    .sort((a, b) => a.rank - b.rank || a.index - b.index)
    .map(({ campaign }) => campaign);
}

export function currentCampaign(campaigns: Campaign[]): Campaign | null {
  return campaigns.find((c) => c.status === "running" || c.status === "stopped") ?? null;
}

export function hasPreparedCampaign(campaigns: Campaign[]): boolean {
  return campaigns.some((c) => c.status === "prepared");
}

// ------- budget shapes -------

export const BUDGET_KINDS = ["time_seconds", "tokens", "findings", "subagents"] as const;
export type BudgetKind = (typeof BUDGET_KINDS)[number];

export const BUDGET_NAMES: Record<BudgetKind, string> = {
  time_seconds: "time",
  tokens: "tokens",
  findings: "findings",
  subagents: "subagents",
};

export const BUDGET_MODE_NAMES = ["warn", "soft", "force"] as const;
export type BudgetMode = (typeof BUDGET_MODE_NAMES)[number];

export const MODE_LABELS: Record<BudgetMode, string> = {
  warn: "Warn, then stop",
  soft: "Finish running",
  force: "Stop at once",
};

export const DEFAULT_BUDGET_MODES: Record<"time_seconds" | "tokens" | "findings", BudgetMode> = {
  time_seconds: "warn",
  tokens: "warn",
  findings: "soft",
};

export const BUDGET_SEVERITIES = ["critical", "high", "medium", "low", "info", "unknown"] as const;
export type BudgetSeverity = (typeof BUDGET_SEVERITIES)[number];

export const COUNTS_FROM_VALUES = ["poc_verified", "verified"] as const;
export type CountsFrom = (typeof COUNTS_FROM_VALUES)[number];

export interface TimedBudget {
  limit: number;
  mode: BudgetMode;
}

export interface FindingsBudget {
  limit: number;
  mode: BudgetMode;
  min_severity?: BudgetSeverity;
  min_price_usd?: number;
  counts_from?: CountsFrom;
}

export interface SubagentsBudget {
  limit: number;
}

export interface BudgetScope {
  time_seconds?: TimedBudget;
  tokens?: TimedBudget;
  findings?: FindingsBudget;
  subagents?: SubagentsBudget;
}

export interface WarnGrace {
  percent: number;
  seconds: number;
}

export interface BudgetSettings {
  fleet: BudgetScope;
  machines: Record<string, BudgetScope>;
  warn_grace?: WarnGrace;
}

function modeOf(v: unknown, fallback: BudgetMode): BudgetMode {
  return BUDGET_MODE_NAMES.find((mode) => mode === v) ?? fallback;
}

function severityOf(v: unknown): BudgetSeverity | undefined {
  return BUDGET_SEVERITIES.find((severity) => severity === v);
}

function countsFromOf(v: unknown): CountsFrom | undefined {
  return COUNTS_FROM_VALUES.find((value) => value === v);
}

function parseScope(value: unknown): BudgetScope {
  const raw = rec(value);
  if (!raw) return {};
  const scope: BudgetScope = {};
  const time = rec(raw.time_seconds);
  if (time && finite(time.limit)) {
    scope.time_seconds = { limit: time.limit, mode: modeOf(time.mode, DEFAULT_BUDGET_MODES.time_seconds) };
  }
  const tokens = rec(raw.tokens);
  if (tokens && finite(tokens.limit)) {
    scope.tokens = { limit: tokens.limit, mode: modeOf(tokens.mode, DEFAULT_BUDGET_MODES.tokens) };
  }
  const findings = rec(raw.findings);
  if (findings && finite(findings.limit)) {
    const entry: FindingsBudget = {
      limit: findings.limit,
      mode: modeOf(findings.mode, DEFAULT_BUDGET_MODES.findings),
    };
    const severity = severityOf(findings.min_severity);
    if (severity) entry.min_severity = severity;
    if (finite(findings.min_price_usd)) entry.min_price_usd = findings.min_price_usd;
    const countsFrom = countsFromOf(findings.counts_from);
    if (countsFrom) entry.counts_from = countsFrom;
    scope.findings = entry;
  }
  const subagents = rec(raw.subagents);
  if (subagents && finite(subagents.limit)) {
    scope.subagents = { limit: subagents.limit };
  }
  return scope;
}

export function parseBudgets(body: unknown): BudgetSettings | null {
  const raw = rec(body);
  if (!raw) return null;
  if (!rec(raw.fleet) && !rec(raw.machines) && !rec(raw.warn_grace)) return null;
  const fleet = parseScope(raw.fleet);
  const machines: Record<string, BudgetScope> = {};
  const machineMap = rec(raw.machines);
  if (machineMap) {
    for (const [name, scope] of Object.entries(machineMap)) {
      if (name) machines[name] = parseScope(scope);
    }
  }
  const settings: BudgetSettings = { fleet, machines };
  const grace = rec(raw.warn_grace);
  if (grace && finite(grace.percent) && finite(grace.seconds)) {
    settings.warn_grace = { percent: grace.percent, seconds: grace.seconds };
  }
  return settings;
}

function cloneScope(scope: BudgetScope): BudgetScope {
  return JSON.parse(JSON.stringify(scope)) as BudgetScope;
}

function cloneGrace(grace: WarnGrace): WarnGrace {
  return { percent: grace.percent, seconds: grace.seconds };
}

// ------- campaign detail -------

export interface UsageCount {
  time_seconds?: number;
  tokens?: number;
  findings?: number;
  subagents?: number;
}

export interface CampaignUsage {
  fleet: UsageCount;
  machines: Record<string, UsageCount>;
}

export interface Limit {
  scope: "fleet" | "machine";
  machine?: string;
  budget: BudgetKind;
  limit: number;
  used: number;
  mode?: BudgetMode;
}

export interface Stop {
  scope: "fleet" | "machine";
  machine?: string;
  cause: "admin" | "budget";
  budget?: BudgetKind;
  mode?: BudgetMode;
  since: string;
  interrupt: boolean;
}

export interface Waiting {
  reason: string;
  until: string | null;
}

export interface Grant {
  id: string;
  tool: string;
  target: string;
  created_at: string;
}

export interface CampaignDetail {
  campaign: Campaign;
  usage: CampaignUsage;
  limits: Limit[];
  stops: Stop[];
  waiting: Waiting | null;
  findings: string[];
  grants: Grant[];
}

function usageOf(v: unknown): UsageCount {
  const raw = rec(v);
  if (!raw) return {};
  const out: UsageCount = {};
  for (const kind of BUDGET_KINDS) {
    if (finite(raw[kind])) out[kind] = raw[kind];
  }
  return out;
}

function parseLimit(value: unknown): Limit | null {
  const raw = rec(value);
  if (!raw) return null;
  if (raw.scope !== "fleet" && raw.scope !== "machine") return null;
  const budget = BUDGET_KINDS.find((kind) => kind === raw.budget);
  if (!budget || !finite(raw.limit) || !finite(raw.used)) return null;
  const limit: Limit = { scope: raw.scope, budget, limit: raw.limit, used: raw.used };
  if (raw.scope === "machine") {
    const machine = text(raw.machine);
    if (!machine) return null;
    limit.machine = machine;
  }
  if (raw.mode === "warn" || raw.mode === "soft" || raw.mode === "force") limit.mode = raw.mode;
  return limit;
}

function parseStop(value: unknown): Stop | null {
  const raw = rec(value);
  if (!raw) return null;
  if (raw.scope !== "fleet" && raw.scope !== "machine") return null;
  if (raw.cause !== "admin" && raw.cause !== "budget") return null;
  const stop: Stop = {
    scope: raw.scope,
    cause: raw.cause,
    since: text(raw.since),
    interrupt: raw.interrupt === true,
  };
  if (raw.scope === "machine") {
    const machine = text(raw.machine);
    if (!machine) return null;
    stop.machine = machine;
  }
  const budget = BUDGET_KINDS.find((kind) => kind === raw.budget);
  if (budget) stop.budget = budget;
  if (raw.mode === "warn" || raw.mode === "soft" || raw.mode === "force") stop.mode = raw.mode;
  return stop;
}

function parseWaiting(value: unknown): Waiting | null {
  const raw = rec(value);
  if (!raw) return null;
  const reason = text(raw.reason);
  if (!reason) return null;
  return { reason, until: optionalString(raw.until) };
}

function parseGrant(value: unknown): Grant | null {
  const raw = rec(value);
  if (!raw) return null;
  const id = text(raw.id);
  if (!id) return null;
  return { id, tool: text(raw.tool), target: text(raw.target), created_at: text(raw.created_at) };
}

export function parseCampaignDetail(body: unknown): CampaignDetail | null {
  const raw = rec(body);
  if (!raw) return null;
  const campaign = parseCampaign(raw.campaign);
  if (!campaign) return null;
  const rawUsage = rec(raw.usage);
  const rawMachines = rec(rawUsage?.machines);
  const machines: Record<string, UsageCount> = {};
  if (rawMachines) {
    for (const [name, usage] of Object.entries(rawMachines)) {
      if (name) machines[name] = usageOf(usage);
    }
  }
  return {
    campaign,
    usage: { fleet: usageOf(rawUsage?.fleet), machines },
    limits: Array.isArray(raw.limits)
      ? raw.limits.map(parseLimit).filter((item): item is Limit => item !== null)
      : [],
    stops: Array.isArray(raw.stops)
      ? raw.stops.map(parseStop).filter((item): item is Stop => item !== null)
      : [],
    waiting: parseWaiting(raw.waiting),
    findings: strings(raw.findings),
    grants: Array.isArray(raw.grants)
      ? raw.grants.map(parseGrant).filter((item): item is Grant => item !== null)
      : [],
  };
}

export function findingPath(ref: string): string | null {
  const parts = ref.split("/");
  if (parts.length !== 3 || parts.some((part) => !part)) return null;
  return "/findings/" + parts.map(enc).join("/");
}

// ------- words -------

export function stopScopeWords(stop: Stop): string {
  return stop.scope === "fleet" ? "Fleet" : stop.machine ?? "";
}

export function stopCauseWords(stop: Stop): string {
  if (stop.cause === "admin") return "stopped by you";
  return (stop.budget ? BUDGET_NAMES[stop.budget] : "budget") + " budget";
}

export function formatCount(value: number): string {
  const whole = Math.trunc(value);
  const sign = whole < 0 ? "-" : "";
  return sign + String(Math.abs(whole)).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

export function formatDuration(seconds: number): string {
  const total = Math.max(0, Math.trunc(seconds));
  if (total < 60) return total + " s";
  const minutes = Math.floor(total / 60);
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  if (hours === 0) return rest + " min";
  return hours + " h" + (rest ? " " + rest + " min" : "");
}

export function formatBudgetAmount(kind: BudgetKind, value: number): string {
  if (kind === "time_seconds") return formatDuration(value);
  return formatCount(value);
}

export function budgetUsageLine(kind: BudgetKind, used: number, limit: number): string {
  return formatBudgetAmount(kind, used) + " / " + formatBudgetAmount(kind, limit) + " " + BUDGET_NAMES[kind];
}

// ------- budget form <-> API -------

export type FindingsFilter = "none" | "severity" | "price";

export interface BudgetFieldsDraft {
  timeHours: string;
  timeMode: BudgetMode;
  tokensMillions: string;
  tokensMode: BudgetMode;
  findingsCount: string;
  findingsMode: BudgetMode;
  findingsFilter: FindingsFilter;
  findingsSeverity: BudgetSeverity;
  findingsPrice: string;
  findingsCountsFrom: CountsFrom;
  subagentsCount: string;
}

export interface BudgetScopeDraft extends BudgetFieldsDraft {
  base: BudgetScope | null;
}

export interface MachineBudgetDraft {
  name: string;
  scope: BudgetScopeDraft;
}

export interface BudgetsDraft {
  fleet: BudgetScopeDraft;
  machines: MachineBudgetDraft[];
  gracePercent: string;
  graceMinutes: string;
  graceBase: WarnGrace | null;
}

function trimmedDecimal(n: number, maxDecimals: number): string {
  const fixed = n.toFixed(maxDecimals);
  if (!fixed.includes(".")) return fixed;
  return fixed.replace(/0+$/, "").replace(/\.$/, "") || "0";
}

export function hoursText(seconds: number): string {
  return trimmedDecimal(seconds / 3600, 6);
}

export function millionsText(tokens: number): string {
  return trimmedDecimal(tokens / 1_000_000, 6);
}

export function minutesText(seconds: number): string {
  return trimmedDecimal(seconds / 60, 6);
}

function scopeFieldsOf(scope: BudgetScope | null): BudgetFieldsDraft {
  const findings = scope?.findings;
  const filter: FindingsFilter =
    findings?.min_severity !== undefined ? "severity" : findings?.min_price_usd !== undefined ? "price" : "none";
  return {
    timeHours: scope?.time_seconds ? hoursText(scope.time_seconds.limit) : "",
    timeMode: scope?.time_seconds?.mode ?? DEFAULT_BUDGET_MODES.time_seconds,
    tokensMillions: scope?.tokens ? millionsText(scope.tokens.limit) : "",
    tokensMode: scope?.tokens?.mode ?? DEFAULT_BUDGET_MODES.tokens,
    findingsCount: findings ? String(findings.limit) : "",
    findingsMode: findings?.mode ?? DEFAULT_BUDGET_MODES.findings,
    findingsFilter: filter,
    findingsSeverity: findings?.min_severity ?? "high",
    findingsPrice: findings?.min_price_usd !== undefined ? String(findings.min_price_usd) : "",
    findingsCountsFrom: findings?.counts_from ?? "poc_verified",
    subagentsCount: scope?.subagents ? String(scope.subagents.limit) : "",
  };
}

export function scopeDraftOf(scope: BudgetScope | null): BudgetScopeDraft {
  return { ...scopeFieldsOf(scope), base: scope ? cloneScope(scope) : null };
}

export function budgetsDraftOf(settings: BudgetSettings): BudgetsDraft {
  return {
    fleet: scopeDraftOf(settings.fleet),
    machines: Object.keys(settings.machines).map((name) => ({
      name,
      scope: scopeDraftOf(settings.machines[name]),
    })),
    gracePercent: settings.warn_grace ? String(settings.warn_grace.percent) : "",
    graceMinutes: settings.warn_grace ? minutesText(settings.warn_grace.seconds) : "",
    graceBase: settings.warn_grace ? cloneGrace(settings.warn_grace) : null,
  };
}

export function sameScopeFields(a: BudgetFieldsDraft, b: BudgetFieldsDraft): boolean {
  return (
    a.timeHours === b.timeHours &&
    a.timeMode === b.timeMode &&
    a.tokensMillions === b.tokensMillions &&
    a.tokensMode === b.tokensMode &&
    a.findingsCount === b.findingsCount &&
    a.findingsMode === b.findingsMode &&
    a.findingsFilter === b.findingsFilter &&
    a.findingsSeverity === b.findingsSeverity &&
    a.findingsPrice === b.findingsPrice &&
    a.findingsCountsFrom === b.findingsCountsFrom &&
    a.subagentsCount === b.subagentsCount
  );
}

function positive(textValue: string): number | null {
  const n = Number(textValue);
  return Number.isFinite(n) && n > 0 ? n : null;
}

function buildScope(draft: BudgetScopeDraft, key: string, errors: Record<string, string>): BudgetScope {
  if (draft.base !== null && sameScopeFields(draft, scopeFieldsOf(draft.base))) {
    return cloneScope(draft.base);
  }
  const scope: BudgetScope = {};
  const hours = draft.timeHours.trim();
  if (hours) {
    const n = positive(hours);
    const seconds = n === null ? 0 : Math.round(n * 3600);
    if (n === null || seconds < 1) errors[key + ".time_seconds"] = "Enter hours above zero.";
    else scope.time_seconds = { limit: seconds, mode: draft.timeMode };
  }
  const millions = draft.tokensMillions.trim();
  if (millions) {
    const n = positive(millions);
    const tokens = n === null ? 0 : Math.round(n * 1_000_000);
    if (n === null || tokens < 1) errors[key + ".tokens"] = "Enter millions above zero.";
    else scope.tokens = { limit: tokens, mode: draft.tokensMode };
  }
  const findingsCount = draft.findingsCount.trim();
  if (findingsCount) {
    const n = Number(findingsCount);
    if (!Number.isInteger(n) || n < 1) {
      errors[key + ".findings"] = "Enter a whole count above zero.";
    } else {
      const entry: FindingsBudget = {
        limit: n,
        mode: draft.findingsMode,
        counts_from: draft.findingsCountsFrom,
      };
      if (draft.findingsFilter === "severity") {
        entry.min_severity = draft.findingsSeverity;
      } else if (draft.findingsFilter === "price") {
        const priceText = draft.findingsPrice.trim();
        const price = Number(priceText);
        if (!priceText || !Number.isFinite(price) || price < 0) {
          errors[key + ".findings_price"] = "Enter a price of zero or more.";
        } else {
          entry.min_price_usd = price;
        }
      }
      scope.findings = entry;
    }
  }
  const subagentsCount = draft.subagentsCount.trim();
  if (subagentsCount) {
    const n = Number(subagentsCount);
    if (!Number.isInteger(n) || n < 1) errors[key + ".subagents"] = "Enter a whole count above zero.";
    else scope.subagents = { limit: n };
  }
  return scope;
}

export interface BudgetsDraftResult {
  settings: BudgetSettings | null;
  errors: Record<string, string>;
}

export function parseBudgetsDraft(draft: BudgetsDraft): BudgetsDraftResult {
  const errors: Record<string, string> = {};
  const fleet = buildScope(draft.fleet, "fleet", errors);
  const machines: Record<string, BudgetScope> = {};
  for (const machine of draft.machines) {
    const name = machine.name.trim();
    if (!name) continue;
    const unchanged = machine.scope.base !== null && sameScopeFields(machine.scope, scopeFieldsOf(machine.scope.base));
    const scope = buildScope(machine.scope, "machines." + name, errors);
    if (Object.keys(scope).length > 0 || (machine.scope.base !== null && unchanged)) {
      machines[name] = scope;
    }
  }

  let warnGrace: WarnGrace | undefined;
  const graceUntouched =
    draft.graceBase !== null &&
    draft.gracePercent === String(draft.graceBase.percent) &&
    draft.graceMinutes === minutesText(draft.graceBase.seconds);
  if (graceUntouched && draft.graceBase) {
    warnGrace = cloneGrace(draft.graceBase);
  } else {
    const percentText = draft.gracePercent.trim();
    const minutesTextValue = draft.graceMinutes.trim();
    if (percentText || minutesTextValue) {
      if (!percentText) {
        errors["grace.percent"] = "Enter a percent above zero.";
      } else if (!minutesTextValue) {
        errors["grace.minutes"] = "Enter minutes of zero or more.";
      } else {
        const percent = Number(percentText);
        const minutes = Number(minutesTextValue);
        if (!Number.isFinite(percent) || percent <= 0) {
          errors["grace.percent"] = "Enter a percent above zero.";
        } else if (!Number.isFinite(minutes) || minutes < 0) {
          errors["grace.minutes"] = "Enter minutes of zero or more.";
        } else {
          warnGrace = { percent, seconds: Math.round(minutes * 60) };
        }
      }
    }
  }

  if (Object.keys(errors).length > 0) return { settings: null, errors };
  const settings: BudgetSettings = { fleet, machines };
  if (warnGrace) settings.warn_grace = warnGrace;
  return { settings, errors };
}

export function addMachineToDraft(draft: BudgetsDraft, name: string): BudgetsDraft {
  const trimmed = name.trim();
  if (!trimmed || draft.machines.some((machine) => machine.name === trimmed)) return draft;
  return { ...draft, machines: [...draft.machines, { name: trimmed, scope: scopeDraftOf(null) }] };
}

export function removeMachineFromDraft(draft: BudgetsDraft, name: string): BudgetsDraft {
  return { ...draft, machines: draft.machines.filter((machine) => machine.name !== name) };
}

export function machinesToAdd(draft: BudgetsDraft, known: string[]): string[] {
  const have = new Set(draft.machines.map((machine) => machine.name));
  return [...new Set(known)].filter((name) => name && !have.has(name));
}

// ------- campaign form <-> API -------

export interface CampaignFormDraft {
  programs: string[];
  instruction: string;
  targets: string;
  coordinator: string;
  permissionTimeout: string;
}

export interface CampaignCoreInput {
  instruction: string;
  targets: string[];
  permission_timeout_minutes: number;
}

export interface CampaignFullInput extends CampaignCoreInput {
  programs: string[];
  coordinator_machine: string | null;
}

export function campaignFormOf(campaign: Campaign): CampaignFormDraft {
  return {
    programs: [...campaign.programs],
    instruction: campaign.instruction,
    targets: campaign.targets.join("\n"),
    coordinator: campaign.coordinator_machine ?? "",
    permissionTimeout: String(campaign.permission_timeout_minutes),
  };
}

export function parseTargets(value: string): string[] {
  return value
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
}

export interface CampaignFormResult<T> {
  value: T | null;
  errors: { permissionTimeout?: string };
}

function coreInput(draft: CampaignFormDraft): CampaignFormResult<CampaignCoreInput> {
  const timeout = Number(draft.permissionTimeout.trim());
  if (!Number.isInteger(timeout) || timeout < 1) {
    return { value: null, errors: { permissionTimeout: "Enter whole minutes above zero." } };
  }
  return {
    value: {
      instruction: draft.instruction,
      targets: parseTargets(draft.targets),
      permission_timeout_minutes: timeout,
    },
    errors: {},
  };
}

export function parseCampaignForm(draft: CampaignFormDraft): CampaignFormResult<CampaignFullInput> {
  const core = coreInput(draft);
  if (!core.value) return { value: null, errors: core.errors };
  return {
    value: {
      ...core.value,
      programs: [...new Set(draft.programs.filter(Boolean))],
      coordinator_machine: draft.coordinator.trim() || null,
    },
    errors: {},
  };
}

export function parseCampaignChanges(draft: CampaignFormDraft): CampaignFormResult<CampaignCoreInput> {
  return coreInput(draft);
}

// ------- program and machine choices -------

export interface ProgramOption {
  value: string;
  name: string;
}

export function parseProgramOptions(body: unknown): ProgramOption[] | null {
  const raw = rec(body);
  if (!raw || !Array.isArray(raw.programs)) return null;
  const out: ProgramOption[] = [];
  for (const item of raw.programs) {
    const program = rec(item);
    if (!program) continue;
    const platform = text(program.platform);
    const handle = text(program.handle);
    if (!platform || !handle) continue;
    const value = platform + "/" + handle;
    out.push({ value, name: text(program.name) || value });
  }
  return out;
}

// ------- button state -------

export interface ButtonState {
  visible: boolean;
  disabled: boolean;
}

const shown = (busy: boolean): ButtonState => ({ visible: true, disabled: busy });
const hidden = (): ButtonState => ({ visible: false, disabled: false });

export interface CampaignButtons {
  start: ButtonState;
  stop: ButtonState;
  resume: ButtonState;
  edit: ButtonState;
  discard: ButtonState;
  save: ButtonState;
  canChangeFields: boolean;
  canChangeAssignment: boolean;
}

export function campaignButtons(status: CampaignStatus, busy: boolean): CampaignButtons {
  return {
    start: status === "prepared" ? shown(busy) : hidden(),
    stop: status === "running" ? shown(busy) : hidden(),
    resume: status === "stopped" ? shown(busy) : hidden(),
    edit: status === "prepared" ? shown(busy) : hidden(),
    discard: status === "prepared" ? shown(busy) : hidden(),
    save: status === "ended" ? hidden() : shown(busy),
    canChangeFields: status !== "ended",
    canChangeAssignment: status === "prepared",
  };
}

export function newCampaignButton(hasPrepared: boolean, busy: boolean): ButtonState {
  return hasPrepared ? hidden() : shown(busy);
}
