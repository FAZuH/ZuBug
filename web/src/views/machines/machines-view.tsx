// /machines: one row per machine with its health, work, warnings and auto accept.
import { useState, type ReactNode } from "react";

import { InlineConfirm } from "@/components/inline-confirm";
import { PixelButton } from "@/components/pixel-button";
import { ErrorAlert, LoadingRows, ViewTitle } from "@/components/shared";
import { Badge } from "@/components/ui/badge";
import { setAutoAccept } from "@/lib/campaigns-api";
import {
  assignmentWords,
  autoAcceptAction,
  problemWords,
  warningWords,
  type Machine,
} from "@/lib/machines";
import { cn } from "@/lib/utils";
import { machinesStore, useMachines } from "./data";

function stamp(ts: string): string {
  return ts ? ts.slice(0, 19).replace("T", " ") + " UTC" : "—";
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="min-w-0 space-y-0.5">
      <dt className="font-mono text-[11px] uppercase tracking-[0.1em] text-muted-foreground">{label}</dt>
      <dd className="min-w-0 text-sm [overflow-wrap:anywhere]">{children}</dd>
    </div>
  );
}

export interface MachineRowProps {
  machine: Machine;
  confirming: boolean;
  busy: boolean;
  error: string;
  onToggle: () => void;
  onConfirm: () => void;
  onCancel: () => void;
}

export function MachineRow({ machine, confirming, busy, error, onToggle, onConfirm, onCancel }: MachineRowProps) {
  return (
    <article aria-label={machine.name} className="space-y-3 rounded-lg border bg-card p-4">
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <h2 className="min-w-0 font-mono text-sm font-semibold break-all">{machine.name}</h2>
          {machine.healthy ? (
            <Badge variant="outline" className="border-emerald-500/40 bg-emerald-500/15 font-mono text-[11px] whitespace-normal text-emerald-300">
              Healthy
            </Badge>
          ) : machine.problems.length > 0 ? (
            machine.problems.map((problem) => (
              <Badge
                key={problem}
                variant="outline"
                className="border-red-500/40 bg-red-500/15 font-mono text-[11px] whitespace-normal text-red-300"
              >
                {problemWords(problem)}
              </Badge>
            ))
          ) : (
            <Badge variant="outline" className="border-red-500/40 bg-red-500/15 font-mono text-[11px] whitespace-normal text-red-300">
              Unhealthy
            </Badge>
          )}
        </div>

        <div className="flex items-center gap-2">
          <span className="text-sm text-muted-foreground">Auto accept</span>
          <button
            type="button"
            role="switch"
            aria-checked={machine.auto_accept}
            aria-label={"Auto accept for " + machine.name}
            disabled={busy}
            onClick={onToggle}
            className="inline-flex min-w-11 items-center justify-center rounded-md p-2 disabled:pointer-events-none disabled:opacity-50 pointer-coarse:min-h-11"
          >
            <span
              aria-hidden="true"
              className={cn(
                "relative flex h-6 w-11 items-center rounded-full border transition-colors",
                machine.auto_accept ? "border-primary bg-primary" : "border-border bg-muted",
              )}
            >
              <span
                className={cn(
                  "block size-4 rounded-full bg-background shadow transition-transform",
                  machine.auto_accept ? "translate-x-6" : "translate-x-1",
                )}
              />
            </span>
          </button>
          <span className="text-sm">{machine.auto_accept ? "On" : "Off"}</span>
        </div>
      </div>

      {confirming && (
        <InlineConfirm
          question={"Allow auto accept for " + machine.name + "?"}
          confirmLabel="Turn on"
          busy={busy}
          busyLabel="Turning on…"
          onConfirm={onConfirm}
          onCancel={onCancel}
          destructive={false}
        />
      )}
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}

      <dl className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Field label="Last check-in">{stamp(machine.last_check_in)}</Field>
        <Field label="Version">{machine.zb_version || "—"}</Field>
        <Field label="Assigned work">{assignmentWords(machine.assignment)}</Field>
        <Field label="Warnings">
          {machine.warnings.length === 0 ? (
            "None"
          ) : (
            <ul className="space-y-1">
              {machine.warnings.map((warning, i) => (
                <li key={warning.kind + warning.session + warning.at + i} className="text-sm">
                  <span>{warningWords(warning.kind)}</span>
                  {warning.session && (
                    <span className="ml-2 font-mono text-[11px] break-all text-muted-foreground">
                      {warning.session}
                    </span>
                  )}
                  {warning.at && (
                    <span className="ml-2 font-mono text-[11px] text-muted-foreground">{stamp(warning.at)}</span>
                  )}
                </li>
              ))}
            </ul>
          )}
        </Field>
      </dl>
    </article>
  );
}

export function MachinesView() {
  const machines = useMachines();
  const [confirming, setConfirming] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [errors, setErrors] = useState<Record<string, string>>({});

  async function change(machine: Machine, next: boolean) {
    setBusy(machine.name);
    setErrors((old) => {
      const copy = { ...old };
      delete copy[machine.name];
      return copy;
    });
    try {
      const result = await setAutoAccept(machine.name, next);
      if (result.kind === "failed") {
        setErrors((old) => ({ ...old, [machine.name]: result.message }));
      }
      setConfirming(null);
      void machinesStore.refresh();
    } finally {
      setBusy(null);
    }
  }

  function toggle(machine: Machine) {
    const action = autoAcceptAction(machine.auto_accept);
    if (action.needsConfirm) setConfirming(machine.name);
    else void change(machine, action.next);
  }

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-3">
        <ViewTitle>Machines</ViewTitle>
        <PixelButton icon="refresh" onClick={() => void machinesStore.refresh()}>
          Refresh
        </PixelButton>
      </div>

      {machines.data === null && machines.error ? (
        <ErrorAlert title="Couldn't load machines." onRetry={() => void machinesStore.refresh()} />
      ) : machines.data === null ? (
        <LoadingRows count={4} />
      ) : (
        <>
          {machines.error && (
            <p role="alert" className="text-sm text-destructive">
              {machines.error}
            </p>
          )}
          {machines.data.length === 0 ? (
            <p className="text-sm text-muted-foreground">No machines.</p>
          ) : (
            <div className="space-y-3">
              {machines.data.map((machine) => (
                <MachineRow
                  key={machine.name}
                  machine={machine}
                  confirming={confirming === machine.name}
                  busy={busy === machine.name}
                  error={errors[machine.name] ?? ""}
                  onToggle={() => toggle(machine)}
                  onConfirm={() => void change(machine, true)}
                  onCancel={() => setConfirming(null)}
                />
              ))}
            </div>
          )}
        </>
      )}
    </div>
  );
}
