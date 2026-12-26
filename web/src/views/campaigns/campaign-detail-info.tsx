// The read-only half of a campaign detail: limits, stops, waiting, counted
// findings and grants. Server text stays plain text; only finding refs are links.
import { Button } from "@/components/ui/button";
import { budgetUsageLine, findingPath, stopCauseWords, stopScopeWords, type CampaignDetail } from "@/lib/campaigns";
import { Link } from "@/lib/router";

function stamp(ts: string): string {
  return ts ? ts.slice(0, 16).replace("T", " ") + " UTC" : "";
}

export function CampaignDetailInfo({
  detail,
  revoking,
  onRevoke,
}: {
  detail: CampaignDetail;
  revoking: string | null;
  onRevoke: (grantId: string) => void;
}) {
  return (
    <div className="space-y-6">
      {detail.limits.length > 0 && (
        <section aria-label="Limits" className="space-y-2">
          <h2 className="text-base font-semibold">Limits</h2>
          <ul className="divide-y divide-border rounded-md border">
            {detail.limits.map((limit, i) => (
              <li
                key={limit.scope + (limit.machine ?? "") + limit.budget + i}
                className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 p-3 text-sm"
              >
                <span className="font-mono text-[11px] uppercase tracking-[0.1em] text-muted-foreground">
                  {limit.scope === "fleet" ? "Fleet" : limit.machine}
                </span>
                <span className="min-w-0 tabular-nums [overflow-wrap:anywhere]">
                  {budgetUsageLine(limit.budget, limit.used, limit.limit)}
                </span>
              </li>
            ))}
          </ul>
        </section>
      )}

      {detail.stops.length > 0 && (
        <section aria-label="Stops" className="space-y-2">
          <h2 className="text-base font-semibold">Stops</h2>
          <ul className="divide-y divide-border rounded-md border">
            {detail.stops.map((stop, i) => (
              <li key={stop.scope + (stop.machine ?? "") + stop.cause + stop.budget + i} className="p-3 text-sm">
                <span className="font-mono text-[11px] uppercase tracking-[0.1em] text-muted-foreground">
                  {stopScopeWords(stop)}
                </span>
                <span className="ml-2">{stopCauseWords(stop)}</span>
              </li>
            ))}
          </ul>
        </section>
      )}

      {detail.waiting && (
        <section aria-label="Waiting" className="space-y-2">
          <h2 className="text-base font-semibold">Waiting</h2>
          <p className="text-sm [overflow-wrap:anywhere]">
            <span className="font-mono">{detail.waiting.reason}</span>
            {detail.waiting.until && (
              <span className="ml-2 font-mono text-xs text-muted-foreground">
                until {stamp(detail.waiting.until)}
              </span>
            )}
          </p>
        </section>
      )}

      {detail.findings.length > 0 && (
        <section aria-label="Findings" className="space-y-2">
          <h2 className="text-base font-semibold">Findings</h2>
          <ul className="space-y-1">
            {detail.findings.map((ref) => {
              const to = findingPath(ref);
              const className =
                "font-mono text-xs break-all underline-offset-2 pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center";
              return (
                <li key={ref} className="min-w-0">
                  {to ? (
                    <Link to={to} className={className + " text-primary hover:underline"}>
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
        <section aria-label="Grants" className="space-y-2">
          <h2 className="text-base font-semibold">Grants</h2>
          <ul className="divide-y divide-border rounded-md border">
            {detail.grants.map((grant) => (
              <li key={grant.id} className="flex flex-col gap-2 p-3 sm:flex-row sm:items-start sm:justify-between sm:gap-4">
                <div className="min-w-0 flex-1 space-y-1">
                  <span className="font-mono text-[11px] uppercase tracking-[0.1em] text-muted-foreground">
                    {grant.tool}
                  </span>
                  <p className="font-mono text-xs whitespace-pre-wrap break-words [overflow-wrap:anywhere]">
                    {grant.target}
                  </p>
                </div>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={revoking !== null}
                  onClick={() => onRevoke(grant.id)}
                  className="shrink-0 pointer-coarse:min-h-11"
                >
                  {revoking === grant.id ? "Revoking…" : "Revoke"}
                </Button>
              </li>
            ))}
          </ul>
        </section>
      )}
    </div>
  );
}
