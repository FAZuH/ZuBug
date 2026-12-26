// Machines as /api/machines answers them, and the words the page shows.
import type { AnyObj } from "./api";

const rec = (v: unknown): AnyObj | null =>
  v !== null && typeof v === "object" && !Array.isArray(v) ? (v as AnyObj) : null;
const text = (v: unknown): string => (typeof v === "string" ? v : "");
const strings = (v: unknown): string[] =>
  Array.isArray(v) ? v.filter((item): item is string => typeof item === "string") : [];

export interface Assignment {
  coordinator: boolean;
  orchestrator: boolean;
}

export interface MachineWarning {
  kind: string;
  session: string;
  at: string;
}

export interface Machine {
  name: string;
  healthy: boolean;
  problems: string[];
  last_check_in: string;
  zb_version: string;
  auto_accept: boolean;
  assignment: Assignment;
  warnings: MachineWarning[];
}

export const PROBLEM_WORDS: Record<string, string> = {
  no_check_in: "not checking in",
  version: "wrong zb version",
  workspace: "no workspace",
  model: "no model",
  context_watch: "context watch not loaded",
};

export const WARNING_WORDS: Record<string, string> = {
  woken_without_work: "woken without work",
  gave_up: "gave up",
};

export function problemWords(code: string): string {
  return PROBLEM_WORDS[code] ?? code;
}

export function warningWords(kind: string): string {
  return WARNING_WORDS[kind] ?? kind;
}

export function assignmentWords(assignment: Assignment): string {
  const words: string[] = [];
  if (assignment.coordinator) words.push("coordinator");
  if (assignment.orchestrator) words.push("orchestrator");
  return words.length ? words.join(", ") : "none";
}

function parseAssignment(value: unknown): Assignment {
  const raw = rec(value);
  return {
    coordinator: raw?.coordinator === true,
    orchestrator: raw?.orchestrator === true,
  };
}

function parseWarning(value: unknown): MachineWarning | null {
  const raw = rec(value);
  if (!raw) return null;
  const kind = text(raw.kind);
  if (!kind) return null;
  return { kind, session: text(raw.session), at: text(raw.at) };
}

export function parseMachines(body: unknown): Machine[] | null {
  const raw = rec(body);
  if (!raw || !Array.isArray(raw.machines)) return null;
  const machines: Machine[] = [];
  for (const item of raw.machines) {
    const machine = rec(item);
    if (!machine) continue;
    const name = text(machine.name);
    if (!name) continue;
    machines.push({
      name,
      healthy: machine.healthy === true,
      problems: strings(machine.problems),
      last_check_in: text(machine.last_check_in),
      zb_version: text(machine.zb_version),
      auto_accept: machine.auto_accept === true,
      assignment: parseAssignment(machine.assignment),
      warnings: Array.isArray(machine.warnings)
        ? machine.warnings.map(parseWarning).filter((warning): warning is MachineWarning => warning !== null)
        : [],
    });
  }
  return machines;
}

export function machineNames(machines: Machine[]): string[] {
  return machines.map((machine) => machine.name);
}

export interface AutoAcceptAction {
  next: boolean;
  needsConfirm: boolean;
}

/** Turning it on asks first; turning it off goes at once. */
export function autoAcceptAction(current: boolean): AutoAcceptAction {
  const next = !current;
  return { next, needsConfirm: next };
}
