// Campaigns, budgets and their pure rules: parsing server answers, the budget
// form <-> API round trip, unit conversions and which button each state shows.
import { enc, type AnyObj } from "./api";

export const rec = (v: unknown): AnyObj | null =>
  v !== null && typeof v === "object" && !Array.isArray(v) ? (v as AnyObj) : null;
export const text = (v: unknown): string => (typeof v === "string" ? v : "");
export const strings = (v: unknown): string[] =>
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

export function parseCampaignPage(body: unknown): { campaigns: Campaign[]; count: number; total: number | null } | null {
  const raw = rec(body);
  if (!raw || !Array.isArray(raw.campaigns)) return null;
  const campaigns = raw.campaigns.map(parseCampaign).filter((c): c is Campaign => c !== null);
  return {
    campaigns,
    count: typeof raw.count === "number" && Number.isFinite(raw.count) ? raw.count : campaigns.length,
    total: typeof raw.total === "number" && Number.isFinite(raw.total) ? raw.total : null,
  };
}

export function parseCampaigns(body: unknown): Campaign[] | null {
  return parseCampaignPage(body)?.campaigns ?? null;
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

// The choices offered. The server knows more (any finding state, "none",
// "unknown"), so a loaded value outside them is kept and shown, never dropped.
export const BUDGET_SEVERITIES = ["critical", "high", "medium", "low", "informational"];
export const COUNTS_FROM_VALUES = ["poc_verified", "verified"];

export function withCurrent(options: string[], current: string): string[] {
  return !current || options.includes(current) ? options : [...options, current];
}

export interface TimedBudget {
  limit: number;
  mode: BudgetMode;
}

export interface FindingsBudget {
  limit: number;
  mode: BudgetMode;
  min_severity?: string;
  min_price_usd?: number;
  counts_from?: string;
}

export interface SubagentsBudget {
  limit: number;
}

export interface FleetBudgetScope {
  time_seconds?: TimedBudget;
  tokens?: TimedBudget;
  findings?: FindingsBudget;
}

export interface MachineBudgetScope extends FleetBudgetScope {
  subagents?: SubagentsBudget;
}

export interface WarnGrace {
  percent: number;
  seconds: number;
}

export interface BudgetSettings {
  fleet: FleetBudgetScope;
  machines: Record<string, MachineBudgetScope>;
  warn_grace?: WarnGrace;
}

function modeOf(v: unknown, fallback: BudgetMode): BudgetMode {
  return BUDGET_MODE_NAMES.find((mode) => mode === v) ?? fallback;
}

function parseScope(value: unknown, withSubagents: boolean): MachineBudgetScope {
  const raw = rec(value);
  if (!raw) return {};
  const scope: MachineBudgetScope = {};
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
    if (text(findings.min_severity)) entry.min_severity = text(findings.min_severity);
    if (finite(findings.min_price_usd)) entry.min_price_usd = findings.min_price_usd;
    if (text(findings.counts_from)) entry.counts_from = text(findings.counts_from);
    scope.findings = entry;
  }
  if (withSubagents) {
    const subagents = rec(raw.subagents);
    if (subagents && finite(subagents.limit)) {
      scope.subagents = { limit: subagents.limit };
    }
  }
  return scope;
}

export function parseBudgets(body: unknown): BudgetSettings | null {
  const raw = rec(body);
  if (!raw) return null;
  if (!rec(raw.fleet) && !rec(raw.machines) && !rec(raw.warn_grace)) return null;
  const fleet = parseScope(raw.fleet, false);
  const machineMap = rec(raw.machines);
  const machines: Record<string, MachineBudgetScope> = Object.fromEntries(
    machineMap
      ? Object.entries(machineMap)
          .filter(([name]) => name)
          .map(([name, scope]) => [name, parseScope(scope, true)])
      : [],
  );
  const settings: BudgetSettings = { fleet, machines };
  const grace = rec(raw.warn_grace);
  if (grace && finite(grace.percent) && finite(grace.seconds)) {
    settings.warn_grace = { percent: grace.percent, seconds: grace.seconds };
  }
  return settings;
}

// ------- campaign detail -------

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

export interface Grant {
  id: string;
  tool: string;
  target: string;
  created_at: string;
}

export interface Usage {
  time_seconds: number;
  tokens: number;
  findings: number;
  subagents?: number;
}

export interface CampaignUsage {
  fleet: Usage;
  machines: Record<string, Usage>;
}

export interface CampaignDetail {
  campaign: Campaign;
  usage: CampaignUsage;
  limits: Limit[];
  stops: Stop[];
  findings: string[];
  grants: Grant[];
}

