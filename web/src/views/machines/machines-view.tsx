// /machines: one row per machine with its health, work, warnings and auto accept.
import { useState } from "react";

import { Visible } from "@/components/exact-text";
import { InlineConfirm } from "@/components/inline-confirm";
import { ErrorAlert, ErrorText, LoadingRows, ViewTitle } from "@/components/shared";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { resumeMachine, setAutoAccept, setExcluded, setMachineModel, type ActionResult } from "@/lib/campaigns-api";
import { ago } from "@/lib/format";
import {
  assignmentWords,
  currentModelShown,
  machineStopWords,
  modelLabel,
  modelOptions,
  problemWords,
  warningWords,
  type Machine,
  type ModelRef,
} from "@/lib/machines";
import { useNow } from "@/lib/use-now";
import { cn } from "@/lib/utils";
import { visibleText } from "@/lib/visible";
import { machinesStore, useMachines } from "./data";

const BADGE_OK = "border-emerald-500/40 bg-emerald-500/15 text-emerald-300";
const BADGE_BAD = "border-red-500/40 bg-red-500/15 text-red-300";
const DEFAULT_MODEL = "__default__";

/** "5 min ago", the full time on hover. */
function Ago({ ts, now }: { ts: string; now: number }) {
  const at = Date.parse(ts);
  return <time title={ts}>{Number.isNaN(at) ? ts : ago(now - at) + " ago"}</time>;
}

export interface MachineRowProps {
  machine: Machine;
  now: number;
  confirming: boolean;
  busy: boolean;
  error: string;
  onToggle: () => void;
  onToggleExcluded: () => void;
  onConfirm: () => void;
  onCancel: () => void;
  onModelChange: (model: ModelRef | null) => void;
  onResume: () => void;
}

