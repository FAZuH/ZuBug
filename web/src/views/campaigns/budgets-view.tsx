// /campaigns/budgets: the standing fleet and per-machine budgets, saved whole.
import { useEffect, useState, type FormEvent } from "react";

import { ErrorAlert, LoadingRows, ViewTitle } from "@/components/shared";
import { Button, buttonVariants } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { loadBudgets, loadMachines, saveBudgets } from "@/lib/campaigns-api";
import {
  addMachineToDraft,
  BUDGET_MODE_NAMES,
  BUDGET_SEVERITIES,
  budgetsDraftOf,
  COUNTS_FROM_VALUES,
  machinesToAdd,
  MODE_LABELS,
  parseBudgetsDraft,
  removeMachineFromDraft,
  type BudgetMode,
  type BudgetScopeDraft,
  type BudgetsDraft,
  type BudgetSeverity,
  type CountsFrom,
  type FindingsFilter,
} from "@/lib/campaigns";
import { Link } from "@/lib/router";
import { cn } from "@/lib/utils";

function modeLabel(mode: BudgetMode) {
  return MODE_LABELS[mode];
}

function ModeSelect({
  label,
  value,
  disabled,
  onChange,
}: {
  label: string;
  value: BudgetMode;
  disabled: boolean;
  onChange: (mode: BudgetMode) => void;
}) {
  return (
    <Select value={value} onValueChange={(next) => onChange(next as BudgetMode)} disabled={disabled}>
      <SelectTrigger aria-label={label} className="w-44 max-w-full min-w-0 pointer-coarse:min-h-11">
        <span className="min-w-0 flex-1 truncate text-left">
          <SelectValue />
        </span>
      </SelectTrigger>
      <SelectContent>
        {BUDGET_MODE_NAMES.map((mode) => (
          <SelectItem key={mode} value={mode}>
            {modeLabel(mode)}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

function SmallSelect({
  label,
  value,
  disabled,
  options,
  onChange,
  className,
}: {
  label: string;
  value: string;
  disabled: boolean;
  options: readonly [string, string][];
  onChange: (value: string) => void;
  className?: string;
}) {
  return (
    <Select value={value} onValueChange={onChange} disabled={disabled}>
      <SelectTrigger aria-label={label} className={cn("w-full min-w-0 pointer-coarse:min-h-11", className)}>
        <span className="min-w-0 flex-1 truncate text-left">
          <SelectValue />
        </span>
      </SelectTrigger>
      <SelectContent>
        {options.map(([id, text]) => (
          <SelectItem key={id} value={id}>
            {text}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

const FILTER_OPTIONS: readonly [FindingsFilter, string][] = [
  ["none", "None"],
  ["severity", "Min severity"],
  ["price", "Min price"],
];

const SEVERITY_OPTIONS: readonly [BudgetSeverity, string][] = BUDGET_SEVERITIES.map((severity) => [severity, severity]);

const COUNTS_OPTIONS: readonly [CountsFrom, string][] = COUNTS_FROM_VALUES.map((value) => [value, value]);

export function BudgetScopeFields({
  scopeKey,
  scopeLabel,
  draft,
  errors,
  disabled,
  onChange,
  idPrefix,
}: {
  scopeKey: string;
  scopeLabel: string;
  draft: BudgetScopeDraft;
  errors: Record<string, string>;
  disabled: boolean;
  onChange: (next: BudgetScopeDraft) => void;
  idPrefix: string;
}) {
  const timeError = errors[scopeKey + ".time_seconds"];
  const tokensError = errors[scopeKey + ".tokens"];
  const findingsError = errors[scopeKey + ".findings"];
  const priceError = errors[scopeKey + ".findings_price"];
  const subagentsError = errors[scopeKey + ".subagents"];

  return (
    <div className="space-y-4">
      <div className="grid grid-cols-1 gap-2 sm:grid-cols-[minmax(7rem,10rem)_minmax(0,1fr)] sm:gap-x-4">
        <label htmlFor={idPrefix + "-time"} className="text-sm font-semibold sm:pt-2">
          Time (hours)
        </label>
        <div className="flex min-w-0 flex-wrap items-start gap-2">
          <div className="min-w-0">
            <Input
              id={idPrefix + "-time"}
              type="number"
              inputMode="decimal"
              min={0}
              step="any"
              value={draft.timeHours}
              disabled={disabled}
              onChange={(e) => onChange({ ...draft, timeHours: e.target.value })}
              aria-invalid={timeError ? true : undefined}
              className="w-28 pointer-coarse:h-11"
            />
            {timeError && (
              <p role="alert" className="mt-1 text-[13px] text-destructive">
                {timeError}
              </p>
            )}
          </div>
          <ModeSelect
            label={scopeLabel + " time mode"}
            value={draft.timeMode}
            disabled={disabled}
            onChange={(mode) => onChange({ ...draft, timeMode: mode })}
          />
        </div>
      </div>

      <div className="grid grid-cols-1 gap-2 sm:grid-cols-[minmax(7rem,10rem)_minmax(0,1fr)] sm:gap-x-4">
        <label htmlFor={idPrefix + "-tokens"} className="text-sm font-semibold sm:pt-2">
          Tokens (millions)
        </label>
        <div className="flex min-w-0 flex-wrap items-start gap-2">
          <div className="min-w-0">
            <Input
              id={idPrefix + "-tokens"}
              type="number"
              inputMode="decimal"
              min={0}
              step="any"
              value={draft.tokensMillions}
              disabled={disabled}
              onChange={(e) => onChange({ ...draft, tokensMillions: e.target.value })}
              aria-invalid={tokensError ? true : undefined}
              className="w-28 pointer-coarse:h-11"
            />
            {tokensError && (
              <p role="alert" className="mt-1 text-[13px] text-destructive">
                {tokensError}
              </p>
            )}
          </div>
          <ModeSelect
            label={scopeLabel + " tokens mode"}
            value={draft.tokensMode}
            disabled={disabled}
            onChange={(mode) => onChange({ ...draft, tokensMode: mode })}
          />
        </div>
      </div>

      <div className="grid grid-cols-1 gap-2 sm:grid-cols-[minmax(7rem,10rem)_minmax(0,1fr)] sm:gap-x-4">
        <label htmlFor={idPrefix + "-findings"} className="text-sm font-semibold sm:pt-2">
          Findings
        </label>
        <div className="min-w-0 space-y-2">
          <div className="flex min-w-0 flex-wrap items-start gap-2">
            <div className="min-w-0">
              <Input
                id={idPrefix + "-findings"}
                type="number"
                inputMode="numeric"
                min={1}
                step={1}
                value={draft.findingsCount}
                disabled={disabled}
                onChange={(e) => onChange({ ...draft, findingsCount: e.target.value })}
                aria-invalid={findingsError ? true : undefined}
                className="w-28 pointer-coarse:h-11"
              />
              {findingsError && (
                <p role="alert" className="mt-1 text-[13px] text-destructive">
                  {findingsError}
                </p>
              )}
            </div>
            <ModeSelect
              label={scopeLabel + " findings mode"}
              value={draft.findingsMode}
              disabled={disabled}
              onChange={(mode) => onChange({ ...draft, findingsMode: mode })}
            />
          </div>
          <div className="flex min-w-0 flex-wrap items-start gap-2">
            <div className="min-w-0 space-y-1">
              <span className="block text-xs text-muted-foreground">Filter</span>
              <SmallSelect
                label={scopeLabel + " findings filter"}
                value={draft.findingsFilter}
                disabled={disabled}
                options={FILTER_OPTIONS}
                onChange={(value) => onChange({ ...draft, findingsFilter: value as FindingsFilter })}
                className="w-36"
              />
            </div>
            {draft.findingsFilter === "severity" && (
              <div className="min-w-0 space-y-1">
                <span className="block text-xs text-muted-foreground">Min severity</span>
                <SmallSelect
                  label={scopeLabel + " minimum severity"}
                  value={draft.findingsSeverity}
                  disabled={disabled}
                  options={SEVERITY_OPTIONS}
                  onChange={(value) => onChange({ ...draft, findingsSeverity: value as BudgetSeverity })}
                  className="w-36"
                />
              </div>
            )}
            {draft.findingsFilter === "price" && (
              <div className="min-w-0 space-y-1">
                <label htmlFor={idPrefix + "-price"} className="block text-xs text-muted-foreground">
                  Min price (USD)
                </label>
                <div className="min-w-0">
                  <Input
                    id={idPrefix + "-price"}
                    type="number"
                    inputMode="decimal"
                    min={0}
                    step="any"
                    value={draft.findingsPrice}
                    disabled={disabled}
                    onChange={(e) => onChange({ ...draft, findingsPrice: e.target.value })}
                    aria-invalid={priceError ? true : undefined}
                    className="w-36 pointer-coarse:h-11"
                  />
                  {priceError && (
                    <p role="alert" className="mt-1 text-[13px] text-destructive">
                      {priceError}
                    </p>
                  )}
                </div>
              </div>
            )}
            <div className="min-w-0 space-y-1">
              <span className="block text-xs text-muted-foreground">Counts from</span>
              <SmallSelect
                label={scopeLabel + " findings counts from"}
                value={draft.findingsCountsFrom}
                disabled={disabled}
                options={COUNTS_OPTIONS}
                onChange={(value) => onChange({ ...draft, findingsCountsFrom: value as CountsFrom })}
                className="w-36"
              />
            </div>
          </div>
        </div>
      </div>

      <div className="grid grid-cols-1 gap-2 sm:grid-cols-[minmax(7rem,10rem)_minmax(0,1fr)] sm:gap-x-4">
        <label htmlFor={idPrefix + "-subagents"} className="text-sm font-semibold sm:pt-2">
          Subagents
        </label>
        <div className="min-w-0">
          <Input
            id={idPrefix + "-subagents"}
            type="number"
            inputMode="numeric"
            min={1}
            step={1}
            value={draft.subagentsCount}
            disabled={disabled}
            onChange={(e) => onChange({ ...draft, subagentsCount: e.target.value })}
            aria-invalid={subagentsError ? true : undefined}
            className="w-28 pointer-coarse:h-11"
          />
          {subagentsError && (
            <p role="alert" className="mt-1 text-[13px] text-destructive">
              {subagentsError}
            </p>
          )}
        </div>
      </div>
    </div>
  );
}

export function BudgetsView() {
  const [draft, setDraft] = useState<BudgetsDraft | null>(null);
  const [machines, setMachines] = useState<string[]>([]);
  const [machinesError, setMachinesError] = useState("");
  const [loadError, setLoadError] = useState("");
  const [reload, setReload] = useState(0);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [saveError, setSaveError] = useState("");
  const [pickedMachine, setPickedMachine] = useState("");

  useEffect(() => {
    const ctrl = new AbortController();
    setLoadError("");
    setMachinesError("");
    loadBudgets(ctrl.signal).then(
      (settings) => {
        if (ctrl.signal.aborted) return;
        setDraft(budgetsDraftOf(settings));
      },
      (e) => {
        if (!ctrl.signal.aborted) setLoadError(e instanceof Error ? e.message : String(e));
      },
    );
    loadMachines(ctrl.signal).then(
      (list) => {
        if (!ctrl.signal.aborted) setMachines(list.map((machine) => machine.name));
      },
      (e) => {
        if (!ctrl.signal.aborted) {
          setMachines([]);
          setMachinesError(e instanceof Error ? e.message : String(e));
        }
      },
    );
    return () => ctrl.abort();
  }, [reload]);

  async function save(e: FormEvent) {
    e.preventDefault();
    if (!draft) return;
    setSaved(false);
    setSaveError("");
    const parsed = parseBudgetsDraft(draft);
    setErrors(parsed.errors);
    if (!parsed.settings) return;
    setSaving(true);
    try {
      const result = await saveBudgets(parsed.settings);
      if (result.kind === "ok") {
        setDraft(budgetsDraftOf(result.settings ?? parsed.settings));
        setErrors({});
        setSaved(true);
      } else {
        setSaveError(result.message);
      }
    } finally {
      setSaving(false);
    }
  }

  if (loadError && !draft) {
    return (
      <div className="space-y-5">
        <div className="flex flex-wrap items-center gap-3">
          <Link to="/campaigns" className={cn(buttonVariants({ variant: "ghost", size: "sm" }), "-ml-2 text-muted-foreground hover:text-foreground pointer-coarse:min-h-11")}>
            ← Campaigns
          </Link>
        </div>
        <ViewTitle>Budgets</ViewTitle>
        <ErrorAlert title="Couldn't load budgets." onRetry={() => setReload((n) => n + 1)} />
      </div>
    );
  }

  if (!draft) {
    return (
      <div className="space-y-5">
        <div className="flex flex-wrap items-center gap-3">
          <Link to="/campaigns" className={cn(buttonVariants({ variant: "ghost", size: "sm" }), "-ml-2 text-muted-foreground hover:text-foreground pointer-coarse:min-h-11")}>
            ← Campaigns
          </Link>
        </div>
        <ViewTitle>Budgets</ViewTitle>
        <LoadingRows count={4} />
      </div>
    );
  }

  const addOptions = machinesToAdd(draft, machines);
  const chosenMachine = pickedMachine && addOptions.includes(pickedMachine) ? pickedMachine : addOptions[0] ?? "";

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center gap-3">
        <Link to="/campaigns" className={cn(buttonVariants({ variant: "ghost", size: "sm" }), "-ml-2 text-muted-foreground hover:text-foreground pointer-coarse:min-h-11")}>
          ← Campaigns
        </Link>
      </div>
      <ViewTitle>Budgets</ViewTitle>
      <form noValidate onSubmit={save} className="max-w-3xl space-y-6">
        <section aria-labelledby="budgets-fleet" className="space-y-4 rounded-lg border bg-card p-5">
          <h2 id="budgets-fleet" className="text-base font-semibold">
            Fleet
          </h2>
          <BudgetScopeFields
            scopeKey="fleet"
            scopeLabel="Fleet"
            draft={draft.fleet}
            errors={errors}
            disabled={saving}
            idPrefix="fleet"
            onChange={(next) => {
              setDraft({ ...draft, fleet: next });
              setSaved(false);
              setSaveError("");
            }}
          />
        </section>

        <section aria-labelledby="budgets-machines" className="space-y-4 rounded-lg border bg-card p-5">
          <h2 id="budgets-machines" className="text-base font-semibold">
            Machines
          </h2>
          {draft.machines.length > 0 && (
            <div className="space-y-4">
              {draft.machines.map((machine) => {
                const scopeKey = "machines." + machine.name;
                const prefix = "machine-" + machine.name;
                return (
                  <div key={machine.name} className="min-w-0 space-y-3 rounded-md border p-3">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <h3 className="min-w-0 font-mono text-sm break-all">{machine.name}</h3>
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        disabled={saving}
                        aria-label={"Remove " + machine.name}
                        onClick={() => {
                          setDraft(removeMachineFromDraft(draft, machine.name));
                          setSaved(false);
                        }}
                        className="pointer-coarse:min-h-11"
                      >
                        Remove
                      </Button>
                    </div>
                    <BudgetScopeFields
                      scopeKey={scopeKey}
                      scopeLabel={machine.name}
                      draft={machine.scope}
                      errors={errors}
                      disabled={saving}
                      idPrefix={prefix}
                      onChange={(next) => {
                        setDraft({
                          ...draft,
                          machines: draft.machines.map((row) =>
                            row.name === machine.name ? { ...row, scope: next } : row,
                          ),
                        });
                        setSaved(false);
                        setSaveError("");
                      }}
                    />
                  </div>
                );
              })}
            </div>
          )}
          {machinesError && (
            <p role="alert" className="text-sm text-destructive">
              {machinesError}
            </p>
          )}
          {addOptions.length > 0 && (
            <div className="flex flex-wrap items-end gap-2">
              <div className="min-w-0 space-y-1">
                <span className="block text-sm font-medium">Machine</span>
                <SmallSelect
                  label="Machine to add"
                  value={chosenMachine}
                  disabled={saving}
                  options={addOptions.map((name) => [name, name] as [string, string])}
                  onChange={setPickedMachine}
                  className="w-56"
                />
              </div>
              <Button
                type="button"
                variant="outline"
                disabled={saving || !chosenMachine}
                onClick={() => {
                  setDraft(addMachineToDraft(draft, chosenMachine));
                  setPickedMachine("");
                  setSaved(false);
                }}
                className="pointer-coarse:min-h-11"
              >
                Add machine
              </Button>
            </div>
          )}
        </section>

        <section aria-labelledby="budgets-grace" className="space-y-4 rounded-lg border bg-card p-5">
          <h2 id="budgets-grace" className="text-base font-semibold">
            Warn grace
          </h2>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="min-w-0 space-y-1">
              <label htmlFor="grace-percent" className="block text-sm font-semibold">
                Percent
              </label>
              <div className="flex items-center gap-2">
                <Input
                  id="grace-percent"
                  type="number"
                  inputMode="decimal"
                  min={0}
                  step="any"
                  value={draft.gracePercent}
                  disabled={saving}
                  aria-invalid={errors["grace.percent"] ? true : undefined}
                  onChange={(e) => {
                    setDraft({ ...draft, gracePercent: e.target.value });
                    setSaved(false);
                    setSaveError("");
                  }}
                  className="w-28 pointer-coarse:h-11"
                />
                <span className="text-sm text-muted-foreground">%</span>
              </div>
              {errors["grace.percent"] && (
                <p role="alert" className="text-[13px] text-destructive">
                  {errors["grace.percent"]}
                </p>
              )}
            </div>
            <div className="min-w-0 space-y-1">
              <label htmlFor="grace-minutes" className="block text-sm font-semibold">
                Minutes
              </label>
              <div className="flex items-center gap-2">
                <Input
                  id="grace-minutes"
                  type="number"
                  inputMode="decimal"
                  min={0}
                  step="any"
                  value={draft.graceMinutes}
                  disabled={saving}
                  aria-invalid={errors["grace.minutes"] ? true : undefined}
                  onChange={(e) => {
                    setDraft({ ...draft, graceMinutes: e.target.value });
                    setSaved(false);
                    setSaveError("");
                  }}
                  className="w-28 pointer-coarse:h-11"
                />
                <span className="text-sm text-muted-foreground">min</span>
              </div>
              {errors["grace.minutes"] && (
                <p role="alert" className="text-[13px] text-destructive">
                  {errors["grace.minutes"]}
                </p>
              )}
            </div>
          </div>
        </section>

        <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
          <Button type="submit" disabled={saving} className="max-sm:w-full pointer-coarse:min-h-11">
            {saving ? "Saving…" : "Save budgets"}
          </Button>
          <p role="status" className="text-sm text-muted-foreground">
            {saved ? "Saved." : ""}
          </p>
        </div>
        {saveError && (
          <p role="alert" className="text-sm text-destructive">
            {saveError}
          </p>
        )}
      </form>
    </div>
  );
}
