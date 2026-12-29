// /campaigns: the current one first with Stop or Resume, then the prepared one
// with Start, Edit and Discard, then the past ones.
import type { ReactNode } from "react";

import { ErrorAlert, ErrorText, LoadingRows, ViewTitle } from "@/components/shared";
import { buttonVariants } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { enc } from "@/lib/api";
import { currentCampaign, orderedCampaigns, type Campaign, type CampaignDetail } from "@/lib/campaigns";
import { Link } from "@/lib/router";
import { cn } from "@/lib/utils";
import { useMachines } from "@/views/machines/data";
import type { Resource } from "@/views/overview/resource-store";
import { campaignsStore, useCampaignDetail, useCampaigns } from "./data";
import { CampaignHeader, Limits, MachineStops, StatusBadge, Stops } from "./parts";

const CARD = "space-y-3 rounded-lg border bg-card p-4";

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

function CardDetail({ detail, leading }: { detail: Resource<CampaignDetail>; leading?: ReactNode }) {
  return (
    <>
      {detail.error && <ErrorText>{detail.error}</ErrorText>}
      {detail.data ? (
        <>
          {leading}
          <Limits limits={detail.data.limits} usage={detail.data.usage} />
        </>
      ) : (
        !detail.error && <Skeleton className="h-6 w-full max-w-72" />
      )}
    </>
  );
}

function CurrentCard({ campaign }: { campaign: Campaign }) {
  const detail = useCampaignDetail(campaign.id);
  const machines = useMachines();
  return (
    <article aria-label={"Campaign " + campaign.id} className={CARD}>
      <CampaignHeader campaign={campaign} title={<CampaignLink campaign={campaign} />} />
      <ProgramLine campaign={campaign} />
      <CardDetail
        detail={detail}
        leading={
          detail.data && (
            <>
              <Stops stops={detail.data.stops} />
              {campaign.status === "running" && <MachineStops machines={machines.data} />}
            </>
          )
        }
      />
    </article>
  );
}

export function PreparedCard({ campaign, detail }: { campaign: Campaign; detail: Resource<CampaignDetail> }) {
  return (
    <article key={campaign.id} aria-label={"Campaign " + campaign.id} className={CARD}>
      <CampaignHeader campaign={campaign} title={<CampaignLink campaign={campaign} />} edit />
      <ProgramLine campaign={campaign} />
      <CardDetail detail={detail} />
    </article>
  );
}

function PreparedCardLive({ campaign }: { campaign: Campaign }) {
  return <PreparedCard campaign={campaign} detail={useCampaignDetail(campaign.id)} />;
}

export function PastCard({ campaign, detail }: { campaign: Campaign; detail: Resource<CampaignDetail> }) {
  return (
    <article key={campaign.id} aria-label={"Campaign " + campaign.id} className="space-y-3 rounded-lg border bg-card px-4 py-3">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <CampaignLink campaign={campaign} />
        <StatusBadge status={campaign.status} />
        <ProgramLine campaign={campaign} />
      </div>
      <CardDetail detail={detail} />
    </article>
  );
}

function PastCardLive({ campaign }: { campaign: Campaign }) {
  return <PastCard campaign={campaign} detail={useCampaignDetail(campaign.id)} />;
}

export interface CampaignsBoardProps {
  data: Campaign[] | null;
  error: string;
  onRetry: () => void;
  currentCard?: ReactNode;
}

export function CampaignsBoard({ data, error, onRetry, currentCard }: CampaignsBoardProps) {
  const list = data ?? [];
  const prepared = list.find((campaign) => campaign.status === "prepared") ?? null;
  const past = orderedCampaigns(list).filter((campaign) => campaign.status === "ended");

  return (
    <div className="max-w-3xl space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-3">
        <ViewTitle>Campaigns</ViewTitle>
        <div className="flex flex-wrap items-center gap-2">
          <Link
            to="/campaigns/budgets"
            className={cn(buttonVariants({ variant: "outline", size: "sm" }), "pointer-coarse:min-h-11")}
          >
            Budgets
          </Link>
          {data !== null && !prepared && (
            <Link to="/campaigns/new" className={cn(buttonVariants({ size: "sm" }), "pointer-coarse:min-h-11")}>
              New campaign
            </Link>
          )}
        </div>
      </div>

      {data === null && error ? (
        <ErrorAlert title="Couldn't load campaigns." onRetry={onRetry} />
      ) : data === null ? (
        <LoadingRows />
      ) : (
        <>
          {error && <ErrorText>{error}</ErrorText>}
          {list.length === 0 ? (
            <p className="text-sm text-muted-foreground">No campaigns.</p>
          ) : (
            <div className="space-y-3">
              {currentCard}
              {prepared && <PreparedCardLive key={prepared.id} campaign={prepared} />}
              {past.map((campaign) => (
                <PastCardLive key={campaign.id} campaign={campaign} />
              ))}
            </div>
          )}
        </>
      )}
    </div>
  );
}

export function CampaignsView() {
  const campaigns = useCampaigns();
  const current = currentCampaign(campaigns.data ?? []);
  return (
    <CampaignsBoard
      data={campaigns.data}
      error={campaigns.error}
      onRetry={() => void campaignsStore.refresh()}
      currentCard={current ? <CurrentCard key={current.id} campaign={current} /> : null}
    />
  );
}