function parseUsage(value: unknown, withSubagents: boolean): Usage | null {
  const raw = rec(value);
  if (!raw) return null;
  const usage: Usage = {
    time_seconds: finite(raw.time_seconds) ? raw.time_seconds : 0,
    tokens: finite(raw.tokens) ? raw.tokens : 0,
    findings: finite(raw.findings) ? raw.findings : 0,
  };
  if (withSubagents) usage.subagents = finite(raw.subagents) ? raw.subagents : 0;
  return usage;
}

function parseCampaignUsage(value: unknown): CampaignUsage {
  const raw = rec(value);
  const fleet = parseUsage(raw?.fleet, false) ?? { time_seconds: 0, tokens: 0, findings: 0 };
  const machineMap = rec(raw?.machines);
  const machines: Record<string, Usage> = {};
  if (machineMap) {
    for (const [name, entry] of Object.entries(machineMap)) {
      if (!name) continue;
      const usage = parseUsage(entry, true);
      if (usage) machines[name] = usage;
    }
  }
  return { fleet, machines };
}

function parseLimit(value: unknown): Limit | null {
  const raw = rec(value);
  if (!raw) return null;
  if (raw.scope !== "fleet" && raw.scope !== "machine") return null;
  const budget = BUDGET_KINDS.find((kind) => kind === raw.budget);
  if (!budget || !finite(raw.limit) || !finite(raw.used)) return null;
  if (raw.scope === "fleet" && budget === "subagents") return null;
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
  return {
    campaign,
    usage: parseCampaignUsage(raw.usage),
    limits: Array.isArray(raw.limits)
      ? raw.limits.map(parseLimit).filter((item): item is Limit => item !== null)
      : [],
    stops: Array.isArray(raw.stops)
      ? raw.stops.map(parseStop).filter((item): item is Stop => item !== null)
      : [],
    findings: strings(raw.findings),
    grants: Array.isArray(raw.grants)
      ? raw.grants.map(parseGrant).filter((item): item is Grant => item !== null)
      : [],
  };
}

export function findingPath(ref: string): string | null {
  const parts = ref.split("/");
  if (parts.length !== 3 || parts.some((part) => !part || part === "." || part === "..")) return null;
  return "/findings/" + parts.map(enc).join("/");
}

// ------- words -------

export function scopeName(entry: { scope: "fleet" | "machine"; machine?: string }): string {
  return entry.scope === "fleet" ? "Fleet" : entry.machine ?? "";
}

