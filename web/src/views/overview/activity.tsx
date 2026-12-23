// The last 30 days: events, hunts and submitted findings on one time axis with
// one crosshair and one readout.
import { useMemo, useState, type CSSProperties, type KeyboardEvent, type PointerEvent } from "react";

import { PixelToggle } from "@/components/pixel-button";
import { PixelPanel } from "@/components/pixel-panel";
import { SectionHeader } from "@/components/page-header";
import { snap, useDevicePixelRatio } from "@/lib/device-pixels";
import { plural } from "@/lib/format";
import { WINDOW_DAYS, alignSeries, datedNote, dayLabel, type Activity, type ActivityRow, type SeriesId } from "@/lib/overview";
import { useWidth } from "@/lib/use-width";

const NAMES: Record<SeriesId, { label: string; one: string; many: string }> = {
  events: { label: "Events", one: "event", many: "events" },
  hunts: { label: "Hunts", one: "hunt", many: "hunts" },
  submitted: { label: "Submitted", one: "submitted", many: "submitted" },
};
const PLOT = 44;
const ROW = 56;
/** "23 Dec" in the pixel font. */
const DATE_WIDTH = 42;
/** Small counts are drawn as that many bricks, so each one can be counted. */
const COUNTABLE = 6;

const today = () => new Date().toISOString().slice(0, 10);

function said(row: ActivityRow, n: number): string {
  return row.id === "submitted" ? n + " submitted" : plural(n, NAMES[row.id].one, NAMES[row.id].many);
}

/** All bars of one row as one path. */
function bars(row: ActivityRow, pitch: number, bar: number, dpr: number): { day: number; d: string }[] {
  const max = Math.max(...row.counts);
  const brick = snap(6, dpr);
  const gap = snap(1, dpr);
  return row.counts.flatMap((count, day) => {
    if (!count) return [];
    const x = day * pitch;
    if (max <= COUNTABLE) {
      const d = Array.from(
        { length: count },
        (_, i) => `M${x} ${PLOT - (i + 1) * brick - i * gap}h${bar}v${brick}h${-bar}z`,
      ).join("");
      return [{ day, d }];
    }
    const height = Math.max(4, Math.round(((count / max) * PLOT) / 4) * 4);
    return [{ day, d: `M${x} ${PLOT - height}h${bar}v${height}h${-bar}z` }];
  });
}

