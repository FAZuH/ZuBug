// Machines as /api/machines answers them, and the words the page shows.
import { rec, strings, text } from "./campaigns";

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
  excluded: boolean;
  assignment: Assignment;
  warnings: MachineWarning[];
  subagent_cap: number | null;
  work_blocked: string | null;
}

export const PROBLEM_WORDS: ReadonlyMap<string, string> = new Map([
  ["no_check_in", "not checking in"],
  ["version", "wrong zb version"],
  ["workspace", "no workspace"],
  ["model", "no model"],
  ["context_watch", "context watch not loaded"],
]);

export const WARNING_WORDS: ReadonlyMap<string, string> = new Map([
  ["woken_without_work", "woken without work"],
  ["gave_up", "gave up"],
]);

export function problemWords(code: string): string {
  return PROBLEM_WORDS.get(code) ?? code;
}

export function warningWords(kind: string): string {
  return WARNING_WORDS.get(kind) ?? kind;
}

export function assignmentWords(assignment: Assignment): string {
  const words: string[] = [];
  if (assignment.coordinator) words.push("coordinator");
  if (assignment.orchestrator) words.push("foreman");
  return words.join(", ");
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
      excluded: machine.excluded === true,
      assignment: parseAssignment(machine.assignment),
      warnings: Array.isArray(machine.warnings)
        ? machine.warnings.map(parseWarning).filter((warning): warning is MachineWarning => warning !== null)
        : [],
      subagent_cap:
        typeof machine.subagent_cap === "number" && Number.isFinite(machine.subagent_cap)
          ? machine.subagent_cap
          : null,
      work_blocked: typeof machine.work_blocked === "string" && machine.work_blocked ? machine.work_blocked : null,
    });
  }
  return machines;
}

export function machineNames(machines: Machine[]): string[] {
  return machines.map((machine) => machine.name);
}