function ModelPicker({
  machine,
  disabled,
  onPick,
}: {
  machine: Machine;
  disabled: boolean;
  onPick: (model: ModelRef | null) => void;
}) {
  const options = modelOptions(machine);
  const value = machine.model ? modelLabel(machine.model) : DEFAULT_MODEL;
  const shown = machine.model ? modelLabel(machine.model) : "Machine default";
  return (
    <Select
      value={value}
      disabled={disabled || (machine.models.length === 0 && !machine.model)}
      onValueChange={(next) => {
        if (next === DEFAULT_MODEL) {
          onPick(null);
          return;
        }
        const picked = options.find((option) => modelLabel(option) === next);
        if (picked) onPick(picked);
      }}
    >
      <SelectTrigger
        aria-label={"Model for " + visibleText(machine.name)}
        title={visibleText(shown)}
        className="w-full min-w-0 pointer-coarse:min-h-11"
      >
        <span className="min-w-0 flex-1 truncate text-left">
          <SelectValue>
            <Visible text={shown} />
          </SelectValue>
        </span>
      </SelectTrigger>
      <SelectContent>
        <SelectItem value={DEFAULT_MODEL}>Machine default</SelectItem>
        {options.map((option) => (
          <SelectItem key={modelLabel(option)} value={modelLabel(option)}>
            <Visible text={modelLabel(option)} />
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

function Switch({
  label,
  machine,
  checked,
  disabled,
  onToggle,
}: {
  label: string;
  machine: string;
  checked: boolean;
  disabled: boolean;
  onToggle: () => void;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label + " for " + visibleText(machine)}
      disabled={disabled}
      onClick={onToggle}
      className="inline-flex items-center gap-2 rounded-md py-1 text-sm text-muted-foreground disabled:pointer-events-none disabled:opacity-50 pointer-coarse:min-h-11"
    >
      {label}
      <span
        aria-hidden="true"
        className={cn(
          "flex h-6 w-11 items-center rounded-full border transition-colors",
          checked ? "border-primary bg-primary" : "border-zinc-600 bg-muted",
        )}
      >
        <span
          className={cn(
            "block size-4 rounded-full transition-transform",
            checked ? "translate-x-6 bg-background" : "translate-x-1 bg-zinc-400",
          )}
        />
      </span>
    </button>
  );
}

export function MachineRow({
  machine,
  now,
  confirming,
  busy,
  error,
  onToggle,
  onToggleExcluded,
  onConfirm,
  onCancel,
  onModelChange,
  onResume,
}: MachineRowProps) {
  const work = assignmentWords(machine.assignment);
  const current = currentModelShown(machine);
  const badges = machine.healthy ? ["Healthy"] : machine.problems.length ? machine.problems.map(problemWords) : ["Unhealthy"];
  return (
    <article aria-label={visibleText(machine.name)} className="space-y-3 rounded-lg border bg-card p-4">
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <h2 className="min-w-0 font-mono text-sm font-semibold break-all">
            <Visible text={machine.name} />
          </h2>
          {badges.map((badge) => (
            <Badge
              key={badge}
              variant="outline"
              className={cn("font-mono text-[11px] whitespace-normal", machine.healthy ? BADGE_OK : BADGE_BAD)}
            >
              {badge}
            </Badge>
          ))}
          {machine.work_blocked === "no_subagent_cap" && (
            <Badge variant="outline" className={cn("font-mono text-[11px] whitespace-normal", BADGE_BAD)}>
              no subagent cap
            </Badge>
          )}
        </div>
        <div className="ml-auto flex flex-wrap items-center justify-end gap-x-4 gap-y-1">
          <Switch
            label="Auto accept"
            machine={machine.name}
            checked={machine.auto_accept}
            disabled={busy}
            onToggle={onToggle}
          />
          <Switch
            label="Excluded"
            machine={machine.name}
            checked={machine.excluded}
            disabled={busy}
            onToggle={onToggleExcluded}
          />
        </div>
      </div>

      {confirming && !machine.auto_accept && (
        <InlineConfirm
          question={"Allow auto accept for " + visibleText(machine.name) + "?"}
          confirmLabel="Turn on"
          busy={busy}
          busyLabel="Turning on…"
          onConfirm={onConfirm}
          onCancel={onCancel}
          destructive={false}
        />
      )}
      {error && (
        <ErrorText>
          <Visible text={error} />
        </ErrorText>
      )}

      <div className="flex flex-col gap-2 sm:flex-row sm:items-center sm:gap-x-3">
        <div className="w-full min-w-0 sm:flex-1">
          <ModelPicker machine={machine} disabled={busy} onPick={onModelChange} />
        </div>
        {current && (
          <span className="text-xs text-muted-foreground [overflow-wrap:anywhere]">
            in use:{" "}
            <span className="font-mono">
              <Visible text={modelLabel(current)} />
            </span>
          </span>
        )}
      </div>

      {machine.stop && (
        <div className="space-y-2 rounded-md border border-red-500/40 bg-red-500/10 px-3 py-2 text-sm text-red-300">
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
            <span>{machineStopWords(machine.stop)}</span>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={onResume}
              className="pointer-coarse:min-h-11"
            >
              Resume
            </Button>
          </div>
          {machine.stop.detail && (
            <p title={visibleText(machine.stop.detail)} className="line-clamp-2 text-xs [overflow-wrap:anywhere]">
              <Visible text={machine.stop.detail} />
            </p>
          )}
        </div>
      )}

      <p className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground">
        {machine.last_check_in && (
          <span>
            checked in <Ago ts={machine.last_check_in} now={now} />
          </span>
        )}
        {machine.zb_version && <span>zb {machine.zb_version}</span>}
        {work && <span className="text-foreground">{work}</span>}
      </p>

      {machine.warnings.length > 0 && (
        <ul aria-label="Warnings" className="space-y-1">
          {machine.warnings.map((warning, i) => (
            <li key={i} className="flex flex-wrap items-baseline gap-x-3 text-sm [overflow-wrap:anywhere]">
              <span className="text-amber-300">{warningWords(warning.kind)}</span>
              <span className="font-mono text-[11px] break-all text-muted-foreground">
                <Visible text={warning.session} />
              </span>
              {warning.at && (
                <span className="text-xs text-muted-foreground">
                  <Ago ts={warning.at} now={now} />
                </span>
              )}
            </li>
          ))}
        </ul>
      )}
    </article>
  );
}

export interface MachinesListProps {
  machines: Machine[];
  now: number;
  confirming: string | null;
  busy: ReadonlySet<string>;
  errors: ReadonlyMap<string, string>;
  onToggle: (name: string, autoAccept: boolean) => void;
  onToggleExcluded: (name: string, excluded: boolean) => void;
  onConfirm: (name: string) => void;
  onCancel: () => void;
  onModelChange: (name: string, model: ModelRef | null) => void;
  onResume: (name: string) => void;
}

export function MachinesList({
  machines,
  now,
  confirming,
  busy,
  errors,
  onToggle,
  onToggleExcluded,
  onConfirm,
  onCancel,
  onModelChange,
  onResume,
}: MachinesListProps) {
  return (
    <div className="space-y-3">
      {machines.map((machine) => (
        <MachineRow
          key={machine.name}
          machine={machine}
          now={now}
          confirming={confirming === machine.name}
          busy={busy.has(machine.name)}
          error={errors.get(machine.name) ?? ""}
          onToggle={() => onToggle(machine.name, machine.auto_accept)}
          onToggleExcluded={() => onToggleExcluded(machine.name, machine.excluded)}
          onConfirm={() => onConfirm(machine.name)}
          onCancel={onCancel}
          onModelChange={(model) => onModelChange(machine.name, model)}
          onResume={() => onResume(machine.name)}
        />
      ))}
    </div>
  );
}

export function MachinesView() {
  const machines = useMachines();
  const now = useNow(10_000);
  const [confirming, setConfirming] = useState<string | null>(null);
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  const [errors, setErrors] = useState<ReadonlyMap<string, string>>(() => new Map());

  async function run(name: string, action: () => Promise<ActionResult>, done?: () => void) {
    setBusy((old) => new Set(old).add(name));
    setErrors((old) => new Map(old).set(name, ""));
    const result = await action();
    // Busy until the row shows the server's answer.
    await machinesStore.refresh();
    if (result.kind === "failed") setErrors((old) => new Map(old).set(name, result.message));
    done?.();
    setBusy((old) => new Set([...old].filter((other) => other !== name)));
    return result;
  }

  async function change(name: string, field: "auto_accept" | "excluded", next: boolean) {
    return run(
      name,
      () => (field === "auto_accept" ? setAutoAccept(name, next) : setExcluded(name, next)),
      field === "auto_accept" ? () => setConfirming((old) => (old === name ? null : old)) : undefined,
    );
  }

  return (
    <div className="max-w-3xl space-y-5">
      <ViewTitle>Machines</ViewTitle>
      {machines.data === null && machines.error ? (
        <ErrorAlert title="Couldn't load machines." onRetry={() => void machinesStore.refresh()} />
      ) : machines.data === null ? (
        <LoadingRows count={4} />
      ) : (
        <>
          {machines.error && <ErrorText>{machines.error}</ErrorText>}
          {machines.data.length === 0 ? (
            <p className="text-sm text-muted-foreground">No machines.</p>
          ) : (
            <MachinesList
              machines={machines.data}
              now={now}
              confirming={confirming}
              busy={busy}
              errors={errors}
              onToggle={(name, autoAccept) => {
                // Turning it on asks first; turning it off goes at once.
                if (autoAccept) void change(name, "auto_accept", false);
                else setConfirming(name);
              }}
              onToggleExcluded={(name, excluded) => void change(name, "excluded", !excluded)}
              onConfirm={(name) => void change(name, "auto_accept", true)}
              onCancel={() => setConfirming(null)}
              onModelChange={(name, model) => void run(name, () => setMachineModel(name, model))}
              onResume={(name) => void run(name, () => resumeMachine(name))}
            />
          )}
        </>
      )}
    </div>
  );
}