function Plot({ activity }: { activity: Activity }) {
  const { dates, rows } = activity;
  const [ref, width] = useWidth();
  const dpr = useDevicePixelRatio();
  const [at, setAt] = useState<number | null>(null);
  const pitch = Math.floor((width / WINDOW_DAYS) * dpr) / dpr;
  const bar = Math.max(snap(3, dpr), pitch - snap(4, dpr));
  const paths = useMemo(() => rows.map((row) => (pitch ? bars(row, pitch, bar, dpr) : [])), [rows, pitch, bar, dpr]);
  const now = today();
  const end = dates.length - 1;
  const readout =
    at === null
      ? WINDOW_DAYS + " days to " + dayLabel(dates[end], now) + ": " + rows.map((r) => said(r, r.total)).join(", ")
      : dayLabel(dates[at], now) + ": " + rows.map((r) => said(r, r.counts[at])).join(", ");

  const point = (e: PointerEvent<HTMLDivElement>) => {
    const x = e.clientX - e.currentTarget.getBoundingClientRect().left;
    setAt(Math.max(0, Math.min(end, Math.floor(x / pitch))));
  };
  const onKeyDown = (e: KeyboardEvent) => {
    const from = at ?? end;
    const to: Record<string, number> = {
      ArrowLeft: from - 1,
      ArrowRight: at === null ? end : from + 1,
      PageUp: from - 7,
      PageDown: from + 7,
      Home: 0,
      End: end,
    };
    if (e.key === "Escape") return setAt(null);
    if (!(e.key in to) || e.altKey || e.ctrlKey || e.metaKey) return;
    e.preventDefault();
    setAt(Math.max(0, Math.min(end, to[e.key])));
  };
  // A tick every week, or every second one, counted back from the newest day,
  // where there is room for its date before the last one, which ends at the
  // right edge.
  const step = pitch * 7 >= DATE_WIDTH + 8 ? 7 : 14;
  const lastStarts = end * pitch + bar - DATE_WIDTH;
  const ticks = [4, 3, 2, 1, 0]
    .map((n) => end - n * step)
    .filter((i) => i >= 0 && (i === end || i * pitch + DATE_WIDTH + 8 <= lastStarts));

  return (
    <div className="flex flex-col gap-2">
      <p className="font-pixel text-[11px] leading-4 [overflow-wrap:anywhere]">{readout}</p>
      <div className="flex">
        <div className="w-[88px] shrink-0" aria-hidden="true">
          {rows.map((row) => (
            <div key={row.id} className="flex flex-col justify-end" style={{ height: ROW }}>
              <span className="font-pixel text-[11px] leading-[14px] text-muted-foreground">{NAMES[row.id].label}</span>
              <span className={"font-pixel text-[22px] leading-[28px] " + (row.total ? "" : "text-muted-foreground")}>
                {row.total}
              </span>
            </div>
          ))}
        </div>
        <div className="min-w-0 flex-1">
          <div
            ref={ref}
            role="slider"
            tabIndex={0}
            aria-label="Day of the activity plot"
            aria-valuemin={0}
            aria-valuemax={end}
            aria-valuenow={at ?? end}
            aria-valuetext={readout}
            className="ov-plot relative cursor-crosshair touch-pan-y"
            style={{ height: ROW * rows.length }}
            onPointerMove={point}
            onPointerDown={point}
            onPointerLeave={(e) => e.pointerType !== "touch" && setAt(null)}
            onKeyDown={onKeyDown}
            onBlur={() => setAt(null)}
          >
            {pitch > 0 && (
              <>
                {at !== null && (
                  <span
                    className="absolute inset-y-0 bg-white/10"
                    style={{ left: at * pitch - snap(2, dpr), width: bar + snap(4, dpr) }}
                  />
                )}
                {rows.map((row, r) => (
                  <div key={row.id} className="absolute left-0" style={{ top: r * ROW + ROW - PLOT - 2 }}>
                    {row.total > 0 ? (
                      <svg
                        width={pitch * WINDOW_DAYS}
                        height={PLOT}
                        shapeRendering="crispEdges"
                        aria-hidden="true"
                        className="block overflow-visible"
                      >
                        {paths[r].map(({ day, d }) => (
                          <path key={day} d={d} fill={day === at ? "#fafafa" : "#8b8b94"} />
                        ))}
                      </svg>
                    ) : (
                      <p className="flex items-end text-[13px] leading-[18px] text-muted-foreground" style={{ height: PLOT }}>
                        Nothing in these {WINDOW_DAYS} days.{" "}
                        {row.last ? "Last: " + dayLabel(row.last, now) + "." : "Nothing dated yet."}
                      </p>
                    )}
                  </div>
                ))}
                {rows.map((row, r) => (
                  <span key={row.id} className="absolute inset-x-0 h-px bg-zinc-700" style={{ top: (r + 1) * ROW - 2 }} />
                ))}
              </>
            )}
          </div>
          <div className="relative h-[20px]" aria-hidden="true">
            {pitch > 0 &&
              ticks.map((i) => (
                <span
                  key={i}
                  className="absolute top-1.5 font-pixel text-[11px] leading-[14px] whitespace-nowrap text-muted-foreground"
                  style={
                    i === end
                      ? ({ right: width - Math.round(end * pitch + bar) } as CSSProperties)
                      : { left: Math.round(i * pitch) }
                  }
                >
                  {dayLabel(dates[i], now)}
                </span>
              ))}
          </div>
        </div>
      </div>
    </div>
  );
}

function Table({ activity }: { activity: Activity }) {
  const now = today();
  const days = activity.dates.map((date, i) => ({ date, i })).reverse();
  return (
    <div className="max-h-[218px] overflow-y-auto" tabIndex={0} role="region" aria-label="Activity table">
      <table className="w-full text-left font-pixel text-[11px] leading-[14px]">
        <thead className="sticky top-0 bg-[#0f0f12] text-muted-foreground">
          <tr>
            <th className="py-1 font-normal">Day</th>
            {activity.rows.map((r) => (
              <th key={r.id} className="py-1 text-right font-normal">
                {NAMES[r.id].label}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {days.map(({ date, i }) => (
            <tr key={date} className="border-t border-zinc-800">
              <th className="py-1 font-normal">{dayLabel(date, now)}</th>
              {activity.rows.map((r) => (
                <td key={r.id} className={"py-1 text-right " + (r.counts[i] ? "" : "text-muted-foreground")}>
                  {r.counts[i]}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function ActivitySection({ series, missing }: { series: unknown; missing: "loading" | "failed" | null }) {
  const activity = useMemo(() => alignSeries(series), [series]);
  const [table, setTable] = useState(false);
  const empty = activity.dates.length === 0;
  const undated = datedNote(activity.rows);
  return (
    <section aria-labelledby="ov-activity" className="flex min-w-0 flex-col gap-3">
      <SectionHeader id="ov-activity" title="Activity" summary="Last 30 days">
        <PixelToggle pressed={table} disabled={empty} className="min-h-8" onClick={() => setTable(!table)}>
          Show as table
        </PixelToggle>
      </SectionHeader>
      <PixelPanel className="flex-1 px-3 py-3 md:px-[22px]">
        {empty ? (
          <div className="flex h-full min-h-[212px] items-end border-b border-dashed border-zinc-700 pb-2">
            <p className="text-sm text-muted-foreground">
              {missing === "loading" ? "Loading activity." : missing ? "Activity is not available." : undated || "Nothing has happened yet."}
            </p>
          </div>
        ) : table ? (
          <Table activity={activity} />
        ) : (
          <Plot activity={activity} />
        )}
        {!empty && undated && <p className="mt-2 font-pixel text-[11px] leading-[14px] text-muted-foreground">{undated}</p>}
      </PixelPanel>
    </section>
  );
}
