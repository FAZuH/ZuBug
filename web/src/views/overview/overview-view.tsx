// The first page of the morning: what waits, where the findings stand, whether
// anything happened, who is at it now and what is new.
import { useCallback } from "react";

import type { AnyObj } from "@/lib/api";
import { clock } from "@/lib/format";
import { refreshLive } from "@/lib/live";

import { ActivitySection } from "./activity";
import { findingsStore, overviewStore, useResource } from "./data";
import { FindingsBoard } from "./findings-board";
import { NeedsYou, type FindingCounts } from "./needs-you";
import { Notice } from "./notice";
import { RecentFindings, RecentHunts, Totals } from "./recent";
import { RightNow } from "./right-now";
import "./overview.css";

const obj = (v: unknown): AnyObj => (v && typeof v === "object" ? (v as AnyObj) : {});

export function OverviewView() {
  const overview = useResource(overviewStore);
  const findings = useResource(findingsStore);
  const refresh = useCallback(() => {
    void overviewStore.refresh();
    void findingsStore.refresh();
    void refreshLive();
  }, []);

  const data = overview.data;
  const list = findings.data?.findings ?? null;
  const byState = data ? (obj(data.findings_by_state) as Record<string, number>) : null;
  const inState = (state: string) =>
    list ? list.filter((f) => f.state === state).length : byState ? Number(byState[state]) || 0 : null;
  const counts: FindingCounts = {
    ready: inState("reportable"),
    blockedFindings: inState("blocked"),
    blockedHunts: data ? Number(obj(data.hunts_by_state).blocked) || 0 : null,
  };
  const loaded = [overview.at, findings.at].filter((at) => at > 0);

  return (
    <div className="flex flex-col gap-8">
      <NeedsYou
        counts={counts}
        settled={Boolean((data || overview.error) && (list || findings.error))}
        updatedAt={loaded.length ? Math.min(...loaded) : 0}
        onRefresh={refresh}
      />

      {overview.error && (
        <Notice
          onRetry={refresh}
          text={
            data
              ? "Couldn't refresh the overview. Showing data from " + clock(overview.at) + "."
              : "Couldn't load the overview. Blocked hunts, activity, recent lists and totals are missing."
          }
        />
      )}

      <FindingsBoard
        findings={list}
        total={findings.data?.total ?? 0}
        fallback={byState}
        error={findings.error}
        at={findings.at}
        onRetry={refresh}
      />

      <div className="ov-middle">
        <div className="flex min-w-0 flex-col">
          <ActivitySection series={data?.series} missing={data ? null : overview.error ? "failed" : "loading"} />
        </div>
        <div className="min-w-0">
          <RightNow />
        </div>
      </div>

      {data && (
        <>
          <div className="grid grid-cols-1 gap-8 min-[1180px]:grid-cols-2">
            <RecentFindings list={data.recent_findings} />
            <RecentHunts list={data.recent_hunts} />
          </div>
          <Totals totals={obj(data.totals)} />
        </>
      )}
    </div>
  );
}