export function stopWords(stop: Stop): string {
  const machine = stop.scope === "machine" ? scopeName(stop) : "";
  if (stop.cause === "admin") return (machine ? machine + " " : "") + "stopped by you";
  return (machine ? machine + ": " : "") + (stop.budget ? BUDGET_NAMES[stop.budget] + " " : "") + "budget reached";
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

/** Cut, never rounded up: a used amount must not read as the limit too early. */
function formatTokens(value: number): string {
  if (value >= 1_000_000) return Math.floor(value / 10_000) / 100 + "M";
  if (value >= 1_000) return Math.floor(value / 100) / 10 + "k";
  return String(value);
}

export function formatBudgetAmount(kind: BudgetKind, value: number): string {
  if (kind === "time_seconds") return formatDuration(value);
  return kind === "tokens" ? formatTokens(value) : formatCount(value);
}

export function usageText(limit: Limit): string {
  return formatBudgetAmount(limit.budget, limit.used) + " / " + formatBudgetAmount(limit.budget, limit.limit);
}

export interface LimitScopeGroup {
  key: string;
  scope: string;
  limits: Limit[];
}

export function limitsByScope(limits: Limit[]): LimitScopeGroup[] {
  const groups = new Map<string, LimitScopeGroup>();
  for (const limit of limits) {
    const key = limit.scope === "fleet" ? "fleet" : "machine:" + (limit.machine ?? "");
    const group = groups.get(key) ?? { key, scope: scopeName(limit), limits: [] };
    group.limits.push(limit);
    groups.set(key, group);
  }
  return [...groups.values()];
}

export interface BudgetEntry {
  budget: BudgetKind;
  used: number;
  limit?: Limit;
}

export interface BudgetScopeGroup {
  key: string;
  scope: string;
  entries: BudgetEntry[];
}

const FLEET_BUDGETS: BudgetKind[] = ["time_seconds", "tokens", "findings"];
const MACHINE_BUDGETS: BudgetKind[] = ["time_seconds", "tokens", "findings", "subagents"];

function usageValue(usage: Usage, budget: BudgetKind): number {
  if (budget === "time_seconds") return usage.time_seconds;
  if (budget === "tokens") return usage.tokens;
  if (budget === "findings") return usage.findings;
  return usage.subagents ?? 0;
}

/** Limits keep their used / limit, and usage fills the budgets without one. */
export function budgetGroups(limits: Limit[], usage?: CampaignUsage): BudgetScopeGroup[] {
  const groups = new Map<string, BudgetScopeGroup>();
  const add = (key: string, scope: string, entry: BudgetEntry) => {
    const group = groups.get(key) ?? { key, scope, entries: [] };
    group.entries.push(entry);
    groups.set(key, group);
  };
  for (const limit of limits) {
    const key = limit.scope === "fleet" ? "fleet" : "machine:" + (limit.machine ?? "");
    add(key, scopeName(limit), { budget: limit.budget, used: limit.used, limit });
  }
  if (usage) {
    const limited = new Set(
      limits.map(
        (limit) => (limit.scope === "fleet" ? "fleet" : "machine:" + (limit.machine ?? "")) + ":" + limit.budget,
      ),
    );
    const addUsage = (key: string, scope: string, source: Usage, budgets: BudgetKind[]) => {
      for (const budget of budgets) {
        const used = usageValue(source, budget);
        if (used <= 0 || limited.has(key + ":" + budget)) continue;
        add(key, scope, { budget, used });
      }
    };
    addUsage("fleet", "Fleet", usage.fleet, FLEET_BUDGETS);
    for (const machine of Object.keys(usage.machines).sort()) {
      addUsage("machine:" + machine, machine, usage.machines[machine], MACHINE_BUDGETS);
    }
  }
  return [...groups.values()]
    .sort((a, b) => {
      if (a.key === "fleet") return -1;
      if (b.key === "fleet") return 1;
      return a.key < b.key ? -1 : a.key > b.key ? 1 : 0;
    })
    .map((group) => {
      const order = group.key === "fleet" ? FLEET_BUDGETS : MACHINE_BUDGETS;
      return { ...group, entries: [...group.entries].sort((a, b) => order.indexOf(a.budget) - order.indexOf(b.budget)) };
    });
}

// ------- budget form <-> API -------

export type FindingsFilter = "none" | "severity" | "price";

export interface BudgetScopeDraft {
  timeHours: string;
  timeMode: BudgetMode;
  tokensMillions: string;
  tokensMode: BudgetMode;
  findingsCount: string;
  findingsMode: BudgetMode;
  findingsFilter: FindingsFilter;
  findingsSeverity: string;
  findingsPrice: string;
  /** Empty: the server's default, and nothing is sent. */
  findingsCountsFrom: string;
  subagentsCount: string;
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
}

// Six decimals are exact: each converts back to the same seconds and tokens.
function trimmedDecimal(n: number): string {
  return n.toFixed(6).replace(/\.?0+$/, "");
}

export function scopeDraftOf(scope: FleetBudgetScope | MachineBudgetScope): BudgetScopeDraft {
  const findings = scope.findings;
  const subagents = "subagents" in scope ? scope.subagents : undefined;
  return {
    timeHours: scope.time_seconds ? trimmedDecimal(scope.time_seconds.limit / 3600) : "",
    timeMode: scope.time_seconds?.mode ?? DEFAULT_BUDGET_MODES.time_seconds,
    tokensMillions: scope.tokens ? trimmedDecimal(scope.tokens.limit / 1_000_000) : "",
    tokensMode: scope.tokens?.mode ?? DEFAULT_BUDGET_MODES.tokens,
    findingsCount: findings ? String(findings.limit) : "",
    findingsMode: findings?.mode ?? DEFAULT_BUDGET_MODES.findings,
    findingsFilter:
      findings?.min_severity !== undefined ? "severity" : findings?.min_price_usd !== undefined ? "price" : "none",
    findingsSeverity: findings?.min_severity ?? "high",
    findingsPrice: findings?.min_price_usd !== undefined ? String(findings.min_price_usd) : "",
    findingsCountsFrom: findings?.counts_from ?? "",
    subagentsCount: subagents ? String(subagents.limit) : "",
  };
}

export function budgetsDraftOf(settings: BudgetSettings): BudgetsDraft {
  return {
    fleet: scopeDraftOf(settings.fleet),
    machines: Object.entries(settings.machines).map(([name, scope]) => ({ name, scope: scopeDraftOf(scope) })),
    gracePercent: settings.warn_grace ? String(settings.warn_grace.percent) : "",
    graceMinutes: settings.warn_grace ? trimmedDecimal(settings.warn_grace.seconds / 60) : "",
  };
}

function wholeAboveZero(value: string): number | null {
  const n = Number(value);
  return Number.isSafeInteger(n) && n >= 1 ? n : null;
}

/** A decimal in the form's unit as a whole number of the server's unit. */
function scaled(value: string, factor: number): number | null {
  const n = Math.round(Number(value) * factor);
  return Number.isSafeInteger(n) && n >= 1 ? n : null;
}

function buildScope(
  draft: BudgetScopeDraft,
  key: string,
  errors: Map<string, string>,
  withSubagents: boolean,
): MachineBudgetScope {
  const scope: MachineBudgetScope = {};
  if (draft.timeHours.trim()) {
    const limit = scaled(draft.timeHours, 3600);
    if (limit === null) errors.set(key + ".time_seconds", "Enter hours above zero.");
    else scope.time_seconds = { limit, mode: draft.timeMode };
  }
  if (draft.tokensMillions.trim()) {
    const limit = scaled(draft.tokensMillions, 1_000_000);
    if (limit === null) errors.set(key + ".tokens", "Enter millions above zero.");
    else scope.tokens = { limit, mode: draft.tokensMode };
  }
  if (draft.findingsCount.trim()) {
    const limit = wholeAboveZero(draft.findingsCount);
    if (limit === null) errors.set(key + ".findings", "Enter a whole count above zero.");
    else {
      const entry: FindingsBudget = { limit, mode: draft.findingsMode };
      if (draft.findingsCountsFrom) entry.counts_from = draft.findingsCountsFrom;
      if (draft.findingsFilter === "severity") entry.min_severity = draft.findingsSeverity;
      if (draft.findingsFilter === "price") {
        const price = Number(draft.findingsPrice);
        if (!draft.findingsPrice.trim() || !Number.isFinite(price) || price < 0) {
          errors.set(key + ".findings_price", "Enter a price of zero or more.");
        } else entry.min_price_usd = price;
      }
      scope.findings = entry;
    }
  }
  if (withSubagents && draft.subagentsCount.trim()) {
    const limit = wholeAboveZero(draft.subagentsCount);
    if (limit === null) errors.set(key + ".subagents", "Enter a whole count above zero.");
    else scope.subagents = { limit };
  }
  return scope;
}

export interface BudgetsDraftResult {
  settings: BudgetSettings | null;
  errors: Map<string, string>;
}

export function parseBudgetsDraft(draft: BudgetsDraft): BudgetsDraftResult {
  const errors = new Map<string, string>();
  const fleet = buildScope(draft.fleet, "fleet", errors, false);
  // Every row is sent, also an empty one: only Remove takes a machine out.
  const machines = Object.fromEntries(
    draft.machines.map(({ name, scope }) => [name, buildScope(scope, "machines." + name, errors, true)]),
  );
  const settings: BudgetSettings = { fleet, machines };

  if (draft.gracePercent.trim() || draft.graceMinutes.trim()) {
    const percent = Number(draft.gracePercent);
    const seconds = Math.round(Number(draft.graceMinutes) * 60);
    // The server takes a whole percent from 100.
    if (!Number.isSafeInteger(percent) || percent < 100) errors.set("grace.percent", "Enter a whole percent, 100 or more.");
    if (!draft.graceMinutes.trim() || !Number.isSafeInteger(seconds) || seconds < 0) {
      errors.set("grace.minutes", "Enter minutes of zero or more.");
    }
    settings.warn_grace = { percent, seconds };
  }

  return errors.size > 0 ? { settings: null, errors } : { settings, errors };
}

export function addMachineToDraft(draft: BudgetsDraft, name: string): BudgetsDraft {
  if (!name || draft.machines.some((machine) => machine.name === name)) return draft;
  return { ...draft, machines: [...draft.machines, { name, scope: scopeDraftOf({}) }] };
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

/** The fields of `next` that differ from the server's: all an open form holds. */
export function editedFields(next: CampaignFormDraft, server: CampaignFormDraft): Partial<CampaignFormDraft> {
  return Object.fromEntries(
    Object.entries(next).filter(
      ([key, value]) => JSON.stringify(value) !== JSON.stringify(server[key as keyof CampaignFormDraft]),
    ),
  );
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

export function parseCampaignChanges(draft: CampaignFormDraft): CampaignFormResult<CampaignCoreInput> {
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
  const core = parseCampaignChanges(draft);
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

export interface CampaignButtons {
  start: boolean;
  /** Start is shown but cannot work: another campaign is running. */
  startBlocked: boolean;
  stop: boolean;
  resume: boolean;
  discard: boolean;
}

export function campaignButtons(status: CampaignStatus, anotherRunning = false): CampaignButtons {
  return {
    start: status === "prepared",
    startBlocked: anotherRunning,
    stop: status === "running",
    resume: status === "stopped",
    discard: status === "prepared",
  };
}
