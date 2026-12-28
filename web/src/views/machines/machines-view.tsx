// /machines: one card per machine with its health, check-in and a Configure
// dialog for the model, switches and stop.
import { useEffect, useRef, useState, type Ref } from "react";

import { Visible } from "@/components/exact-text";
import { InlineConfirm } from "@/components/inline-confirm";
import { ErrorAlert, ErrorText, LoadingRows, ViewTitle } from "@/components/shared";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogHeader, DialogTitle } from "@/components/ui/dialog";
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
const BADGE_WARN = "border-amber-500/40 bg-amber-500/15 text-amber-300";
const DEFAULT_MODEL = "__default__";

/** "5 min ago", the full time on hover. */
function Ago({ ts, now }: { ts: string; now: number }) {
  const at = Date.parse(ts);
  return (
    <time title={visibleText(ts)}>
      {Number.isNaN(at) ? <Visible text={ts} /> : ago(now - at) + " ago"}
    </time>
  );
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

export interface MachineRowProps {
  machine: Machine;
  now: number;
  onOpen: (button: HTMLElement) => void;
}

export function MachineRow({ machine, now, onOpen }: MachineRowProps) {
  const work = assignmentWords(machine.assignment);
  const badges = machine.healthy ? ["Healthy"] : machine.problems.length ? machine.problems.map(problemWords) : ["Unhealthy"];
  const warningKinds = [...new Set(machine.warnings.map((warning) => warning.kind))];
  return (
    <article aria-label={visibleText(machine.name)} className="space-y-3 rounded-lg border bg-card p-4">
      <div className="flex items-start justify-between gap-x-4">
        <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
          <h2 className="min-w-0 font-mono text-sm font-semibold break-all">
            <Visible text={machine.name} />
          </h2>
          {badges.map((badge, i) => (
            <Badge
              key={badge + ":" + i}
              variant="outline"
              className={cn("font-mono text-[11px] whitespace-normal", machine.healthy ? BADGE_OK : BADGE_BAD)}
            >
              <Visible text={badge} />
            </Badge>
          ))}
          {machine.work_blocked === "no_subagent_cap" && (
            <Badge variant="outline" className={cn("font-mono text-[11px] whitespace-normal", BADGE_BAD)}>
              no subagent cap
            </Badge>
          )}
          {warningKinds.map((kind) => (
            <Badge
              key={"warning:" + kind}
              variant="outline"
              className={cn("font-mono text-[11px] whitespace-normal", BADGE_WARN)}
            >
              <Visible text={warningWords(kind)} />
            </Badge>
          ))}
        </div>
        <Button
          type="button"
          variant="outline"
          size="sm"
          aria-label={"Configure " + visibleText(machine.name)}
          onClick={(event) => onOpen(event.currentTarget)}
          className="shrink-0 pointer-coarse:min-h-11"
        >
          Configure
        </Button>
      </div>

      <p className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground">
        {machine.last_check_in && (
          <span>
            checked in <Ago ts={machine.last_check_in} now={now} />
          </span>
        )}
        {machine.zb_version && (
          <span>
            zb <Visible text={machine.zb_version} />
          </span>
        )}
        {work && <span className="text-foreground">{work}</span>}
      </p>

      {machine.stop && <p className="text-sm text-red-300">{machineStopWords(machine.stop)}</p>}
    </article>
  );
}

export interface MachineDialogBodyProps {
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

export function MachineDialogBody({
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
}: MachineDialogBodyProps) {
  const current = currentModelShown(machine);
  return (
    <div className="space-y-4">
      <div className="flex flex-col gap-2">
        <div className="w-full min-w-0">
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

      <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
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
            <p className="text-xs [overflow-wrap:anywhere]">
              <Visible text={machine.stop.detail} />
            </p>
          )}
        </div>
      )}

      {machine.warnings.length > 0 && (
        <ul aria-label="Warnings" className="space-y-1">
          {machine.warnings.map((warning, i) => (
            <li key={i} className="flex flex-wrap items-baseline gap-x-3 text-sm [overflow-wrap:anywhere]">
              <span className="text-amber-300">
                <Visible text={warningWords(warning.kind)} />
              </span>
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
    </div>
  );
}

export interface MachineDialogProps extends Omit<MachineDialogBodyProps, "machine"> {
  machine: Machine | null;
  onClose: () => void;
  onCloseAutoFocus: (event: Event) => void;
}

export function MachineDialog({
  machine,
  now,
  confirming,
  busy,
  error,
  onClose,
  onCloseAutoFocus,
  onToggle,
  onToggleExcluded,
  onConfirm,
  onCancel,
  onModelChange,
  onResume,
}: MachineDialogProps) {
  return (
    <Dialog open={machine !== null} onOpenChange={(open) => !open && onClose()}>
      <DialogContent
        aria-describedby={undefined}
        className="max-h-[calc(100dvh-2rem)] overflow-y-auto overscroll-contain"
        onCloseAutoFocus={onCloseAutoFocus}
      >
        {machine && (
          <>
            <DialogHeader>
              <DialogTitle className="px-8 font-mono leading-5 sm:pl-0">
                <Visible text={machine.name} />
              </DialogTitle>
            </DialogHeader>
            <MachineDialogBody
              machine={machine}
              now={now}
              confirming={confirming}
              busy={busy}
              error={error}
              onToggle={onToggle}
              onToggleExcluded={onToggleExcluded}
              onConfirm={onConfirm}
              onCancel={onCancel}
              onModelChange={onModelChange}
              onResume={onResume}
            />
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}

export interface MachinesListProps {
  machines: Machine[];
  now: number;
  onOpen: (name: string, button: HTMLElement) => void;
  listRef?: Ref<HTMLDivElement>;
}

export function MachinesList({ machines, now, onOpen, listRef }: MachinesListProps) {
  return (
    <div ref={listRef} tabIndex={-1} className="space-y-3">
      {machines.map((machine) => (
        <MachineRow
          key={machine.name}
          machine={machine}
          now={now}
          onOpen={(button) => onOpen(machine.name, button)}
        />
      ))}
    </div>
  );
}

export function withoutError(
  errors: ReadonlyMap<string, string>,
  name: string | null,
): ReadonlyMap<string, string> {
  if (!name || !errors.has(name)) return errors;
  const next = new Map(errors);
  next.delete(name);
  return next;
}

export function MachinesView() {
  const machines = useMachines();
  const now = useNow(10_000);
  const [openName, setOpenName] = useState<string | null>(null);
  const [confirming, setConfirming] = useState<string | null>(null);
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  const [errors, setErrors] = useState<ReadonlyMap<string, string>>(() => new Map());
  const opener = useRef<{ button: HTMLElement; name: string } | null>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const pageRef = useRef<HTMLDivElement>(null);

  const openMachine = openName && machines.data ? machines.data.find((machine) => machine.name === openName) ?? null : null;

  useEffect(() => {
    if (openName && machines.data && !machines.data.some((machine) => machine.name === openName)) {
      setErrors((old) => withoutError(old, openName));
      setOpenName(null);
      setConfirming(null);
    }
  }, [openName, machines.data]);

  function focusBack() {
    const button = opener.current?.button;
    if (button?.isConnected && !button.matches(":disabled")) {
      button.focus();
      return;
    }
    (listRef.current ?? pageRef.current)?.focus({ preventScroll: true });
  }

  function open(name: string, button: HTMLElement) {
    opener.current = { button, name };
    setOpenName(name);
    setConfirming(null);
  }

  function close() {
    setErrors((old) => withoutError(old, openName));
    setOpenName(null);
    setConfirming(null);
  }

  async function run(name: string, action: () => Promise<ActionResult>, done?: () => void) {
    setBusy((old) => new Set(old).add(name));
    setErrors((old) => new Map(old).set(name, ""));
    const result = await action();
    // Busy until the dialog shows the server's answer.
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
    <div ref={pageRef} tabIndex={-1} className="max-w-3xl space-y-5 outline-none">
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
            <MachinesList machines={machines.data} now={now} onOpen={open} listRef={listRef} />
          )}
        </>
      )}
      <MachineDialog
        machine={openMachine}
        now={now}
        confirming={openMachine ? confirming === openMachine.name : false}
        busy={openMachine ? busy.has(openMachine.name) : false}
        error={openMachine ? errors.get(openMachine.name) ?? "" : ""}
        onClose={close}
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          focusBack();
        }}
        onToggle={() => {
          if (!openMachine) return;
          // Turning it on asks first; turning it off goes at once.
          if (openMachine.auto_accept) void change(openMachine.name, "auto_accept", false);
          else setConfirming(openMachine.name);
        }}
        onToggleExcluded={() => {
          if (openMachine) void change(openMachine.name, "excluded", !openMachine.excluded);
        }}
        onConfirm={() => {
          if (openMachine) void change(openMachine.name, "auto_accept", true);
        }}
        onCancel={() => setConfirming(null)}
        onModelChange={(model) => {
          if (openMachine) void run(openMachine.name, () => setMachineModel(openMachine.name, model));
        }}
        onResume={() => {
          if (openMachine) void run(openMachine.name, () => resumeMachine(openMachine.name));
        }}
      />
    </div>
  );
}
