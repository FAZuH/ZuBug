// /campaigns: the current one first with Stop or Resume, then the prepared one
// with Start, Edit and Discard, then the past ones.
import { useState } from "react";

import { InlineConfirm } from "@/components/inline-confirm";
import { ErrorAlert, LoadingRows, ViewTitle } from "@/components/shared";
import { Badge } from "@/components/ui/badge";
import { Button, buttonVariants } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import {
  discardCampaign,
  resumeCampaign,
  startCampaign,
  stopCampaign,
} from "@/lib/campaigns-api";
import {
  CAMPAIGN_STATUS_LABELS,
  budgetUsageLine,
  campaignButtons,
  currentCampaign,
  hasPreparedCampaign,
  newCampaignButton,
  orderedCampaigns,
  stopCauseWords,
  stopScopeWords,
  type Campaign,
  type CampaignStatus,
} from "@/lib/campaigns";
import { enc } from "@/lib/api";
import { Link } from "@/lib/router";
import { cn } from "@/lib/utils";
import { campaignDetailStore, campaignsStore, useCampaignDetail, useCampaigns } from "./data";

function statusClass(status: CampaignStatus): string {
  switch (status) {
    case "running":
      return "border-emerald-500/40 bg-emerald-500/15 text-emerald-300";
    case "prepared":
      return "border-amber-500/40 bg-amber-500/15 text-amber-300";
    case "stopped":
      return "border-red-500/40 bg-red-500/15 text-red-300";
    default:
      return "border-zinc-600/60 bg-zinc-500/10 text-muted-foreground";
  }
}

function StatusBadge({ status }: { status: CampaignStatus }) {
  return (
    <Badge variant="outline" className={cn("font-mono text-[11px] whitespace-normal", statusClass(status))}>
      {CAMPAIGN_STATUS_LABELS[status]}
    </Badge>
  );
}

function CampaignLink({ campaign }: { campaign: Campaign }) {
  return (
    <Link
      to={"/campaigns/" + enc(campaign.id)}
      className="font-mono text-sm break-all text-primary underline-offset-2 hover:underline pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center"
    >
      {campaign.id}
    </Link>
  );
}

function ProgramLine({ campaign }: { campaign: Campaign }) {
  if (campaign.programs.length === 0) return null;
  return <p className="font-mono text-xs break-all text-muted-foreground">{campaign.programs.join(" · ")}</p>;
}

