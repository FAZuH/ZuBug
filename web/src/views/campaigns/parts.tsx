// What the campaign list and the campaign page both show.
import { useEffect, useState, type ReactNode } from "react";

import { Visible } from "@/components/exact-text";
import { InlineConfirm } from "@/components/inline-confirm";
import { ErrorText } from "@/components/shared";
import { Badge } from "@/components/ui/badge";
import { Button, buttonVariants } from "@/components/ui/button";
import { enc } from "@/lib/api";
import { discardCampaign, resumeCampaign, startCampaign, stopCampaign, type ActionResult } from "@/lib/campaigns-api";
import {
  BUDGET_NAMES,
  CAMPAIGN_STATUS_LABELS,
  budgetGroups,
  campaignButtons,
  formatBudgetAmount,
  stopWords,
  usageText,
  type BudgetKind,
  type Campaign,
  type CampaignStatus,
  type CampaignUsage,
  type Limit,
  type Stop,
} from "@/lib/campaigns";
import { machineStopWords, type Machine } from "@/lib/machines";
import { Link } from "@/lib/router";
import { cn } from "@/lib/utils";
import { campaignsStore, refreshCampaign, useCampaigns } from "./data";

const TOUCH = "pointer-coarse:min-h-11";

const STATUS_CLASS: Record<CampaignStatus, string> = {
  running: "border-emerald-500/40 bg-emerald-500/15 text-emerald-300",
  prepared: "border-amber-500/40 bg-amber-500/15 text-amber-300",
  stopped: "border-red-500/40 bg-red-500/15 text-red-300",
  ended: "border-zinc-600/60 bg-zinc-500/10 text-muted-foreground",
};

export function StatusBadge({ status }: { status: CampaignStatus }) {
  return (
    <Badge variant="outline" className={cn("font-mono text-[11px]", STATUS_CLASS[status])}>
      {CAMPAIGN_STATUS_LABELS[status]}
    </Badge>
  );
}

export function BackLink() {
  return (
    <Link
      to="/campaigns"
      className={cn(
        buttonVariants({ variant: "ghost", size: "sm" }),
        "-ml-3 text-muted-foreground hover:text-foreground",
        TOUCH,
      )}
    >
      ← Campaigns
    </Link>
  );
}

/** The title, the status and the buttons this state allows. */
export function CampaignHeader({
  campaign,
  title,
  edit = false,
  onDiscarded,
}: {
  campaign: Campaign;
  title: ReactNode;
  edit?: boolean;
  onDiscarded?: () => void;
}) {
  const campaigns = useCampaigns();
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState<"stop" | "discard" | null>(null);
  const [error, setError] = useState("");
  const buttons = campaignButtons(
    campaign.status,
    campaigns.data?.some((other) => other.status === "running" && other.id !== campaign.id),
  );
  const asked = confirming !== null && buttons[confirming] ? confirming : null;

  // A question or error from one state does not come back in a later one.
  useEffect(() => setConfirming(null), [campaign.status]);
  useEffect(() => setError(""), [campaign.status, buttons.startBlocked]);

  async function act(run: () => Promise<ActionResult>, discarding = false) {
    setBusy(true);
    setError("");
    const result = await run();
    const gone = discarding && result.kind === "ok";
    // Busy until the new state is on screen, so no out-of-date button can be pressed.
    await (gone ? campaignsStore.refresh() : refreshCampaign(campaign.id));
    setConfirming(null);
    setBusy(false);
    if (result.kind === "failed") setError(result.message);
    else if (gone) onDiscarded?.();
  }

  return (
    <div className="space-y-2">
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
        <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
          {title}
          <StatusBadge status={campaign.status} />
        </div>
        {!asked && (
          <div className="flex flex-wrap items-center gap-2">
            {buttons.start && (
              <Button
                type="button"
                disabled={busy || buttons.startBlocked}
                onClick={() => void act(() => startCampaign(campaign.id))}
                className={TOUCH}
              >
                Start
              </Button>
            )}
            {buttons.resume && (
              <Button type="button" disabled={busy} onClick={() => void act(() => resumeCampaign(campaign.id))} className={TOUCH}>
                Resume
              </Button>
            )}
            {buttons.stop && (
              <Button type="button" variant="destructive" disabled={busy} onClick={() => setConfirming("stop")} className={TOUCH}>
                Stop
              </Button>
            )}
            {edit && (
              <Link to={"/campaigns/" + enc(campaign.id)} className={cn(buttonVariants({ variant: "outline" }), TOUCH)}>
                Edit
              </Link>
            )}
            {buttons.discard && (
              <Button type="button" variant="outline" disabled={busy} onClick={() => setConfirming("discard")} className={TOUCH}>
                Discard
              </Button>
            )}
          </div>
        )}
      </div>
      {asked === "stop" && (
        <InlineConfirm
          question="Stop this campaign now?"
          confirmLabel="Stop now"
          busy={busy}
          busyLabel="Stopping…"
          onConfirm={() => void act(() => stopCampaign(campaign.id))}
          onCancel={() => setConfirming(null)}
        />
      )}
      {asked === "discard" && (
        <InlineConfirm
          question="Discard this prepared campaign?"
          confirmLabel="Discard"
          busy={busy}
          busyLabel="Discarding…"
          onConfirm={() => void act(() => discardCampaign(campaign.id), true)}
          onCancel={() => setConfirming(null)}
        />
      )}
      {error && <ErrorText>{error}</ErrorText>}
    </div>
  );
}

