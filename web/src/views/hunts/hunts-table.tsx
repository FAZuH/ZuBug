// /hunts: the hunts table, ordered by date newest first unless the URL picks another order.
import type { ReactNode } from "react";

import { SortableHead } from "@/components/filter-controls";
import { huntDate, huntSlug, huntStateClass } from "@/components/shared";
import { Badge } from "@/components/ui/badge";
import { Card } from "@/components/ui/card";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { s, type AnyObj } from "@/lib/api";
import { sortOf, type SortState } from "@/lib/filters";
import { cn } from "@/lib/utils";

const SORT_COLUMNS = ["date", "name", "state", "id"] as const;

/** URL sort of the hunts table: date descending when the URL says nothing. */
export function huntsSort(search: string): SortState {
  return sortOf(new URLSearchParams(search), "date", "desc");
}

function huntSortValue(h: AnyObj, column: string): string {
  if (column === "date") return s(h.date);
  if (column === "state") return s(h.state);
  if (column === "id") return s(h.id);
  return s(h.name);
}

/** Orders the rows the way the API orders them, with date descending by default. */
export function sortHunts(items: AnyObj[], sort: SortState): AnyObj[] {
  const column = (SORT_COLUMNS as readonly string[]).includes(sort.column) ? sort.column : "date";
  const dir = sort.dir === "asc" ? 1 : -1;
  return [...items].sort((a, b) => {
    const av = huntSortValue(a, column);
    const bv = huntSortValue(b, column);
    const cmp = av < bv ? -1 : av > bv ? 1 : 0;
    return cmp * dir || s(a.name).localeCompare(s(b.name));
  });
}

export function HuntsTable({
  items,
  search,
  empty,
}: {
  items: AnyObj[];
  search: string;
  empty?: ReactNode;
}) {
  const sort = huntsSort(search);
  const rows = sortHunts(items, sort);
  return (
    <Card className="gap-0 overflow-hidden py-0 shadow-none" role="region" aria-label="Hunts table">
      <Table className="stack-table">
        <TableHeader>
          <TableRow>
            <TableHead>Hunt</TableHead>
            <SortableHead column="date" defaultDir="desc" sort={sort}>Date</SortableHead>
            <TableHead>Program</TableHead>
            <TableHead className="hidden sm:table-cell">Asset</TableHead>
            <SortableHead column="state" sort={sort}>State</SortableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {rows.map((h, i) => (
            <TableRow key={i}>
              <TableCell className="max-w-[340px] whitespace-normal max-sm:flex-1">
                <span className="font-medium break-words" title={s(h.name) || undefined}>
                  {huntSlug(h)}
                </span>
                {s(h.asset) && (
                  <span className="block font-mono text-xs break-words whitespace-normal text-muted-foreground sm:hidden">
                    {s(h.asset)}
                  </span>
                )}
              </TableCell>
              <TableCell className="font-mono text-xs whitespace-nowrap text-muted-foreground tabular-nums">
                {huntDate(h) || "—"}
              </TableCell>
              <TableCell className="text-xs whitespace-normal [overflow-wrap:anywhere] text-muted-foreground max-sm:order-last max-sm:basis-full max-sm:pt-0">{s(h.program)}</TableCell>
              <TableCell className="hidden max-w-[260px] font-mono text-xs whitespace-normal break-words text-muted-foreground sm:table-cell">
                {s(h.asset) || "—"}
              </TableCell>
              <TableCell>
                <Badge variant="outline" className={cn("font-mono text-[11px] whitespace-normal", huntStateClass(s(h.state)))}>
                  {s(h.state)}
                </Badge>
              </TableCell>
            </TableRow>
          ))}
          {rows.length === 0 && empty}
        </TableBody>
      </Table>
    </Card>
  );
}
