// The "Reviewers" box on a finding page, admin only: who is assigned, assign
// an enabled reviewer, take back, and a short history. A server without the
// accounts or assignment routes answers 404 and the box hides quietly.
import { useEffect, useState } from "react";

import { Eyebrow } from "@/components/shared";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  assignReviewer,
  loadAccounts,
  loadAssignments,
  removeAssignment,
  type Account,
  type Assignment,
} from "@/lib/accounts-api";
import type { FindingRef } from "@/lib/review";

function shortTime(ts: string): string {
  return ts ? ts.slice(0, 16).replace("T", " ") : "";
}

export function ReviewersSection({ finding }: { finding: FindingRef }) {
  const [accounts, setAccounts] = useState<Account[] | null>(null);
  const [assignments, setAssignments] = useState<Assignment[] | null>(null);
  const [missing, setMissing] = useState(false);
  const [error, setError] = useState("");
  const [tick, setTick] = useState(0);
  const [chosen, setChosen] = useState("");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<{ ok: boolean; text: string } | null>(null);

  useEffect(() => {
    const ctrl = new AbortController();
    setError("");
    Promise.all([loadAccounts(ctrl.signal), loadAssignments(finding, ctrl.signal)]).then(
      ([accountList, assignmentList]) => {
        if (ctrl.signal.aborted) return;
        if (accountList === null || assignmentList === null) {
          setMissing(true);
          return;
        }
        setAccounts(accountList);
        setAssignments(assignmentList);
      },
      (e) => {
        if (!ctrl.signal.aborted) setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => ctrl.abort();
  }, [finding.platform, finding.handle, finding.slug, tick]);

  if (missing) return null;

  if (error && (accounts === null || assignments === null)) {
    return (
      <section aria-labelledby="reviewers-title" className="max-w-xl space-y-3 rounded-lg border bg-card p-5">
        <h2 id="reviewers-title" className="text-base font-semibold">
          Reviewers
        </h2>
        <p role="alert" className="text-sm text-destructive">
          Couldn't load reviewers.
        </p>
        <Button type="button" variant="outline" className="pointer-coarse:min-h-11" onClick={() => setTick((n) => n + 1)}>
          Retry
        </Button>
      </section>
    );
  }

  if (accounts === null || assignments === null) {
    return (
      <section aria-labelledby="reviewers-title" className="max-w-xl space-y-3 rounded-lg border bg-card p-5">
        <h2 id="reviewers-title" className="text-base font-semibold">
          Reviewers
        </h2>
        <p className="text-sm text-muted-foreground">Loading reviewers…</p>
      </section>
    );
  }

  const active = assignments.filter((a) => a.removedAt === null);
  const history = assignments
    .filter((a) => a.removedAt !== null)
    .slice()
    .sort((a, b) => (b.removedAt ?? "").localeCompare(a.removedAt ?? ""))
    .slice(0, 5);
  const available = accounts.filter(
    (a) => a.role === "reviewer" && !a.disabled && !active.some((x) => x.name === a.name),
  );

  async function assign() {
    if (!chosen) return;
    const name = chosen;
    setBusy(true);
    setNotice(null);
    try {
      const result = await assignReviewer(finding, name);
      if (result.kind === "ok") {
        setAssignments(result.assignments);
        setChosen("");
        setNotice({ ok: true, text: `Assigned ${name}.` });
      } else {
        setNotice({ ok: false, text: result.message });
      }
    } finally {
      setBusy(false);
    }
  }

  async function takeBack(name: string) {
    setBusy(true);
    setNotice(null);
    try {
      const result = await removeAssignment(finding, name);
      if (result.kind === "ok") {
        setAssignments(result.assignments);
        setNotice({ ok: true, text: `Took the finding back from ${name}.` });
      } else {
        setNotice({ ok: false, text: result.message });
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <section aria-labelledby="reviewers-title" className="max-w-xl space-y-4 rounded-lg border bg-card p-5">
      <div>
        <h2 id="reviewers-title" className="text-base font-semibold">
          Reviewers
        </h2>
        <p className="mt-1 text-sm text-muted-foreground">
          Reviewers see only the findings assigned to them. Taking one back stops access from the next request.
        </p>
      </div>

      {active.length === 0 ? (
        <p className="text-sm text-muted-foreground">No reviewers are assigned.</p>
      ) : (
        <ul aria-label="Assigned reviewers" className="divide-y divide-border rounded-md border">
          {active.map((a) => (
            <li key={a.name} className="flex flex-col gap-2 p-3 sm:flex-row sm:items-center sm:justify-between">
              <div className="min-w-0">
                <span className="font-mono text-sm break-all">{a.name}</span>
                <p className="text-xs text-muted-foreground">
                  Assigned {shortTime(a.assignedAt) || "unknown"} by {a.assignedBy || "unknown"}
                </p>
              </div>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                aria-label={"Take back " + a.name}
                onClick={() => void takeBack(a.name)}
                className="w-fit"
              >
                Take back
              </Button>
            </li>
          ))}
        </ul>
      )}

      {available.length > 0 ? (
        <div className="flex flex-wrap items-end gap-2">
          <div className="min-w-0 flex-1 space-y-1.5 sm:flex-none">
            <label htmlFor="assign-reviewer" className="text-sm font-medium">
              Assign a reviewer
            </label>
            <Select value={chosen || undefined} onValueChange={setChosen}>
              <SelectTrigger id="assign-reviewer" className="w-full sm:w-56" aria-label="Reviewer to assign">
                <SelectValue placeholder="Choose a reviewer" />
              </SelectTrigger>
              <SelectContent>
                {available.map((a) => (
                  <SelectItem key={a.name} value={a.name}>
                    {a.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
          <Button type="button" size="sm" disabled={!chosen || busy} onClick={() => void assign()} className="pointer-coarse:min-h-11">
            {busy ? "Working…" : "Assign"}
          </Button>
        </div>
      ) : (
        <p className="text-sm text-muted-foreground">
          {accounts.some((a) => a.role === "reviewer")
            ? "No enabled reviewer is free to assign. Add or enable one in Settings."
            : "No reviewer accounts yet. Add one in Settings."}
        </p>
      )}

      {notice && (
        <p role={notice.ok ? "status" : "alert"} className={notice.ok ? "text-sm text-muted-foreground" : "text-sm text-destructive"}>
          {notice.text}
        </p>
      )}

      {history.length > 0 && (
        <div className="space-y-1.5">
          <Eyebrow>History</Eyebrow>
          <ul aria-label="Assignment history" className="divide-y divide-border rounded-md border text-xs text-muted-foreground">
            {history.map((a, i) => (
              <li key={`${a.name}-${a.assignedAt}-${i}`} className="flex flex-col gap-0.5 p-2.5 [overflow-wrap:anywhere]">
                <span className="font-mono text-foreground">{a.name}</span>
                <span>
                  Assigned {shortTime(a.assignedAt) || "unknown"} by {a.assignedBy || "unknown"} · taken back{" "}
                  {shortTime(a.removedAt ?? "") || "unknown"} by {a.removedBy || "unknown"}
                </span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </section>
  );
}
