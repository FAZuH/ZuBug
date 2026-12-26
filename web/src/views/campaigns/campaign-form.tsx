// The campaign fields shared by /campaigns/new and /campaigns/{id}.
import { useId, useState } from "react";

import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import type { CampaignFormDraft, ProgramOption } from "@/lib/campaigns";
import { cn } from "@/lib/utils";

const TEXTAREA_CLASS =
  "min-h-24 w-full min-w-0 rounded-md border bg-zinc-950 p-2 text-base leading-relaxed [overflow-wrap:anywhere] placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-60 pointer-coarse:min-h-11";

function ProgramPicker({
  selected,
  options,
  onChange,
}: {
  selected: string[];
  options: ProgramOption[] | null;
  onChange: (next: string[]) => void;
}) {
  const [filter, setFilter] = useState("");
  const id = useId();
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
    <div className="min-w-0 space-y-1.5">
      <span className="text-sm font-medium">Programs</span>
      <label htmlFor={id + "-filter"} className="block text-xs text-muted-foreground">
        Filter programs
      </label>
      <Input
        id={id + "-filter"}
        value={filter}
        onChange={(e) => setFilter(e.target.value)}
        className="h-9 font-mono text-xs pointer-coarse:h-11"
      />
      <ul
        aria-label="Programs"
        className="max-h-64 divide-y divide-border overflow-auto rounded-md border"
      >
        {options === null ? (
          <li className="p-2">
            <Skeleton className="h-9 w-full" />
          </li>
        ) : (
          shown.map((option) => (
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
          ))
        )}
      </ul>
    </div>
  );
}

export interface CampaignFieldsProps {
  draft: CampaignFormDraft;
  onChange: (next: CampaignFormDraft) => void;
  errors: { permissionTimeout?: string };
  canChangeFields: boolean;
  canChangeAssignment: boolean;
  programs: ProgramOption[] | null;
  machines: string[] | null;
  /** The server's programs and coordinator when the assignment fields are read-only. */
  assignment?: { programs: string[]; coordinator: string };
}

export function CampaignFields({
  draft,
  onChange,
  errors,
  canChangeFields,
  canChangeAssignment,
  programs,
  machines,
  assignment,
}: CampaignFieldsProps) {
  const id = useId();
  const coordinatorValue = draft.coordinator || "any";
  const timeoutErrorId = id + "-timeout-error";
  const shownPrograms = canChangeAssignment ? draft.programs : assignment?.programs ?? draft.programs;
  const shownCoordinator = canChangeAssignment ? draft.coordinator : assignment?.coordinator ?? draft.coordinator;

  return (
    <div className="space-y-4">
      {canChangeAssignment ? (
        <ProgramPicker
          selected={draft.programs}
          options={programs}
          onChange={(next) => onChange({ ...draft, programs: next })}
        />
      ) : (
        <div className="space-y-1">
          <span className="text-sm font-medium">Programs</span>
          {shownPrograms.length > 0 ? (
            <ul className="max-w-xl space-y-0.5">
              {shownPrograms.map((program) => (
                <li key={program} className="font-mono text-xs break-all">
                  {program}
                </li>
              ))}
            </ul>
          ) : (
            <p className="text-sm text-muted-foreground">None</p>
          )}
        </div>
      )}

      <div className="space-y-1.5">
        <label htmlFor={id + "-instruction"} className="block text-sm font-medium">
          Instruction
        </label>
        <textarea
          id={id + "-instruction"}
          value={draft.instruction}
          disabled={!canChangeFields}
          onChange={(e) => onChange({ ...draft, instruction: e.target.value })}
          className={cn(TEXTAREA_CLASS, "min-h-32")}
        />
      </div>

      <div className="space-y-1.5">
        <label htmlFor={id + "-targets"} className="block text-sm font-medium">
          Targets
        </label>
        <textarea
          id={id + "-targets"}
          value={draft.targets}
          disabled={!canChangeFields}
          placeholder="One per line"
          onChange={(e) => onChange({ ...draft, targets: e.target.value })}
          className={cn(TEXTAREA_CLASS, "min-h-20 font-mono text-xs")}
        />
      </div>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <div className="min-w-0 space-y-1.5">
          <span className="block text-sm font-medium">Coordinator</span>
          {canChangeAssignment ? (
            <Select
              value={coordinatorValue}
              onValueChange={(value) => onChange({ ...draft, coordinator: value === "any" ? "" : value })}
            >
              <SelectTrigger
                aria-label="Coordinator"
                className="w-full min-w-0 pointer-coarse:min-h-11"
              >
                <span className="min-w-0 flex-1 truncate text-left">
                  <SelectValue />
                </span>
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="any">Any</SelectItem>
                {(machines ?? []).map((name) => (
                  <SelectItem key={name} value={name}>
                    {name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          ) : (
            <p className="font-mono text-sm break-all">{shownCoordinator || "Any"}</p>
          )}
        </div>

        <div className="min-w-0 space-y-1.5">
          <label htmlFor={id + "-timeout"} className="block text-sm font-medium">
            Permission timeout
          </label>
          <div className="flex items-center gap-2">
            <Input
              id={id + "-timeout"}
              type="number"
              inputMode="numeric"
              min={1}
              value={draft.permissionTimeout}
              disabled={!canChangeFields}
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
      </div>
    </div>
  );
}