export function Stops({ stops }: { stops: Stop[] }) {
  if (stops.length === 0) return null;
  return (
    <ul aria-label="Stops" className="space-y-1">
      {stops.map((stop) => (
        <li
          key={[stop.scope, stop.machine, stop.cause, stop.budget].join(" ")}
          className="rounded-md border border-red-500/40 bg-red-500/10 px-3 py-2 text-sm text-red-300 [overflow-wrap:anywhere]"
        >
          {stopWords(stop)}
        </li>
      ))}
    </ul>
  );
}

export function MachineStops({ machines }: { machines: Machine[] | null }) {
  const stopped = (machines ?? []).flatMap((machine) => (machine.stop ? [{ machine, stop: machine.stop }] : []));
  if (stopped.length === 0) return null;
  return (
    <ul aria-label="Machine stops" className="space-y-1 text-sm text-red-300">
      {stopped.map(({ machine, stop }) => (
        <li key={machine.name} className="[overflow-wrap:anywhere]">
          <Visible text={machine.name} />: {machineStopWords(stop)}
        </li>
      ))}
    </ul>
  );
}

// One column per kind from md up, so a machine's budget sits under the fleet's.
const COLUMN: Record<BudgetKind, string> = {
  time_seconds: "md:col-start-1",
  tokens: "md:col-start-2",
  findings: "md:col-start-3",
  subagents: "md:col-start-4",
};

function Meter({ limit }: { limit: Limit }) {
  // Using every subagent slot is normal; the other budgets stop the campaign.
  const reached = limit.budget !== "subagents" && limit.used >= limit.limit;
  return (
    <div className={cn("min-w-0 space-y-1", COLUMN[limit.budget])}>
      <dt className="text-[11px] text-muted-foreground">{BUDGET_NAMES[limit.budget]}</dt>
      <dd className={cn("text-sm tabular-nums [overflow-wrap:anywhere]", reached && "text-red-300")}>
        {usageText(limit)}
        {limit.mode && <span className="ml-1 text-[11px] text-muted-foreground">{limit.mode}</span>}
      </dd>
      <div aria-hidden="true" className="h-0.5 bg-zinc-800">
        <div
          className={cn("h-full", reached ? "bg-red-400" : "bg-primary")}
          style={{ width: Math.min(100, (limit.used / limit.limit) * 100) + "%" }}
        />
      </div>
    </div>
  );
}

function UsageValue({ budget, used }: { budget: BudgetKind; used: number }) {
  return (
    <div className={cn("min-w-0 space-y-1", COLUMN[budget])}>
      <dt className="text-[11px] text-muted-foreground">{BUDGET_NAMES[budget]}</dt>
      <dd className="text-sm tabular-nums [overflow-wrap:anywhere]">{formatBudgetAmount(budget, used)}</dd>
    </div>
  );
}

export function Limits({ limits, usage }: { limits: Limit[]; usage?: CampaignUsage }) {
  const groups = budgetGroups(limits, usage);
  if (groups.length === 0) return null;
  return (
    <ul aria-label="Limits and usage" className="space-y-4">
      {groups.map((group) => (
        <li key={group.key} className="grid gap-x-4 gap-y-2 sm:grid-cols-[7rem_minmax(0,1fr)]">
          <span className="font-mono text-xs break-all text-muted-foreground">{group.scope}</span>
          <dl className="grid grid-cols-2 gap-x-4 gap-y-3 md:grid-cols-4">
            {group.entries.map((entry) =>
              entry.limit ? (
                <Meter key={entry.budget} limit={entry.limit} />
              ) : (
                <UsageValue key={entry.budget} budget={entry.budget} used={entry.used} />
              ),
            )}
          </dl>
        </li>
      ))}
    </ul>
  );
}
