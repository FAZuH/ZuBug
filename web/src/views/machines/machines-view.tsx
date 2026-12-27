// /machines: one row per machine with its health, work, warnings and auto accept.
import { useState } from "react";

import { Visible } from "@/components/exact-text";
import { InlineConfirm } from "@/components/inline-confirm";
import { ErrorAlert, ErrorText, LoadingRows, ViewTitle } from "@/components/shared";
import { Badge } from "@/components/ui/badge";
import { setAutoAccept, setExcluded } from "@/lib/campaigns-api";
import { ago } from "@/lib/format";
import { assignmentWords, problemWords, warningWords, type Machine } from "@/lib/machines";
import { useNow } from "@/lib/use-now";
import { cn } from "@/lib/utils";
import { visibleText } from "@/lib/visible";
import { machinesStore, useMachines } from "./data";

const BADGE_OK = "border-emerald-500/40 bg-emerald-500/15 text-emerald-300";
const BADGE_BAD = "border-red-500/40 bg-red-500/15 text-red-300";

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
}: MachineRowProps) {
  const work = assignmentWords(machine.assignment);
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

  async function change(name: string, field: "auto_accept" | "excluded", next: boolean) {
    setBusy((old) => new Set(old).add(name));
    setErrors((old) => new Map(old).set(name, ""));
    const result = field === "auto_accept" ? await setAutoAccept(name, next) : await setExcluded(name, next);
    // Busy until the switch shows the server's answer.
    await machinesStore.refresh();
    if (result.kind === "failed") setErrors((old) => new Map(old).set(name, result.message));
    if (field === "auto_accept") setConfirming((old) => (old === name ? null : old));
    setBusy((old) => new Set([...old].filter((other) => other !== name)));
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
            />
          )}
        </>
      )}
    </div>
  );
}
