import { useEffect, useState } from "react";

import { PageHeader } from "@/components/page-header";
import {
  ErrorAlert,
  Eyebrow,
  LoadingRows,
  SeverityBadge,
  findingStateClass,
  huntDate,
  huntSlug,
  huntStateClass,
  huntStateDot,
} from "@/components/shared";
import { Badge } from "@/components/ui/badge";
import { Card, CardContent, CardHeader } from "@/components/ui/card";
import { enc, getJSON, isAbortError, s, type AnyObj } from "@/lib/api";
import { plural } from "@/lib/format";
import { Link } from "@/lib/router";
import { cn } from "@/lib/utils";

function summary(overview: AnyObj): string {
  const count = (map: unknown, key: string) => Number((map as AnyObj | undefined)?.[key]) || 0;
  const ready = count(overview.findings_by_state, "reportable");
  const findings = count(overview.findings_by_state, "blocked");
  const hunts = count(overview.hunts_by_state, "blocked");
  const out: string[] = [];
  if (ready) out.push(plural(ready, "finding is", "findings are") + " ready to submit.");
  if (findings || hunts) {
    const what = [findings && plural(findings, "finding", "findings"), hunts && plural(hunts, "hunt", "hunts")];
    out.push(what.filter(Boolean).join(" and ") + (findings + hunts === 1 ? " is" : " are") + " blocked.");
  }
  return out.join(" ") || "Nothing is waiting for you.";
}

export function OverviewView() {
  const [overview, setOverview] = useState<AnyObj | null>(null);
  const [loadedAt, setLoadedAt] = useState(0);
  const [err, setErr] = useState("");
  const [reloadTick, setReloadTick] = useState(0);

  useEffect(() => {
    const ctrl = new AbortController();
    setErr("");
    getJSON("/api/overview", ctrl.signal)
      .then((d) => {
        setOverview(d);
        setLoadedAt(Date.now());
      })
      .catch((e) => {
        if (!isAbortError(e)) setErr(String(e));
      });
    return () => ctrl.abort();
  }, [reloadTick]);

  const retry = () => setReloadTick((t) => t + 1);
  const recentFindings = (overview?.recent_findings as AnyObj[] | undefined) ?? [];
  const recentHunts = (overview?.recent_hunts as AnyObj[] | undefined) ?? [];

  return (
    <div className="flex flex-col gap-6">
      <PageHeader
        title="Overview"
        sentence={overview ? summary(overview) : err ? "" : "Loading overview."}
        updatedAt={loadedAt}
        onRefresh={retry}
      />
      {err && (
        <ErrorAlert title={overview ? "Couldn't refresh the overview." : "Couldn't load the overview."} onRetry={retry}>
          <p>{overview ? "Showing the last loaded overview." : "Try again in a moment."}</p>
        </ErrorAlert>
      )}
      {overview === null ? (
        !err && <LoadingRows count={6} />
      ) : (
        <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
          <Card className="gap-0 py-0 shadow-none">
            <CardHeader className="pt-5">
              <Eyebrow>Recent findings</Eyebrow>
            </CardHeader>
            <CardContent className="pb-5">
              {recentFindings.length === 0 ? (
                <p className="text-sm text-muted-foreground">No findings yet.</p>
              ) : (
                <ul className="flex flex-col divide-y divide-border">
                  {recentFindings.map((f, i) => {
                    const sev = (f.severity as AnyObj | undefined) ?? {};
                    const to =
                      s(f.platform) && s(f.handle) && s(f.slug)
                        ? "/findings/" + enc(s(f.platform)) + "/" + enc(s(f.handle)) + "/" + enc(s(f.slug))
                        : "/findings";
                    return (
                      <li key={i} className="flex flex-col gap-1 py-2.5">
                        <Link to={to} className="min-w-0 font-medium break-all underline-offset-2 hover:text-primary hover:underline">
                          {s(f.title ?? f.slug) || "(untitled)"}
                        </Link>
                        <div className="flex flex-wrap items-center gap-2">
                          <SeverityBadge label={s(sev.label) || "-"} bucket={s(sev.bucket) || "unknown"} score={typeof sev.score === "number" ? sev.score.toFixed(1) : undefined} vector={s(sev.vector) || undefined} />
                          <Badge variant="outline" className={cn("font-mono text-[11px] whitespace-normal", findingStateClass(s(f.state)))}>
                            {s(f.state) || "-"}
                          </Badge>
                          {s(f.submitted) && (
                            <span className="font-mono text-[11px] text-muted-foreground">{s(f.submitted).slice(0, 10)}</span>
                          )}
                        </div>
                      </li>
                    );
                  })}
                </ul>
              )}
            </CardContent>
          </Card>
          <Card className="gap-0 py-0 shadow-none">
            <CardHeader className="pt-5">
              <Eyebrow>Recent hunts</Eyebrow>
            </CardHeader>
            <CardContent className="pb-5">
              {recentHunts.length === 0 ? (
                <p className="text-sm text-muted-foreground">No hunts yet.</p>
              ) : (
                <ul className="flex flex-col divide-y divide-border">
                  {recentHunts.map((h, i) => (
                    <li key={i} className="flex flex-col gap-1 py-2.5">
                      <Link
                        to={"/hunts?q=" + enc(huntSlug(h))}
                        className="min-w-0 font-medium break-all underline-offset-2 hover:text-primary hover:underline"
                      >
                        {s(h.id ?? h.name) || "(unnamed hunt)"}
                      </Link>
                      <div className="flex flex-wrap items-center gap-2">
                        <span className={cn("size-2 rounded-full", huntStateDot(s(h.state)))} aria-hidden="true" />
                        <Badge variant="outline" className={cn("font-mono text-[11px] whitespace-normal", huntStateClass(s(h.state)))}>
                          {s(h.state) || "-"}
                        </Badge>
                        {huntDate(h) && <span className="font-mono text-[11px] break-all text-muted-foreground">{huntDate(h)}</span>}
                        {s(h.asset) && <span className="font-mono text-[11px] break-all text-muted-foreground">{s(h.asset)}</span>}
                      </div>
                    </li>
                  ))}
                </ul>
              )}
            </CardContent>
          </Card>
        </div>
      )}
    </div>
  );
}