function CurrentCampaignCard({ campaign }: { campaign: Campaign }) {
  const detail = useCampaignDetail(campaign.id);
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState("");
  const buttons = campaignButtons(campaign.status, busy);

  async function act(run: () => Promise<{ kind: "ok" } | { kind: "failed"; message: string }>) {
    setBusy(true);
    setError("");
    try {
      const result = await run();
      setConfirming(false);
      if (result.kind === "failed") setError(result.message);
      void campaignsStore.refresh();
      void campaignDetailStore(campaign.id).refresh();
    } finally {
      setBusy(false);
    }
  }

  return (
    <article aria-label={"Campaign " + campaign.id} className="space-y-3 rounded-lg border bg-card p-4">
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
        <div className="flex flex-wrap items-center gap-2">
          <CampaignLink campaign={campaign} />
          <StatusBadge status={campaign.status} />
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {buttons.resume.visible && (
            <Button
              type="button"
              disabled={buttons.resume.disabled}
              onClick={() => void act(() => resumeCampaign(campaign.id))}
              className="pointer-coarse:min-h-11"
            >
              Resume
            </Button>
          )}
          {buttons.stop.visible && !confirming && (
            <Button
              type="button"
              variant="destructive"
              disabled={buttons.stop.disabled}
              onClick={() => setConfirming(true)}
              className="pointer-coarse:min-h-11"
            >
              Stop
            </Button>
          )}
        </div>
      </div>
      <ProgramLine campaign={campaign} />
      {confirming && (
        <InlineConfirm
          question="Stop this campaign now?"
          confirmLabel="Stop now"
          busy={busy}
          busyLabel="Stopping…"
          onConfirm={() => void act(() => stopCampaign(campaign.id))}
          onCancel={() => setConfirming(false)}
        />
      )}
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      {detail.data ? (
        <div className="space-y-2">
          {detail.data.limits.length > 0 && (
            <ul aria-label="Limits" className="space-y-1">
              {detail.data.limits.map((limit, i) => (
                <li key={limit.scope + (limit.machine ?? "") + limit.budget + i} className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5 text-sm">
                  <span className="font-mono text-[11px] uppercase tracking-[0.1em] text-muted-foreground">
                    {limit.scope === "fleet" ? "Fleet" : limit.machine}
                  </span>
                  <span className="tabular-nums [overflow-wrap:anywhere]">
                    {budgetUsageLine(limit.budget, limit.used, limit.limit)}
                  </span>
                </li>
              ))}
            </ul>
          )}
          {detail.data.stops.length > 0 && (
            <ul aria-label="Stops" className="divide-y divide-border rounded-md border">
              {detail.data.stops.map((stop, i) => (
                <li key={stop.scope + (stop.machine ?? "") + stop.cause + stop.budget + i} className="p-2 text-sm">
                  <span className="font-mono text-[11px] uppercase tracking-[0.1em] text-muted-foreground">
                    {stopScopeWords(stop)}
                  </span>
                  <span className="ml-2">{stopCauseWords(stop)}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
      ) : detail.error ? (
        <p role="alert" className="text-sm text-destructive">
          {detail.error}
        </p>
      ) : (
        <Skeleton className="h-6 w-full max-w-72" />
      )}
      {detail.error && detail.data && (
        <p role="alert" className="text-sm text-destructive">
          {detail.error}
        </p>
      )}
    </article>
  );
}

function PreparedCampaignCard({ campaign }: { campaign: Campaign }) {
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState("");
  const buttons = campaignButtons(campaign.status, busy);

  async function act(run: () => Promise<{ kind: "ok" } | { kind: "failed"; message: string }>) {
    setBusy(true);
    setError("");
    try {
      const result = await run();
      setConfirming(false);
      if (result.kind === "failed") setError(result.message);
      void campaignsStore.refresh();
    } finally {
      setBusy(false);
    }
  }

  return (
    <article aria-label={"Campaign " + campaign.id} className="space-y-3 rounded-lg border bg-card p-4">
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
        <div className="flex flex-wrap items-center gap-2">
          <CampaignLink campaign={campaign} />
          <StatusBadge status={campaign.status} />
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {buttons.start.visible && (
            <Button
              type="button"
              disabled={buttons.start.disabled}
              onClick={() => void act(() => startCampaign(campaign.id))}
              className="pointer-coarse:min-h-11"
            >
              Start
            </Button>
          )}
          {buttons.edit.visible && (
            <Link
              to={"/campaigns/" + enc(campaign.id)}
              aria-disabled={buttons.edit.disabled || undefined}
              onClick={(e) => {
                if (buttons.edit.disabled) e.preventDefault();
              }}
              className={cn(
                buttonVariants({ variant: "outline", size: "default" }),
                buttons.edit.disabled && "pointer-events-none opacity-50",
                "pointer-coarse:min-h-11",
              )}
            >
              Edit
            </Link>
          )}
          {buttons.discard.visible && !confirming && (
            <Button
              type="button"
              variant="outline"
              disabled={buttons.discard.disabled}
              onClick={() => setConfirming(true)}
              className="pointer-coarse:min-h-11"
            >
              Discard
            </Button>
          )}
        </div>
      </div>
      <ProgramLine campaign={campaign} />
      {confirming && (
        <InlineConfirm
          question="Discard this prepared campaign?"
          confirmLabel="Discard"
          busy={busy}
          busyLabel="Discarding…"
          onConfirm={() => void act(() => discardCampaign(campaign.id))}
          onCancel={() => setConfirming(false)}
        />
      )}
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
    </article>
  );
}

function PastCampaignCard({ campaign }: { campaign: Campaign }) {
  return (
    <article aria-label={"Campaign " + campaign.id} className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-lg border bg-card p-3">
      <CampaignLink campaign={campaign} />
      <StatusBadge status={campaign.status} />
      <ProgramLine campaign={campaign} />
    </article>
  );
}

export function CampaignsView() {
  const campaigns = useCampaigns();
  const list = campaigns.data ?? [];
  const ordered = orderedCampaigns(list);
  const current = currentCampaign(list);
  const prepared = list.find((campaign) => campaign.status === "prepared") ?? null;
  const past = ordered.filter((campaign) => campaign.status === "ended");
  const newButton = newCampaignButton(hasPreparedCampaign(list), false);

  const refresh = () => void campaignsStore.refresh();

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-3">
        <ViewTitle>Campaigns</ViewTitle>
        <div className="flex flex-wrap items-center gap-2">
          <Link
            to="/campaigns/budgets"
            className={cn(buttonVariants({ variant: "outline", size: "sm" }), "pointer-coarse:min-h-11")}
          >
            Budgets
          </Link>
          {newButton.visible && (
            <Link
              to="/campaigns/new"
              aria-disabled={newButton.disabled || undefined}
              onClick={(e) => {
                if (newButton.disabled) e.preventDefault();
              }}
              className={cn(
                buttonVariants({ variant: "default", size: "sm" }),
                newButton.disabled && "pointer-events-none opacity-50",
                "pointer-coarse:min-h-11",
              )}
            >
              New campaign
            </Link>
          )}
        </div>
      </div>

      {campaigns.data === null && campaigns.error ? (
        <ErrorAlert title="Couldn't load campaigns." onRetry={refresh} />
      ) : campaigns.data === null ? (
        <LoadingRows />
      ) : (
        <>
          {campaigns.error && (
            <p role="alert" className="text-sm text-destructive">
              {campaigns.error}
            </p>
          )}
          {ordered.length === 0 ? (
            <p className="text-sm text-muted-foreground">No campaigns.</p>
          ) : (
            <div className="space-y-3">
              {current && <CurrentCampaignCard key={current.id} campaign={current} />}
              {prepared && <PreparedCampaignCard key={prepared.id} campaign={prepared} />}
              {past.map((campaign) => (
                <PastCampaignCard key={campaign.id} campaign={campaign} />
              ))}
            </div>
          )}
        </>
      )}
    </div>
  );
}
