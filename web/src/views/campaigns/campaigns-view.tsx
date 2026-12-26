// /campaigns: the current one first with Stop or Resume, then the prepared one
// with Start, Edit and Discard, then the past ones.
import { ErrorAlert, LoadingRows, ViewTitle } from "@/components/shared";
import { buttonVariants } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { enc } from "@/lib/api";
import { currentCampaign, orderedCampaigns, type Campaign } from "@/lib/campaigns";
import { Link } from "@/lib/router";
import { cn } from "@/lib/utils";
import { campaignsStore, useCampaignDetail, useCampaigns } from "./data";
import { CampaignHeader, Limits, StatusBadge, Stops } from "./parts";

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

function CurrentCard({ campaign }: { campaign: Campaign }) {
  const detail = useCampaignDetail(campaign.id);
  return (
    <article aria-label={"Campaign " + campaign.id} className={CARD}>
      <CampaignHeader campaign={campaign} title={<CampaignLink campaign={campaign} />} />
      <ProgramLine campaign={campaign} />
      {detail.error && (
        <p role="alert" className="text-sm text-destructive">
          {detail.error}
        </p>
      )}
      {detail.data ? (
        <>
          <Stops stops={detail.data.stops} />
          <Limits limits={detail.data.limits} />
        </>
      ) : (
        !detail.error && <Skeleton className="h-6 w-full max-w-72" />
      )}
    </article>
  );
}

export function CampaignsView() {
  const campaigns = useCampaigns();
  const list = campaigns.data ?? [];
  const current = currentCampaign(list);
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
          {campaigns.data !== null && !prepared && (
            <Link to="/campaigns/new" className={cn(buttonVariants({ size: "sm" }), "pointer-coarse:min-h-11")}>
              New campaign
            </Link>
          )}
        </div>
      </div>

      {campaigns.data === null && campaigns.error ? (
        <ErrorAlert title="Couldn't load campaigns." onRetry={() => void campaignsStore.refresh()} />
      ) : campaigns.data === null ? (
        <LoadingRows />
      ) : (
        <>
          {campaigns.error && (
            <p role="alert" className="text-sm text-destructive">
              {campaigns.error}
            </p>
          )}
          {list.length === 0 ? (
            <p className="text-sm text-muted-foreground">No campaigns.</p>
          ) : (
            <div className="space-y-3">
              {current && <CurrentCard key={current.id} campaign={current} />}
              {prepared && (
                <article key={prepared.id} aria-label={"Campaign " + prepared.id} className={CARD}>
                  <CampaignHeader campaign={prepared} title={<CampaignLink campaign={prepared} />} edit />
                  <ProgramLine campaign={prepared} />
                </article>
              )}
              {past.map((campaign) => (
                <article
                  key={campaign.id}
                  aria-label={"Campaign " + campaign.id}
                  className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-lg border bg-card px-4 py-3"
                >
                  <CampaignLink campaign={campaign} />
                  <StatusBadge status={campaign.status} />
                  <ProgramLine campaign={campaign} />
                </article>
              ))}
            </div>
          )}
        </>
      )}
    </div>
  );
}
