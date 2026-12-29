import type { ReactNode } from "react";

import { AlertIcon, RefreshIcon } from "@/components/icons";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { enc, s, type AnyObj } from "@/lib/api";
import { cn } from "@/lib/utils";

// ------- shared bits -------

export const EYEBROW_CLASS =
  "font-mono text-[11px] font-medium uppercase tracking-[0.14em] text-muted-foreground";

export function Eyebrow({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cn(EYEBROW_CLASS, className)}>{children}</div>;
}

/** A page's `<h1>`. A word breaks only when it alone is wider than the line. */
export const PAGE_TITLE_CLASS = "min-w-0 font-pixel text-[22px] leading-[28px] break-words outline-none";

/** A name that opens its page: a finger can hit it. */
export const TITLE_LINK =
  "[overflow-wrap:anywhere] underline-offset-2 hover:text-primary hover:underline pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:min-w-11 pointer-coarse:items-center";

export function normalizedOf(f: AnyObj): AnyObj {
  const n = f.severity_normalized;
  return n && typeof n === "object" ? (n as AnyObj) : {};
}

export function ViewTitle({ children }: { children: ReactNode }) {
  return (
    <h1 tabIndex={-1} data-view-title className={cn("mt-1", PAGE_TITLE_CLASS)}>
      {children}
    </h1>
  );
}

export function ErrorText({
  children,
  id,
  className,
}: {
  children: ReactNode;
  id?: string;
  className?: string;
}) {
  return (
    <p id={id} role="alert" className={cn("min-w-0 text-sm text-destructive [overflow-wrap:anywhere]", className)}>
      {children}
    </p>
  );
}

export function ErrorAlert({
  title,
  children,
  onRetry,
}: {
  title: string;
  children?: ReactNode;
  onRetry: () => void;
}) {
  return (
    <Alert variant="destructive">
      <AlertIcon />
      <AlertTitle>{title}</AlertTitle>
      <AlertDescription>
        {children}
        <Button type="button" variant="outline" size="sm" onClick={onRetry}>
          Retry
        </Button>
      </AlertDescription>
    </Alert>
  );
}

export function RefreshButton({ onClick, disabled }: { onClick: () => void; disabled?: boolean }) {
  return (
    <Button type="button" variant="outline" size="sm" onClick={onClick} disabled={disabled}>
      <RefreshIcon className="size-3.5" /> Refresh
    </Button>
  );
}

function sevBadgeClass(bucket: string): string {
  switch (bucket) {
    case "critical":
      return "border-red-500/40 bg-red-500/15 text-red-300";
    case "high":
      return "border-orange-500/40 bg-orange-500/15 text-orange-300";
    case "medium":
      return "border-amber-500/40 bg-amber-500/15 text-amber-300";
    case "low":
      return "border-sky-500/40 bg-sky-500/15 text-sky-300";
    case "info":
      return "border-zinc-500/40 bg-zinc-500/15 text-zinc-300";
    default:
      return "border-zinc-600/60 bg-zinc-500/10 text-muted-foreground";
  }
}

export function SeverityBadge({ label, bucket, score, vector }: { label: string; bucket: string; score?: string; vector?: string }) {
  const display = score ? label + " · " + score : label;
  return (
    <Badge
      variant="outline"
      title={vector || label}
      className={cn("max-w-44 font-mono text-[11px] whitespace-nowrap", sevBadgeClass(bucket))}
    >
      <span className="sr-only">severity {bucket}: {display}</span>
      <span aria-hidden="true" className="min-w-0 truncate">{display}</span>
    </Badge>
  );
}

export function findingStateClass(state: string): string {
  switch (state) {
    case "reportable":
    case "submitted":
      return "border-emerald-500/40 bg-emerald-500/15 text-emerald-300";
    case "verified":
    case "poc_verified":
      return "border-sky-500/40 bg-sky-500/15 text-sky-300";
    case "provisional":
    case "poc":
      return "border-amber-500/40 bg-amber-500/15 text-amber-300";
    case "blocked":
      return "border-red-500/40 bg-red-500/15 text-red-300";
    default:
      return "border-zinc-600/60 bg-zinc-500/10 text-zinc-300";
  }
}

export function huntStateDot(state: string): string {
  switch (state) {
    case "open":
      return "bg-emerald-400";
    case "blocked":
      return "bg-red-400";
    case "closed-positive":
      return "bg-sky-400";
    case "closed-duplicate":
      return "bg-amber-400";
    case "closed-negative":
      return "bg-zinc-500";
    default:
      return "bg-zinc-400";
  }
}

export function huntStateClass(state: string): string {
  switch (state) {
    case "open":
      return "border-emerald-500/40 bg-emerald-500/15 text-emerald-300";
    case "blocked":
      return "border-red-500/40 bg-red-500/15 text-red-300";
    case "closed-positive":
      return "border-sky-500/40 bg-sky-500/15 text-sky-300";
    case "closed-duplicate":
      return "border-amber-500/40 bg-amber-500/15 text-amber-300";
    default:
      return "border-zinc-600/60 bg-zinc-500/10 text-zinc-300";
  }
}

export function LoadingRows({ count = 5 }: { count?: number }) {
  return (
    <div className="flex flex-col gap-2">
      {Array.from({ length: count }, (_, i) => (
        <Skeleton key={i} className="h-11 w-full" />
      ))}
    </div>
  );
}

export function findingHref(f: AnyObj): { to: string; state?: Record<string, unknown> } {
  const slug = s(f.slug);
  const id = s(f.id);
  if (slug) {
    return {
      to: `/findings/${enc(s(f.platform))}/${enc(s(f.handle))}/${enc(slug)}`,
      state: id ? { findingId: id } : undefined,
    };
  }
  // No slug to route by: carry the id in the slug slot and fetch by id.
  return {
    to: `/findings/${enc(s(f.platform))}/${enc(s(f.handle))}/${enc(id)}`,
    state: { findingId: id, viaById: true },
  };
}

export function huntSlug(h: AnyObj): string {
  const id = s(h.id);
  if (id) return id;
  return s(h.name).replace(/^\d{4}-\d{2}-\d{2}-/, "");
}

export function huntDate(h: AnyObj): string {
  const d = s(h.date);
  if (d) return d;
  const m = s(h.name).match(/^(\d{4}-\d{2}-\d{2})-/);
  return m ? m[1] : "";
}
