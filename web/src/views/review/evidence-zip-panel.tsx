// The evidence zip state and its Rebuild zip button on the review page.
import { useRef, useState } from "react";

import { Button } from "@/components/ui/button";
import { rebuiltMessage, rebuildEvidenceZip, zipStatus, type EvidenceZip } from "@/lib/evidence-zip";
import type { FindingRef } from "@/lib/review";
import { cn } from "@/lib/utils";
import { TOUCH } from "./documents";

const GOOD = "rounded-md border border-emerald-500/40 bg-emerald-500/10 px-3 py-2 text-sm [overflow-wrap:anywhere]";
const BAD = "rounded-md border border-red-500/40 bg-red-500/10 px-3 py-2 text-sm [overflow-wrap:anywhere]";

export function EvidenceZipPanel({
  finding,
  zip,
  onRebuilt,
}: {
  finding: FindingRef;
  zip: EvidenceZip;
  onRebuilt: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [outcome, setOutcome] = useState<{ tone: "good" | "bad"; text: string } | null>(null);
  const running = useRef(false);

  const rebuild = async () => {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    setOutcome(null);
    const result = await rebuildEvidenceZip(finding);
    running.current = false;
    setBusy(false);
    if (result.kind === "failed") {
      setOutcome({ tone: "bad", text: result.message });
      return;
    }
    setOutcome({ tone: "good", text: rebuiltMessage(result.size) });
    onRebuilt();
  };

  return (
    <section aria-label="Evidence zip" className="flex flex-col gap-2 rounded-md border p-3">
      <p className={cn("text-sm", zip.stale ? "text-amber-300" : "text-muted-foreground")}>{zipStatus(zip.stale)}</p>
      <div className="flex flex-wrap items-center gap-2">
        <Button
          type="button"
          variant="outline"
          size="sm"
          className={TOUCH}
          disabled={busy}
          aria-busy={busy}
          onClick={() => void rebuild()}
        >
          {busy ? "Rebuilding…" : "Rebuild zip"}
        </Button>
        <span className="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground" title={zip.path}>
          {zip.path}
        </span>
      </div>
      {outcome && (
        <p role={outcome.tone === "bad" ? "alert" : "status"} className={outcome.tone === "bad" ? BAD : GOOD}>
          {outcome.text}
        </p>
      )}
    </section>
  );
}
