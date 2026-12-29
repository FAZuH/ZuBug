// The findings list table: one row per finding with severity, state, title,
// program, CWE and timestamps.
import type { ReactNode } from "react";

import { SortableHead } from "@/components/filter-controls";
import {
  SeverityBadge,
  TITLE_LINK,
  findingHref,
  findingStateClass,
  normalizedOf,
} from "@/components/shared";
import { Badge } from "@/components/ui/badge";
import { Card } from "@/components/ui/card";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { showsFindingById, type Role } from "@/lib/accounts";
import { s, type AnyObj } from "@/lib/api";
import type { SortState } from "@/lib/filters";
import { Link } from "@/lib/router";
import { cn } from "@/lib/utils";

/** A stored ISO timestamp shown to the minute, or a dash when absent. */
export function findingTimeText(value: unknown): string {
  const ts = s(value);
  return ts ? ts.slice(0, 16).replace("T", " ") : "—";
}

export function FindingsTable({
  items,
  role,
  sort,
  emptyRow,
}: {
  items: AnyObj[];
  role: Role;
  sort: SortState;
  emptyRow: ReactNode;
}) {
  return (
    <Card className="gap-0 overflow-hidden py-0 shadow-none" role="region" aria-label="Findings table">
      <Table className="stack-table">
        <TableHeader>
          <TableRow>
            <SortableHead column="severity" defaultDir="desc" sort={sort}>Severity</SortableHead>
            <SortableHead column="state" sort={sort}>State</SortableHead>
            <SortableHead column="title" sort={sort}>Title</SortableHead>
            <SortableHead column="program" sort={sort}>Program</SortableHead>
            <TableHead className="hidden sm:table-cell">CWE</TableHead>
            <SortableHead column="submitted" defaultDir="desc" sort={sort} className="hidden md:table-cell">Submitted</SortableHead>
            <TableHead className="hidden lg:table-cell">Last updated</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {items.map((f, i) => {
            const norm = normalizedOf(f);
            const label = s(norm.label) || s(f.severity_raw) || "-";
            const bucket = s(norm.bucket) || "unknown";
            const score = typeof norm.score === "number" ? norm.score.toFixed(1) : undefined;
            const vector = s(norm.vector) || undefined;
            const href = findingHref(f);
            const canLink = showsFindingById(role) || !!s(f.slug);
            return (
              <TableRow key={i}>
                <TableCell>
                  <SeverityBadge label={label} bucket={bucket} score={score} vector={vector} />
                </TableCell>
                <TableCell>
                  <Badge variant="outline" className={cn("font-mono text-[11px] whitespace-normal", findingStateClass(s(f.state)))}>
                    {s(f.state)}
                  </Badge>
                </TableCell>
                <TableCell className="max-w-[420px] font-medium whitespace-normal max-sm:order-first max-sm:basis-full sm:min-w-[24ch]">
                  {canLink ? (
                    <Link to={href.to} state={href.state} className={TITLE_LINK}>
                      {s(f.title ?? f.id)}
                    </Link>
                  ) : (
                    <span className={TITLE_LINK}>{s(f.title ?? f.id)}</span>
                  )}
                </TableCell>
                <TableCell className="text-xs whitespace-normal [overflow-wrap:anywhere] text-muted-foreground" title={s(f.program) || undefined}>{s(f.program)}</TableCell>
                <TableCell className="hidden text-xs whitespace-nowrap text-muted-foreground sm:table-cell" title={s(f.cwe) || undefined}>{s(f.cwe) || "—"}</TableCell>
                <TableCell className="hidden font-mono text-xs whitespace-nowrap text-muted-foreground md:table-cell" title={s(f.submitted) || undefined}>
                  {findingTimeText(f.submitted)}
                </TableCell>
                <TableCell className="hidden font-mono text-xs whitespace-nowrap text-muted-foreground lg:table-cell" title={s(f.updated_at) || undefined}>
                  {findingTimeText(f.updated_at)}
                </TableCell>
              </TableRow>
            );
          })}
          {items.length === 0 && emptyRow}
        </TableBody>
      </Table>
    </Card>
  );
}
