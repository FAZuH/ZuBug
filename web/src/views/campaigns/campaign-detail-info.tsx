// What a campaign is doing: stops, machine stops, limits, counted findings and
// grants. Server text stays plain text; only finding refs are links.
import { useState } from "react";

import { ExactBlock, Visible } from "@/components/exact-text";
import { EYEBROW_CLASS, ErrorText } from "@/components/shared";
import { Button } from "@/components/ui/button";
import { revokeGrant } from "@/lib/campaigns-api";
import { budgetGroups, findingPath, type CampaignDetail, type Grant } from "@/lib/campaigns";
import type { Machine } from "@/lib/machines";
import { Link } from "@/lib/router";
import { cn } from "@/lib/utils";
import { refreshCampaign } from "./data";
import { Limits, MachineStops, Stops } from "./parts";

function Grants({ campaign, grants, revocable }: { campaign: string; grants: Grant[]; revocable: boolean }) {
  const [revoking, setRevoking] = useState<string | null>(null);
  const [error, setError] = useState("");

  async function revoke(grant: string) {
    setRevoking(grant);
    setError("");
    const result = await revokeGrant(campaign, grant);
    await refreshCampaign(campaign);
    setRevoking(null);
    if (result.kind === "failed") setError(result.message);
  }

  return (
    <section aria-label="Grants" className="space-y-2">
      <h2 className={EYEBROW_CLASS}>Grants</h2>
      <ul className="divide-y divide-border rounded-lg border bg-card">
        {grants.map((grant) => (
          <li key={grant.id} className="flex flex-col gap-2 p-3 sm:flex-row sm:items-start sm:justify-between sm:gap-4">
            <div className="min-w-0 flex-1 space-y-1">
              <p className="font-mono text-[11px] text-muted-foreground">
                <Visible text={grant.tool} exact />
              </p>
              <ExactBlock label="Target" text={grant.target} />
            </div>
            {revocable && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={revoking !== null}
                onClick={() => void revoke(grant.id)}
                className="shrink-0 pointer-coarse:min-h-11"
              >
                {revoking === grant.id ? "Revoking…" : "Revoke"}
              </Button>
            )}
          </li>
        ))}
      </ul>
      {error && <ErrorText>{error}</ErrorText>}
    </section>
  );
}

export function CampaignDetailInfo({
  detail,
  machines,
}: {
  detail: CampaignDetail;
  machines: Machine[] | null;
}) {
  const ended = detail.campaign.status === "ended";
  const running = detail.campaign.status === "running";
  const budgets = budgetGroups(detail.limits, detail.usage);
  return (
    <div className="space-y-5 empty:hidden">
      <Stops stops={detail.stops} />
      {running && <MachineStops machines={machines} />}
      {budgets.length > 0 && (
        <div className="rounded-lg border bg-card p-4">
          <Limits limits={detail.limits} usage={detail.usage} />
        </div>
      )}
      {detail.findings.length > 0 && (
        <section aria-label="Findings" className="space-y-2">
          <h2 className={EYEBROW_CLASS}>Findings</h2>
          <ul className="space-y-1">
            {detail.findings.map((ref) => {
              const to = findingPath(ref);
              const className =
                "font-mono text-xs break-all underline-offset-2 pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center";
              return (
                <li key={ref} className="min-w-0">
                  {to ? (
                    <Link to={to} className={cn(className, "text-primary hover:underline")}>
                      {ref}
                    </Link>
                  ) : (
                    <span className={className}>{ref}</span>
                  )}
                </li>
              );
            })}
          </ul>
        </section>
      )}
      {detail.grants.length > 0 && (
        <Grants campaign={detail.campaign.id} grants={detail.grants} revocable={!ended} />
      )}
    </div>
  );
}
