// The campaign fields shared by /campaigns/new and /campaigns/{id}.
import { useEffect, useId, useState } from "react";

import { ErrorAlert } from "@/components/shared";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import { loadMachines, loadProgramOptions } from "@/lib/campaigns-api";
import type { CampaignFormDraft, ProgramOption } from "@/lib/campaigns";
import { machineNames } from "@/lib/machines";
import { cn } from "@/lib/utils";

const TEXTAREA_CLASS =
  "w-full min-w-0 rounded-md border bg-zinc-950 p-2 text-base leading-relaxed sm:text-sm [overflow-wrap:anywhere] placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-60";

const LABEL_CLASS = "block text-sm font-medium";

/** More programs than this get a filter box. */
const FILTER_ABOVE = 6;

export interface AssignmentOptions {
  programs: ProgramOption[] | null;
  machines: string[];
  error: React.ReactNode;
}

/** The programs and machines to choose from, loaded when the form can use them. */
export function useAssignmentOptions(enabled: boolean): AssignmentOptions {
  const [programs, setPrograms] = useState<ProgramOption[] | null>(null);
  const [machines, setMachines] = useState<string[]>([]);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    if (!enabled) return;
    const ctrl = new AbortController();
    setFailed(false);
    Promise.all([loadProgramOptions(ctrl.signal), loadMachines(ctrl.signal)]).then(
      ([programList, machineList]) => {
        if (ctrl.signal.aborted) return;
        setPrograms(programList);
        setMachines(machineNames(machineList));
      },
      () => {
        if (!ctrl.signal.aborted) setFailed(true);
      },
    );
    return () => ctrl.abort();
  }, [enabled, attempt]);

  const error =
    enabled && failed ? (
      <ErrorAlert title="Couldn't load programs or machines." onRetry={() => setAttempt((n) => n + 1)} />
    ) : null;
  return { programs, machines, error };
}

function ProgramPicker({
  selected,
  options,
  disabled,
  onChange,
}: {
  selected: string[];
  options: ProgramOption[] | null;
  disabled: boolean;
  onChange: (next: string[]) => void;
}) {
  const [filter, setFilter] = useState("");
  const merged = [...(options ?? [])];
  for (const value of selected) {
    if (!merged.some((option) => option.value === value)) merged.push({ value, name: value });
  }
  const needle = filter.trim().toLowerCase();
  const shown = needle
    ? merged.filter((option) => option.name.toLowerCase().includes(needle) || option.value.toLowerCase().includes(needle))
    : merged;

  const toggle = (value: string) => {
    onChange(selected.includes(value) ? selected.filter((item) => item !== value) : [...selected, value]);
  };

  return (
    <fieldset disabled={disabled} className="min-w-0 space-y-1.5">
      <legend className={cn(LABEL_CLASS, "mb-1.5")}>Programs</legend>
      {merged.length > FILTER_ABOVE && (
        <Input
          aria-label="Filter programs"
          placeholder="Filter"
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
          className="h-9 pointer-coarse:h-11"
        />
      )}
      {options === null ? (
        <Skeleton className="h-11 w-full" />
      ) : (
        <ul className="max-h-64 divide-y divide-border overflow-auto rounded-md border">
          {shown.map((option) => (
            <li key={option.value}>
              <label className="flex cursor-pointer items-start gap-2 p-2 pointer-coarse:min-h-11">
                <input
                  type="checkbox"
                  checked={selected.includes(option.value)}
                  onChange={() => toggle(option.value)}
                  className="mt-0.5 size-4 shrink-0 accent-primary"
                />
                <span className="min-w-0 flex-1">
                  <span className="block text-sm break-words">{option.name}</span>
                  {option.name !== option.value && (
                    <span className="block font-mono text-[11px] break-all text-muted-foreground">{option.value}</span>
                  )}
                </span>
              </label>
            </li>
          ))}
        </ul>
      )}
    </fieldset>
  );
}

/** A value that cannot change now, as plain text. */
function Fixed({ label, value }: { label: string; value: string }) {
  return (
    <div className="min-w-0 space-y-1.5">
      <span className={LABEL_CLASS}>{label}</span>
      <p className="text-sm whitespace-pre-wrap text-muted-foreground [overflow-wrap:anywhere]">{value || "—"}</p>
    </div>
  );
}

