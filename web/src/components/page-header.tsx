// The headers of /active and /overview: the page's and each section's.
import type { ReactNode } from "react";

import { PixelButton } from "@/components/pixel-button";
import { ViewTitle } from "@/components/shared";
import { updatedLabel } from "@/lib/format";
import { useNow } from "@/lib/use-now";

interface PageHeaderProps {
  title: string;
  sentence: string;
  /** Time of the data on screen, 0 before the first load. */
  updatedAt: number;
  onRefresh: () => void;
}

function Updated({ at }: { at: number }) {
  const now = useNow();
  return <span className="font-pixel text-[11px] text-muted-foreground">{updatedLabel(now - at)}</span>;
}

export function PageHeader({ title, sentence, updatedAt, onRefresh }: PageHeaderProps) {
  return (
    <div className="flex flex-wrap items-end justify-between gap-x-6 gap-y-3">
      <div className="min-w-0">
        <ViewTitle>{title}</ViewTitle>
        <p className="mt-1 text-sm text-muted-foreground [overflow-wrap:anywhere]" aria-live="polite">
          {sentence}
        </p>
      </div>
      <div className="ml-auto flex items-center gap-3">
        {updatedAt > 0 && <Updated at={updatedAt} />}
        <PixelButton icon="refresh" onClick={onRefresh}>
          Refresh
        </PixelButton>
      </div>
    </div>
  );
}

interface SectionHeaderProps {
  /** On the `<h2>`, for the section's `aria-labelledby`. */
  id: string;
  title: string;
  summary?: ReactNode;
  /** Controls, on the right. */
  children?: ReactNode;
}

export function SectionHeader({ id, title, summary, children }: SectionHeaderProps) {
  return (
    <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-2">
      <div className="flex min-w-0 flex-wrap items-baseline gap-x-3 gap-y-1">
        <h2 id={id} className="font-pixel text-[22px] leading-[28px] [overflow-wrap:anywhere]">
          {title}
        </h2>
        {summary && <p className="min-w-0 text-sm text-muted-foreground [overflow-wrap:anywhere]">{summary}</p>}
      </div>
      {children && <div className="flex flex-wrap items-center gap-2">{children}</div>}
    </div>
  );
}
