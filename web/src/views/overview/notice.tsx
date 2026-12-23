import type { CSSProperties } from "react";

import { PixelButton } from "@/components/pixel-button";
import { PixelPanel } from "@/components/pixel-panel";

/** A request failed: what is missing, and a way to try again. */
export function Notice({ text, onRetry }: { text: string; onRetry: () => void }) {
  return (
    <PixelPanel
      role="alert"
      className="flex flex-wrap items-center justify-between gap-x-6 gap-y-3 px-4 py-3"
      style={{ "--panel-border": "#b45309", "--panel-fill": "#1a1408" } as CSSProperties}
    >
      <p className="min-w-0 text-sm text-amber-200 [overflow-wrap:anywhere]">{text}</p>
      <PixelButton className="min-h-8" onClick={onRetry}>
        Retry
      </PixelButton>
    </PixelPanel>
  );
}
