// /campaigns/budgets: the standing fleet and per-machine budgets, saved whole.
import { useEffect, useState, type FormEvent, type ReactNode } from "react";

import { ErrorAlert, ErrorText, LoadingRows, ViewTitle } from "@/components/shared";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { loadBudgets, loadMachines, saveBudgets, type ActionResult } from "@/lib/campaigns-api";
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
  withCurrent,
  type BudgetMode,
  type BudgetScopeDraft,
  type BudgetSettings,
  type BudgetsDraft,
  type FindingsFilter,
} from "@/lib/campaigns";
import { machineNames } from "@/lib/machines";
import { cn } from "@/lib/utils";
import { BackLink } from "./parts";

const MODE_OPTIONS: [string, string][] = BUDGET_MODE_NAMES.map((mode) => [mode, MODE_LABELS[mode]]);
const FILTER_OPTIONS: [FindingsFilter, string][] = [
  ["none", "Any finding"],
  ["severity", "Min severity"],
  ["price", "Min price"],
];
const asOptions = (values: string[]): [string, string][] => values.map((value) => [value, value]);

const SECTION = "space-y-4 rounded-lg border bg-card p-3 sm:p-5";

function Choice({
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
  options: [string, string][];
  onChange: (value: string) => void;
  className: string;
}) {
  return (
    <Select value={value} onValueChange={onChange} disabled={disabled}>
      <SelectTrigger aria-label={label} className={cn("max-w-full min-w-0 pointer-coarse:min-h-11", className)}>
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

function NumberField({
  id,
  label,
  value,
  error,
  disabled,
  onChange,
  decimal = false,
  placeholder,
}: {
  id: string;
  /** For a field with no visible label of its own. */
  label?: string;
  value: string;
  error?: string;
  disabled: boolean;
  onChange: (value: string) => void;
  decimal?: boolean;
  placeholder?: string;
}) {
  return (
    <div className="w-24 shrink-0">
      <Input
        id={id}
        aria-label={label}
        type="number"
        inputMode={decimal ? "decimal" : "numeric"}
        min={0}
        step={decimal ? "any" : 1}
        value={value}
        placeholder={placeholder}
        disabled={disabled}
        onChange={(e) => onChange(e.target.value)}
        aria-invalid={error ? true : undefined}
        aria-describedby={error ? id + "-error" : undefined}
        className="w-full pointer-coarse:h-11"
      />
      {error && (
        <ErrorText id={id + "-error"} className="mt-1 text-[13px]">
          {error}
        </ErrorText>
      )}
    </div>
  );
}

function Row({ label, htmlFor, children }: { label: string; htmlFor: string; children: ReactNode }) {
  return (
    <div className="grid grid-cols-1 gap-2 sm:grid-cols-[10rem_minmax(0,1fr)] sm:gap-x-4">
      <label htmlFor={htmlFor} className="text-sm font-semibold sm:pt-2">
        {label}
      </label>
      <div className="min-w-0 space-y-2">{children}</div>
    </div>
  );
}

export function BudgetScopeFields({
  scopeKey,
  scopeLabel,
  draft,
  errors,
  disabled,
  withSubagents,
  onChange,
}: {
  scopeKey: string;
  scopeLabel: string;
  draft: BudgetScopeDraft;
  errors: ReadonlyMap<string, string>;
  disabled: boolean;
  withSubagents: boolean;
  onChange: (next: BudgetScopeDraft) => void;
}) {
  const error = (name: string) => errors.get(scopeKey + "." + name);
  const countsFrom = draft.findingsCountsFrom || COUNTS_FROM_VALUES[0];

  // A budget with no amount is off, and so is its mode.
  const mode = (name: string, value: BudgetMode, amount: string, set: (mode: BudgetMode) => void) => (
    <Choice
      label={scopeLabel + " " + name + " mode"}
      value={value}
      disabled={disabled || !amount.trim()}
      options={MODE_OPTIONS}
      onChange={(next) => set(next as BudgetMode)}
      className="w-44"
    />
  );

  return (
    <div className="space-y-4">
      <Row label="Time (hours)" htmlFor={scopeKey + "-time"}>
        <div className="flex flex-wrap items-start gap-2">
          <NumberField
            id={scopeKey + "-time"}
            decimal
            value={draft.timeHours}
            error={error("time_seconds")}
            disabled={disabled}
            onChange={(timeHours) => onChange({ ...draft, timeHours })}
          />
          {mode("time", draft.timeMode, draft.timeHours, (timeMode) => onChange({ ...draft, timeMode }))}
        </div>
      </Row>

      <Row label="Tokens (millions)" htmlFor={scopeKey + "-tokens"}>
        <div className="flex flex-wrap items-start gap-2">
          <NumberField
            id={scopeKey + "-tokens"}
            decimal
            value={draft.tokensMillions}
            error={error("tokens")}
            disabled={disabled}
            onChange={(tokensMillions) => onChange({ ...draft, tokensMillions })}
          />
          {mode("tokens", draft.tokensMode, draft.tokensMillions, (tokensMode) => onChange({ ...draft, tokensMode }))}
        </div>
      </Row>

      <Row label="Findings" htmlFor={scopeKey + "-findings"}>
        <div className="flex flex-wrap items-start gap-2">
          <NumberField
            id={scopeKey + "-findings"}
            value={draft.findingsCount}
            error={error("findings")}
            disabled={disabled}
            onChange={(findingsCount) => onChange({ ...draft, findingsCount })}
          />
          {mode("findings", draft.findingsMode, draft.findingsCount, (findingsMode) =>
            onChange({ ...draft, findingsMode }),
          )}
        </div>
        {draft.findingsCount.trim() && (
          <>
            <div className="flex flex-wrap items-start gap-2">
              <Choice
                label={scopeLabel + " findings filter"}
                value={draft.findingsFilter}
                disabled={disabled}
                options={FILTER_OPTIONS}
                onChange={(value) => onChange({ ...draft, findingsFilter: value as FindingsFilter })}
                className="w-40"
              />
              {draft.findingsFilter === "severity" && (
                <Choice
                  label={scopeLabel + " minimum severity"}
                  value={draft.findingsSeverity}
                  disabled={disabled}
                  options={asOptions(withCurrent(BUDGET_SEVERITIES, draft.findingsSeverity))}
                  onChange={(findingsSeverity) => onChange({ ...draft, findingsSeverity })}
                  className="w-40"
                />
              )}
              {draft.findingsFilter === "price" && (
                <NumberField
                  id={scopeKey + "-price"}
                  label={scopeLabel + " minimum price in USD"}
                  placeholder="USD"
                  decimal
                  value={draft.findingsPrice}
                  error={error("findings_price")}
                  disabled={disabled}
                  onChange={(findingsPrice) => onChange({ ...draft, findingsPrice })}
                />
              )}
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-sm text-muted-foreground">Counts from</span>
              <Choice
                label={scopeLabel + " findings counts from"}
                value={countsFrom}
                disabled={disabled}
                options={asOptions(withCurrent(COUNTS_FROM_VALUES, countsFrom))}
                onChange={(findingsCountsFrom) => onChange({ ...draft, findingsCountsFrom })}
                className="w-40"
              />
            </div>
          </>
        )}
      </Row>

      {withSubagents && (
        <Row label="Subagents" htmlFor={scopeKey + "-subagents"}>
          <NumberField
            id={scopeKey + "-subagents"}
            value={draft.subagentsCount}
            error={error("subagents")}
            disabled={disabled}
            onChange={(subagentsCount) => onChange({ ...draft, subagentsCount })}
          />
        </Row>
      )}
    </div>
  );
}

export interface BudgetSaveOutcome {
  next: BudgetsDraft | null;
  error: string;
}

/** A save only becomes the stored draft when the server's answer can be read. */
export function budgetSaveOutcome(result: ActionResult<{ settings: BudgetSettings }>): BudgetSaveOutcome {
  if (result.kind === "failed") return { next: null, error: result.message };
  return { next: budgetsDraftOf(result.settings), error: "" };
}

export function BudgetsForm({ settings, machines }: { settings: BudgetSettings; machines: string[] }) {
  const [stored, setStored] = useState(() => budgetsDraftOf(settings));
  const [draft, setDraft] = useState<BudgetsDraft>(stored);
  const [errors, setErrors] = useState<ReadonlyMap<string, string>>(() => new Map());
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [saveError, setSaveError] = useState("");
  const [pickedMachine, setPickedMachine] = useState("");

  const dirty = JSON.stringify(draft) !== JSON.stringify(stored);
  const addOptions = machinesToAdd(draft, machines);
  const chosenMachine = addOptions.includes(pickedMachine) ? pickedMachine : (addOptions[0] ?? "");

  function change(next: BudgetsDraft) {
    setDraft(next);
    setErrors(new Map());
    setSaved(false);
    setSaveError("");
  }

  async function save(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    if (!dirty || saving) return;
    const form = e.currentTarget;
    setSaved(false);
    setSaveError("");
    const parsed = parseBudgetsDraft(draft);
    setErrors(parsed.errors);
    if (!parsed.settings) {
      requestAnimationFrame(() => form.querySelector<HTMLElement>("[aria-invalid]")?.focus());
      return;
    }
    setSaving(true);
    const result = await saveBudgets(parsed.settings);
    setSaving(false);
    const outcome = budgetSaveOutcome(result);
    if (!outcome.next) return setSaveError(outcome.error);
    setStored(outcome.next);
    setDraft(outcome.next);
    setSaved(true);
  }

  return (
    <form noValidate onSubmit={save} className="space-y-6">
      <section aria-labelledby="budgets-fleet" className={SECTION}>
        <h2 id="budgets-fleet" className="text-base font-semibold">
          Fleet
        </h2>
        <BudgetScopeFields
          scopeKey="fleet"
          scopeLabel="Fleet"
          draft={draft.fleet}
          errors={errors}
          disabled={saving}
          withSubagents={false}
          onChange={(fleet) => change({ ...draft, fleet })}
        />
      </section>

      {(draft.machines.length > 0 || addOptions.length > 0) && (
        <section aria-labelledby="budgets-machines" className={SECTION}>
          <h2 id="budgets-machines" className="text-base font-semibold">
            Machines
          </h2>
          {draft.machines.map((machine) => (
            <div key={machine.name} className="min-w-0 space-y-3 rounded-md border p-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <h3 className="min-w-0 font-mono text-sm break-all">{machine.name}</h3>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={saving}
                  aria-label={"Remove " + machine.name}
                  onClick={() => change(removeMachineFromDraft(draft, machine.name))}
                  className="pointer-coarse:min-h-11"
                >
                  Remove
                </Button>
              </div>
              <BudgetScopeFields
                scopeKey={"machines." + machine.name}
                scopeLabel={machine.name}
                draft={machine.scope}
                errors={errors}
                disabled={saving}
                withSubagents
                onChange={(scope) =>
                  change({
                    ...draft,
                    machines: draft.machines.map((row) => (row.name === machine.name ? { ...row, scope } : row)),
                  })
                }
              />
            </div>
          ))}
          {addOptions.length > 0 && (
            <div className="flex flex-wrap items-center gap-2">
              <Choice
                label="Machine to add"
                value={chosenMachine}
                disabled={saving}
                options={asOptions(addOptions)}
                onChange={setPickedMachine}
                className="w-48"
              />
              <Button
                type="button"
                variant="outline"
                disabled={saving}
                onClick={() => change(addMachineToDraft(draft, chosenMachine))}
                className="pointer-coarse:min-h-11"
              >
                Add machine
              </Button>
            </div>
          )}
        </section>
      )}

      <section aria-labelledby="budgets-grace" className={SECTION}>
        <h2 id="budgets-grace" className="text-base font-semibold">
          Warn grace
        </h2>
        <div className="flex flex-wrap items-start gap-x-6 gap-y-3">
          <div className="flex items-start gap-2">
            <NumberField
              id="grace-percent"
              label="Warn grace percent"
              value={draft.gracePercent}
              error={errors.get("grace.percent")}
              disabled={saving}
              onChange={(gracePercent) => change({ ...draft, gracePercent })}
            />
            <span className="pt-2 text-sm text-muted-foreground">%</span>
          </div>
          <div className="flex items-start gap-2">
            <NumberField
              id="grace-minutes"
              label="Warn grace minutes"
              decimal
              value={draft.graceMinutes}
              error={errors.get("grace.minutes")}
              disabled={saving}
              onChange={(graceMinutes) => change({ ...draft, graceMinutes })}
            />
            <span className="pt-2 text-sm text-muted-foreground">min</span>
          </div>
        </div>
      </section>

      <Button type="submit" disabled={saving || !dirty} className="max-sm:w-full pointer-coarse:min-h-11">
        {saving ? "Saving…" : "Save budgets"}
      </Button>
      <p role="status" className="sr-only">
        {saved ? "Saved." : ""}
      </p>
      {saveError && <ErrorText>{saveError}</ErrorText>}
    </form>
  );
}

export function BudgetsView() {
  const [settings, setSettings] = useState<BudgetSettings | null>(null);
  const [machines, setMachines] = useState<string[]>([]);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    const ctrl = new AbortController();
    setFailed(false);
    loadBudgets(ctrl.signal).then(
      (value) => {
        if (!ctrl.signal.aborted) setSettings(value);
      },
      () => {
        if (!ctrl.signal.aborted) setFailed(true);
      },
    );
    // Without the machine list the form still edits and keeps every listed one.
    loadMachines(ctrl.signal).then(
      (list) => {
        if (!ctrl.signal.aborted) setMachines(machineNames(list));
      },
      () => {},
    );
    return () => ctrl.abort();
  }, [attempt]);

  return (
    <div className="max-w-3xl space-y-5">
      <BackLink />
      <ViewTitle>Budgets</ViewTitle>
      {settings ? (
        <BudgetsForm settings={settings} machines={machines} />
      ) : failed ? (
        <ErrorAlert title="Couldn't load budgets." onRetry={() => setAttempt((n) => n + 1)} />
      ) : (
        <LoadingRows count={4} />
      )}
    </div>
  );
}
