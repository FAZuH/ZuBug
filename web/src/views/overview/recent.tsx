// The newest findings and hunts as dense rows, and the totals in one sentence.
import { Fragment, type ReactNode } from "react";

import { SectionHeader } from "@/components/page-header";
import { findingHref, huntDate, huntSlug } from "@/components/shared";
import { enc, s, type AnyObj } from "@/lib/api";
import { plural } from "@/lib/format";
import { SEVERITIES, dayLabel, stateLabel } from "@/lib/overview";
import { Link } from "@/lib/router";

const rows = (v: unknown): AnyObj[] => (Array.isArray(v) ? v.filter((r): r is AnyObj => !!r && typeof r === "object") : []);

function Row({
  to,
  state,
  mark,
  title,
  meta,
  date,
}: {
  to: string;
  state?: Record<string, unknown>;
  mark?: ReactNode;
  title: string;
  meta: ReactNode;
  date: string;
}) {
  const today = new Date().toISOString().slice(0, 10);
  return (
    <li className="border-b border-zinc-800">
      <Link to={to} state={state} className="group flex min-h-[55px] items-center gap-3 py-2">
        {mark}
        <span className="min-w-0 flex-1">
          <span className="block truncate text-sm leading-5 group-hover:underline" title={title}>
            {title}
          </span>
          <span className="block truncate text-[13px] leading-[18px] text-muted-foreground">{meta}</span>
        </span>
        {date && (
          <span className="shrink-0 font-pixel text-[11px] leading-[14px] text-muted-foreground">
            {dayLabel(date, today)}
          </span>
        )}
      </Link>
    </li>
  );
}

function List({ id, title, empty, more, children }: { id: string; title: string; empty: string; more: [string, string]; children: ReactNode[] }) {
  return (
    <section aria-labelledby={id} className="flex min-w-0 flex-col gap-3">
      <SectionHeader id={id} title={title}>
        <Link to={more[0]} className="ov-textlink text-sm text-muted-foreground">
          {more[1]}
        </Link>
      </SectionHeader>
      {children.length ? (
        <ul className="border-t border-zinc-800">{children}</ul>
      ) : (
        <p className="border-t border-zinc-800 pt-3 text-sm text-muted-foreground">{empty}</p>
      )}
    </section>
  );
}

export function RecentFindings({ list }: { list: unknown }) {
  return (
    <List id="ov-recent-findings" title="Recent findings" empty="No findings yet." more={["/findings", "All findings"]}>
      {rows(list).map((f, i) => {
        const severity = (f.severity as AnyObj | undefined) ?? {};
        const bucket = SEVERITIES.find((b) => b === severity.bucket) ?? "unknown";
        const target = s(f.slug) || s(f.id) ? findingHref(f) : { to: "/findings" };
        const program = s(f.platform) && s(f.handle) ? s(f.platform) + "/" + s(f.handle) : "";
        return (
          <Row
            key={i}
            to={target.to}
            state={target.state}
            mark={
              <>
                <span className={"ov-mark ov-" + bucket} aria-hidden="true" />
                <span className="sr-only">{bucket} severity, </span>
              </>
            }
            title={s(f.title ?? f.slug) || "(untitled)"}
            meta={[program, s(f.state) && stateLabel(s(f.state))].filter(Boolean).join(" · ")}
            date={s(f.submitted).slice(0, 10)}
          />
        );
      })}
    </List>
  );
}

const HUNT_TONE: Record<string, string> = { open: "text-emerald-300", blocked: "text-amber-300" };

export function RecentHunts({ list }: { list: unknown }) {
  return (
    <List id="ov-recent-hunts" title="Recent hunts" empty="No hunts yet." more={["/hunts", "All hunts"]}>
      {rows(list).map((h, i) => {
        const state = s(h.state);
        const where = s(h.asset) || s(h.program);
        return (
          <Row
            key={i}
            to={"/hunts?q=" + enc(huntSlug(h))}
            title={s(h.id ?? h.name) || "(unnamed hunt)"}
            meta={
              <>
                <span className={HUNT_TONE[state]}>{state || "no state"}</span>
                {where && " · " + where}
              </>
            }
            date={huntDate(h)}
          />
        );
      })}
    </List>
  );
}

export function Totals({ totals }: { totals: AnyObj }) {
  const n = (key: string) => Number(totals[key]) || 0;
  const parts: [string, string][] = [
    [plural(n("programs"), "program", "programs") + " on " + plural(n("platforms"), "platform", "platforms"), "/programs"],
    [plural(n("hunts"), "hunt", "hunts"), "/hunts"],
    [plural(n("events"), "event", "events"), "/events"],
    [plural(n("ledger"), "ledger entry", "ledger entries"), ""],
  ];
  return (
    <p className="border-t border-zinc-800 pt-4 text-sm text-muted-foreground">
      In the store:{" "}
      {parts.map(([words, to], i) => (
        <Fragment key={words}>
          {i > 0 && ", "}
          {to ? (
            <Link to={to} className="ov-textlink">
              {words}
            </Link>
          ) : (
            words
          )}
        </Fragment>
      ))}
      .
    </p>
  );
}