export interface CampaignFieldsProps {
  draft: CampaignFormDraft;
  onChange: (next: CampaignFormDraft) => void;
  errors: { permissionTimeout?: string };
  /** A request is on its way. */
  busy: boolean;
  /** Ended campaigns show text only. */
  canChangeFields: boolean;
  /** Programs and coordinator change only while prepared. */
  canChangeAssignment: boolean;
  options: AssignmentOptions;
}

export function CampaignFields({
  draft,
  onChange,
  errors,
  busy,
  canChangeFields,
  canChangeAssignment,
  options,
}: CampaignFieldsProps) {
  const id = useId();
  const timeoutErrorId = id + "-timeout-error";
  const machines =
    draft.coordinator && !options.machines.includes(draft.coordinator)
      ? [...options.machines, draft.coordinator]
      : options.machines;

  return (
    <div className="space-y-4">
      {canChangeAssignment ? (
        <ProgramPicker
          selected={draft.programs}
          options={options.programs}
          disabled={busy}
          onChange={(programs) => onChange({ ...draft, programs })}
        />
      ) : (
        <Fixed label="Programs" value={draft.programs.join("\n")} />
      )}

      {canChangeFields ? (
        <>
          <div className="space-y-1.5">
            <label htmlFor={id + "-instruction"} className={LABEL_CLASS}>
              Instruction
            </label>
            <textarea
              id={id + "-instruction"}
              value={draft.instruction}
              disabled={busy}
              onChange={(e) => onChange({ ...draft, instruction: e.target.value })}
              className={cn(TEXTAREA_CLASS, "min-h-32")}
            />
          </div>
          <div className="space-y-1.5">
            <label htmlFor={id + "-targets"} className={LABEL_CLASS}>
              Targets
            </label>
            <textarea
              id={id + "-targets"}
              value={draft.targets}
              disabled={busy}
              placeholder="One per line"
              onChange={(e) => onChange({ ...draft, targets: e.target.value })}
              className={cn(TEXTAREA_CLASS, "min-h-20 font-mono")}
            />
          </div>
        </>
      ) : (
        <>
          <Fixed label="Instruction" value={draft.instruction} />
          <Fixed label="Targets" value={draft.targets} />
        </>
      )}

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        {canChangeAssignment ? (
          <div className="min-w-0 space-y-1.5">
            <span className={LABEL_CLASS}>Coordinator</span>
            <Select
              value={draft.coordinator || "any"}
              disabled={busy}
              onValueChange={(value) => onChange({ ...draft, coordinator: value === "any" ? "" : value })}
            >
              <SelectTrigger aria-label="Coordinator" className="w-full min-w-0 pointer-coarse:min-h-11">
                <span className="min-w-0 flex-1 truncate text-left">
                  <SelectValue />
                </span>
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="any">Any</SelectItem>
                {machines.map((name) => (
                  <SelectItem key={name} value={name}>
                    {name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        ) : (
          <Fixed label="Coordinator" value={draft.coordinator || "Any"} />
        )}

        {canChangeFields ? (
          <div className="min-w-0 space-y-1.5">
            <label htmlFor={id + "-timeout"} className={LABEL_CLASS}>
              Permission timeout
            </label>
            <div className="flex items-center gap-2">
              <Input
                id={id + "-timeout"}
                type="number"
                inputMode="numeric"
                min={1}
                value={draft.permissionTimeout}
                disabled={busy}
                onChange={(e) => onChange({ ...draft, permissionTimeout: e.target.value })}
                aria-invalid={errors.permissionTimeout ? true : undefined}
                aria-describedby={errors.permissionTimeout ? timeoutErrorId : undefined}
                className="w-28 shrink-0 pointer-coarse:h-11"
              />
              <span className="text-sm text-muted-foreground">min</span>
            </div>
            {errors.permissionTimeout && (
              <p id={timeoutErrorId} role="alert" className="text-[13px] text-destructive">
                {errors.permissionTimeout}
              </p>
            )}
          </div>
        ) : (
          <Fixed label="Permission timeout" value={draft.permissionTimeout + " min"} />
        )}
      </div>
    </div>
  );
}
