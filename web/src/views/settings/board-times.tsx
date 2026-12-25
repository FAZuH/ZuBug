// The "Board times" box of the Settings page. A server without the route has no box.
import { useEffect, useRef, useState, type FormEvent } from "react";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  draftOf,
  loadTimes,
  parseDraft,
  saveTimes,
  singleFlight,
  TIME_FIELDS,
  type BoardTimes,
  type TimeDraft,
  type TimeField,
  type TimeKey,
} from "@/lib/board-times";

const GROUPS = ["Claims", "Blocks"] as const;

function Field({ field, value, error, onChange }: { field: TimeField; value: string; error?: string; onChange: (value: string) => void }) {
  const id = "time-" + field.key;
  return (
    <div className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4">
      <label htmlFor={id} className="text-sm font-semibold">
        {field.label}
      </label>
      <p id={id + "-hint"} className="col-start-1 text-[13px] text-muted-foreground">
        {field.min} to {field.max}.{field.more}
      </p>
      <div className="col-start-2 row-span-2 row-start-1 flex w-32 items-center gap-2 text-sm">
        <Input
          id={id}
          type="number"
          inputMode="numeric"
          min={field.min}
          max={field.max}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          aria-invalid={error ? true : undefined}
          aria-describedby={id + "-hint" + (error ? " " + id + "-error" : "")}
          className="w-[72px] shrink-0 pointer-coarse:h-11"
        />
        {field.unit}
      </div>
      {error && (
        <p id={id + "-error"} role="alert" className="col-span-2 mt-1 text-[13px] text-destructive">
          {error}
        </p>
      )}
    </div>
  );
}

export function BoardTimesSection() {
  const [draft, setDraft] = useState<TimeDraft | null>(null);
  const [loadFailed, setLoadFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [errors, setErrors] = useState<Partial<Record<TimeKey, string>>>({});
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [saveError, setSaveError] = useState("");
  const sendRef = useRef<((times: BoardTimes) => Promise<void>) | null>(null);

  useEffect(() => {
    const ac = new AbortController();
    loadTimes(ac.signal).then(
      (times) => {
        setLoadFailed(false);
        setDraft(times && draftOf(times));
      },
      () => {
        if (!ac.signal.aborted) setLoadFailed(true);
      },
    );
    return () => ac.abort();
  }, [attempt]);

  function change(key: TimeKey, value: string) {
    setDraft((old) => old && { ...old, [key]: value });
    setErrors(({ [key]: _, ...rest }) => rest);
    setSaved(false);
    setSaveError("");
  }

  async function save(e: FormEvent) {
    e.preventDefault();
    if (!draft) return;
    const parsed = parseDraft(draft);
    setErrors(parsed.errors);
    setSaved(false);
    setSaveError("");
    if (!parsed.times) return;
    setSaving(true);
    const send = sendRef.current ?? (sendRef.current = singleFlight(async (times: BoardTimes) => {
      try {
        setDraft(draftOf(await saveTimes(times)));
        setSaved(true);
      } catch (error) {
        // fetch throws a TypeError when the server was not reached.
        setSaveError(error instanceof TypeError || !(error instanceof Error) ? "Could not reach the server." : error.message);
      } finally {
        setSaving(false);
      }
    }));
    await send(parsed.times);
  }

  if (!draft && !loadFailed) return null;

  return (
    <section aria-labelledby="board-times-title" className="max-w-xl space-y-3 rounded-lg border bg-card p-5">
      <h2 id="board-times-title" className="text-base font-semibold">
        Board times
      </h2>
      {!draft ? (
        <>
          <p role="alert" className="text-sm text-destructive">
            Couldn't load the board times.
          </p>
          <Button type="button" variant="outline" className="pointer-coarse:min-h-11" onClick={() => setAttempt((n) => n + 1)}>
            Retry
          </Button>
        </>
      ) : (
        <form noValidate onSubmit={save} className="space-y-4">
          <p className="text-sm text-muted-foreground">For every machine. A change reaches them within 5 minutes.</p>
          {GROUPS.map((group) => (
            <fieldset key={group} disabled={saving} className="min-w-0 space-y-3">
              <legend className="mb-2 font-pixel text-[11px] leading-[14px] text-muted-foreground">{group}</legend>
              {TIME_FIELDS.filter((f) => f.group === group).map((field) => (
                <Field key={field.key} field={field} value={draft[field.key]} error={errors[field.key]} onChange={(v) => change(field.key, v)} />
              ))}
            </fieldset>
          ))}
          <p className="text-sm text-muted-foreground">Claims and blocks that are already running keep their end time.</p>
          <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
            <Button type="submit" disabled={saving} className="max-sm:w-full pointer-coarse:min-h-11">
              {saving ? "Saving…" : "Save times"}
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
      )}
    </section>
  );
}
