// Every finding is one square, piled up in the column of its state and coloured
// by severity, the worst at the bottom. The geometry is in lib/overview.
import {
  memo,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type FocusEvent,
  type KeyboardEvent,
  type MouseEvent,
  type PointerEvent,
} from "react";

import { PixelButton, PixelToggle } from "@/components/pixel-button";
import { PixelPanel } from "@/components/pixel-panel";
import { PixelTooltip, useTooltip } from "@/components/pixel-tooltip";
import { findingHref } from "@/components/shared";
import { SectionHeader } from "@/components/page-header";
import { enc, type AnyObj } from "@/lib/api";
import { snap, useDevicePixelRatio } from "@/lib/device-pixels";
import { multiValues } from "@/lib/filters";
import { clock, plural } from "@/lib/format";
import {
  GROUP_LABELS,
  OTHER_ID,
  ROW_COUNT,
  ROW_LABEL,
  SEVERITIES,
  boardColumns,
  layoutBoard,
  stateLabel,
  stepSquare,
  type Band,
  type BoardLayout,
  type Column,
  type Finding,
  type PlacedColumn,
  type PlacedSquare,
  type Severity,
} from "@/lib/overview";
import { navigate, updateSearch, useLocation } from "@/lib/router";
import { useMedia, useReducedMotion } from "@/lib/use-media";
import { useWidth } from "@/lib/use-width";
import { cn } from "@/lib/utils";

import { Notice } from "./notice";

const SEVERITY_LABEL: Record<Severity, string> = {
  critical: "Critical",
  high: "High",
  medium: "Medium",
  low: "Low",
  info: "Info",
  unknown: "Unknown",
};

/** Height of the caption over a group of columns. */
const CAPTION = 32;
/** Count and name under a pile. */
const HEAD = 64;
/** The pile area while loading: about what a normal board takes. */
const LOADING_ROOM = 176;

function listPath(state: string, severities: readonly Severity[]): string {
  const params = new URLSearchParams();
  if (state !== OTHER_ID) params.set("state", state);
  if (severities.length) params.set("severity", severities.join(","));
  const query = params.toString();
  return "/findings" + (query ? "?" + query : "");
}

/** An arrow of 5 x 7 cells, on whole device pixels without a margin. */
function Arrow() {
  const cell = snap(1, useDevicePixelRatio());
  return (
    <svg
      width={5 * cell}
      height={7 * cell}
      viewBox="0 0 5 7"
      fill="currentColor"
      shapeRendering="crispEdges"
      className="block"
    >
      <path d="M1 0h1v1h1v1h1v1h1v1h-1v1h-1v1h-1v1h-1z M0 3h2v1h-2z" />
    </svg>
  );
}

function squareTarget(column: Column, square: PlacedSquare): { to: string; state?: Record<string, unknown> } {
  if (square.findings.length > 1) return { to: listPath(column.id, [square.severity]) };
  return findingHref(square.findings[0] as unknown as AnyObj);
}

function squareName(column: Column, square: PlacedSquare): string {
  const [first] = square.findings;
  if (square.findings.length > 1) {
    return `${square.findings.length} ${square.severity} findings, ${column.label}`;
  }
  return `${first.title}, ${first.severity} severity, ${stateLabel(first.state)}`;
}

function Details({ column, square }: { column: Column; square: PlacedSquare }) {
  const [first] = square.findings;
  const many = square.findings.length > 1;
  return (
    <>
      <p className="font-medium">
        {many ? `${square.findings.length} ${square.severity} findings` : first.title}
      </p>
      <p className="mt-0.5 flex items-center gap-2 text-muted-foreground">
        <span className={"ov-mark ov-" + square.severity} />
        <span className="min-w-0">
          {[!many && first.program, SEVERITY_LABEL[square.severity], many ? column.label : stateLabel(first.state)]
            .filter(Boolean)
            .join(" · ")}
        </span>
      </p>
    </>
  );
}

interface Picked {
  column: Column;
  square: PlacedSquare;
}

interface PileProps {
  placed: PlacedColumn;
  size: number;
  /** Height of the pile area. */
  height: number;
  /** true: squares stand on the floor; false: they run from the top left. */
  standing: boolean;
  /** On a coarse pointer a tap on the pile picks the nearest square. */
  coarse: boolean;
  /** Pressed severities; empty shows all. */
  only: readonly Severity[];
  /** Keys of findings that just arrived: their squares drop in. */
  fresh: ReadonlySet<string>;
  picked: string | null;
  onPick: (column: Column, square: PlacedSquare | null) => void;
}

const Pile = memo(function Pile({ placed, size, height, standing, coarse, only, fresh, picked, onPick }: PileProps) {
  const { column, squares, across, width } = placed;
  const [at, setAt] = useState(0);
  const active = Math.min(at, squares.length - 1);
  const pitch = squares.length > across ? squares[across].y : size;
  const top = (s: PlacedSquare) => (standing ? height - s.y - size : s.y);
  const label = column.label + ", " + plural(column.findings.length, "finding", "findings");

  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    const next = stepSquare(e.key, active, squares.length, across, standing);
    if (next === null || !squares.length || e.altKey || e.ctrlKey || e.metaKey) return;
    e.preventDefault();
    setAt(next);
    if (coarse) onPick(column, squares[next]);
    else e.currentTarget.querySelector<HTMLElement>(`[data-i="${next}"]`)?.focus();
  };

  const look = (s: PlacedSquare, i: number) => ({
    "data-col": column.id,
    "data-i": i,
    className: cn(
      "ov-square ov-" + s.severity,
      only.length > 0 && !only.includes(s.severity) && "ov-faded",
      picked === s.findings[0].key && "ov-picked",
      s.findings.some((f) => fresh.has(f.key)) && "ov-drop",
    ),
    style: {
      left: s.x,
      top: top(s),
      width: size,
      height: size,
      "--ov-delay": Math.min(180, (s.y / Math.max(1, pitch)) * 16) + "ms",
    } as CSSProperties,
  });

  if (!coarse) {
    return (
      <div role="group" aria-label={label} className="relative" style={{ width, height }} onKeyDown={onKeyDown}>
        {squares.map((s, i) => {
          const target = squareTarget(column, s);
          return (
            <a
              key={s.findings[0].key}
              {...look(s, i)}
              href={target.to}
              tabIndex={i === active ? 0 : -1}
              aria-label={squareName(column, s)}
              onFocus={() => setAt(i)}
            />
          );
        })}
      </div>
    );
  }

  if (!squares.length) return <div style={{ width, height }} />;
  // The squares are too small for a finger: the whole pile takes the tap.
  const tap = (e: MouseEvent<HTMLButtonElement>) => {
    let best = active;
    if (e.detail > 0) {
      const box = e.currentTarget.firstElementChild!.getBoundingClientRect();
      const distance = (s: PlacedSquare) =>
        Math.hypot(e.clientX - box.left - s.x - size / 2, e.clientY - box.top - top(s) - size / 2);
      best = squares.reduce((found, s, i) => (distance(s) < distance(squares[found]) ? i : found), 0);
      setAt(best);
    } else if (picked === squares[best].findings[0].key) {
      const target = squareTarget(column, squares[best]);
      navigate(target.to, { state: target.state });
      return;
    }
    onPick(column, squares[best]);
  };
  return (
    <button
      type="button"
      className="flex cursor-pointer flex-col justify-center"
      style={{ width, minHeight: Math.max(44, height) }}
      aria-label={"Pick a finding in " + label}
      onClick={tap}
      onKeyDown={onKeyDown}
    >
      <span className="relative block" style={{ width, height }}>
        {squares.map((s, i) => (
          <span key={s.findings[0].key} {...look(s, i)} />
        ))}
      </span>
    </button>
  );
});

/** Name and count of a column, linking to its list. */
function HeadLink({
  column,
  count,
  only,
  rows,
}: {
  column: Column;
  count: number | null;
  only: readonly Severity[];
  rows: boolean;
}) {
  const name =
    column.label +
    (count === null ? "" : ", " + (only.length ? count + " " + only.join(" or ") + " of " : "") + plural(column.findings.length || count, "finding", "findings"));
  return (
    <a
      href={listPath(column.id, only)}
      data-head=""
      aria-label={name}
      className={cn(
        "ov-head font-pixel text-[11px] leading-[14px]",
        rows ? "flex items-center py-1 pointer-coarse:min-h-11" : "flex flex-col pt-1.5",
        count === 0 || (count === null && !rows) ? "text-muted-foreground" : "text-foreground",
      )}
    >
      {!rows && (
        <span className="text-[22px] leading-[28px]" aria-hidden="true">
          {count ?? "·"}
        </span>
      )}
      <span className={cn("min-w-0", rows ? "[overflow-wrap:anywhere]" : "line-clamp-2 break-words")}>{column.label}</span>
    </a>
  );
}

/** "On the way", "Outcome", "Stuck": where each run of columns starts and ends. */
function groupRuns(columns: PlacedColumn[]) {
  const runs: { group: Column["group"]; from: number; to: number; count: number }[] = [];
  for (const c of columns) {
    const last = runs[runs.length - 1];
    if (last?.group === c.column.group) {
      last.to = c.x + c.width;
      last.count += c.column.findings.length;
    } else {
      runs.push({ group: c.column.group, from: c.x, to: c.x + c.width, count: c.column.findings.length });
    }
  }
  return runs;
}

interface BandProps {
  band: Band;
  size: number;
  coarse: boolean;
  only: readonly Severity[];
  fresh: ReadonlySet<string>;
  picked: string | null;
  onPick: PileProps["onPick"];
  countOf: (column: Column) => number | null;
}

/** Columns side by side, standing on their floors. */
function Standing({ band, countOf, pitch, ...pile }: BandProps & { pitch: number }) {
  const { size } = pile;
  const dpr = useDevicePixelRatio();
  const floor = (band.columns[0]?.across ?? 1) * pitch - (pitch - size);
  // Each arrow sits on the ground, halfway between two floors of the way.
  const arrows = band.columns.flatMap((c, i) => {
    const before = band.columns[i - 1];
    if (!before || c.column.group !== "way" || before.column.group !== "way") return [];
    const middle = (before.x + floor + c.x) / 2;
    return [{ id: c.column.id, x: Math.round((middle - 2.5) * dpr) / dpr }];
  });
  return (
    <div className="relative" style={{ height: CAPTION + band.height + HEAD }}>
      {groupRuns(band.columns).map((run) => (
        <p
          key={run.group}
          className="absolute top-0 flex items-baseline gap-2 text-[13px] leading-[18px] text-muted-foreground"
          style={{ left: run.from, width: run.to - run.from }}
        >
          <span className="truncate">{GROUP_LABELS[run.group]}</span>
          <span className="h-px flex-1 self-center bg-zinc-800" aria-hidden="true" />
          {run.count > 0 && <span className="font-pixel text-[11px]">{run.count}</span>}
        </p>
      ))}
      {band.columns.map((c) => (
        <div key={c.column.id} className="absolute" style={{ left: c.x, top: CAPTION, width: c.width }}>
          <Pile placed={c} height={band.height} standing {...pile} />
          <div
            className={cn("ov-floor", c.column.findings.length === 0 && "ov-floor-empty")}
            style={{ width: floor }}
            aria-hidden="true"
          />
          <HeadLink column={c.column} count={countOf(c.column)} only={pile.only} rows={false} />
        </div>
      ))}
      {arrows.map((arrow) => (
        <span
          key={arrow.id}
          className="absolute text-zinc-500"
          style={{ left: arrow.x, top: CAPTION + band.height + snap(2, dpr) }}
          aria-hidden="true"
        >
          <Arrow />
        </span>
      ))}
    </div>
  );
}

/** One row per state: name, squares, count. For narrow screens. */
function Rows({ band, countOf, ...pile }: BandProps) {
  return (
    <div className="flex flex-col">
      {groupRuns(band.columns).map((run, r) => (
        <div key={run.group}>
          <p
            className={cn(
              "flex items-center gap-2 pb-0.5 text-[13px] leading-[18px] text-muted-foreground",
              r > 0 && "pt-4",
            )}
          >
            <span>{GROUP_LABELS[run.group]}</span>
            <span className="h-px flex-1 bg-zinc-800" aria-hidden="true" />
          </p>
          {band.columns
            .filter((c) => c.column.group === run.group)
            .map((c) => {
              const count = countOf(c.column);
              return (
                // Heights in steps of 4 px keep what follows on whole device pixels at 125%.
                <div
                  key={c.column.id}
                  className="flex items-center"
                  style={{ minHeight: Math.max(28, Math.ceil((c.height + 8) / 4) * 4) }}
                >
                  <div className="shrink-0 pr-2" style={{ width: ROW_LABEL }}>
                    <HeadLink column={c.column} count={count} only={pile.only} rows />
                  </div>
                  <div className="relative min-w-0 flex-1">
                    {c.squares.length ? (
                      <Pile placed={c} height={c.height} standing={false} {...pile} />
                    ) : (
                      <div className="ov-floor ov-floor-empty" aria-hidden="true" />
                    )}
                  </div>
                  <span
                    className={cn(
                      "shrink-0 text-right font-pixel text-[11px] leading-[14px]",
                      !count && "text-muted-foreground",
                    )}
                    style={{ width: ROW_COUNT }}
                    aria-hidden="true"
                  >
                    {count ?? "·"}
                  </span>
                </div>
              );
            })}
        </div>
      ))}
    </div>
  );
}

/**
 * Keys of the findings that were not in their column a moment ago: new ones and
 * ones that changed state; on the first load, all.
 */
function useFresh(findings: Finding[] | null): ReadonlySet<string> {
  const still = useReducedMotion();
  const seen = useRef<Set<string> | null>(null);
  const fresh = useMemo(() => {
    if (!findings || still) return new Set<string>();
    return new Set(findings.filter((f) => !seen.current?.has(f.state + " " + f.key)).map((f) => f.key));
  }, [findings, still]);
  const [done, setDone] = useState<ReadonlySet<string> | null>(null);
  useLayoutEffect(() => {
    if (findings) seen.current = new Set(findings.map((f) => f.state + " " + f.key));
  }, [findings]);
  useEffect(() => {
    const timer = setTimeout(() => setDone(fresh), 450);
    return () => clearTimeout(timer);
  }, [fresh]);
  return done === fresh ? NONE : fresh;
}
const NONE: ReadonlySet<string> = new Set();

interface FindingsBoardProps {
  findings: Finding[] | null;
  /** All findings the server has, which may be more than are loaded. */
  total: number;
  /** Counts by state for when the list itself is missing. */
  fallback: Record<string, number> | null;
  error: string;
  at: number;
  onRetry: () => void;
}

export function FindingsBoard({ findings, total, fallback, error, at, onRetry }: FindingsBoardProps) {
  const { search } = useLocation();
  const pressed = multiValues(new URLSearchParams(search), "severity");
  const only = SEVERITIES.filter((s) => pressed.includes(s));
  const onlyKey = only.join();
  // The same list until the choice changes, so piles are not redrawn for nothing.
  const stable = useMemo(() => only, [onlyKey]);

  const [ref, width] = useWidth();
  const dpr = useDevicePixelRatio();
  const coarse = useMedia("(pointer: coarse)");
  const columns = useMemo(() => boardColumns(findings ?? []), [findings]);
  const board: BoardLayout | null = useMemo(
    () => (width ? layoutBoard(columns, width, dpr) : null),
    [columns, width, dpr],
  );
  const fresh = useFresh(findings);
  const bySeverity = useMemo(
    () => Object.fromEntries(SEVERITIES.map((s) => [s, (findings ?? []).filter((f) => f.severity === s).length])),
    [findings],
  );

  // What the pointer is over or a finger picked, looked up again after a refresh.
  const placed = useMemo(
    () => new Map((board?.bands ?? []).flatMap((b) => b.columns).map((c) => [c.column.id, c])),
    [board],
  );
  const tip = useTooltip<{ col: string; key: string }>();
  const [pickedKey, setPickedKey] = useState<string | null>(null);
  const picked = useMemo<Picked | null>(() => {
    for (const c of placed.values()) {
      const square = c.squares.find((s) => s.findings[0].key === pickedKey);
      if (square) return { column: c.column, square };
    }
    return null;
  }, [placed, pickedKey]);
  const onPick = useMemo(
    () => (_: Column, square: PlacedSquare | null) => setPickedKey(square?.findings[0].key ?? null),
    [],
  );

  const squareAt = (el: EventTarget) => (el as Element).closest<HTMLElement>("a[data-col]");
  const show = (el: HTMLElement) => {
    const col = el.dataset.col!;
    const square = placed.get(col)?.squares[Number(el.dataset.i)];
    if (square) tip.show(el, { col, key: square.findings[0].key });
  };
  const onPointerOver = (e: PointerEvent) => {
    const el = squareAt(e.target);
    if (el && e.pointerType !== "touch") show(el);
  };
  const onPointerOut = (e: PointerEvent) => {
    if (squareAt(e.target)) tip.hide();
  };
  const onFocus = (e: FocusEvent) => {
    const el = squareAt(e.target);
    if (el?.matches(":focus-visible")) show(el);
  };
  const onClick = (e: MouseEvent) => {
    const link = (e.target as Element).closest<HTMLAnchorElement>("a[data-col], a[data-head]");
    if (!link || e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    const c = placed.get(link.dataset.col ?? "");
    const square = c?.squares[Number(link.dataset.i)];
    const target = c && square ? squareTarget(c.column, square) : { to: link.getAttribute("href")! };
    navigate(target.to, { state: "state" in target ? target.state : undefined });
  };

  const toggle = (severity: Severity) => {
    const next = only.includes(severity) ? only.filter((s) => s !== severity) : [...only, severity];
    updateSearch((p) => (next.length ? p.set("severity", next.join(",")) : p.delete("severity")));
  };

  const countOf = (column: Column): number | null => {
    if (!findings) return fallback ? (fallback[column.id] ?? 0) : null;
    return only.length ? column.findings.filter((f) => only.includes(f.severity)).length : column.findings.length;
  };

  const notes: string[] = [];
  if (findings) {
    notes.push(plural(total, "finding", "findings") + ".");
    if (total > findings.length) notes.push("Only the first " + findings.length + " are drawn.");
    if (board && board.perSquare > 1) notes.push("One square stands for up to " + board.perSquare + " findings.");
  }

  return (
    <section aria-labelledby="ov-findings" className="flex flex-col gap-3">
      <SectionHeader id="ov-findings" title="Findings" summary={notes.join(" ") || undefined}>
        <div role="group" aria-label="Filter by severity" className="flex flex-wrap gap-2">
          {SEVERITIES.map((s) => (
            <PixelToggle
              key={s}
              pressed={only.includes(s)}
              mark={<span className={"ov-mark ov-" + s} />}
              className="min-h-8"
              count={findings ? bySeverity[s] : undefined}
              onClick={() => toggle(s)}
            >
              {SEVERITY_LABEL[s]}
            </PixelToggle>
          ))}
        </div>
      </SectionHeader>

      {error && (
        <Notice
          onRetry={onRetry}
          text={
            findings
              ? "Couldn't refresh the findings. Showing data from " + clock(at) + "."
              : "Couldn't load the findings." + (fallback ? " Only the counts by state are shown." : "")
          }
        />
      )}

      <PixelPanel className="px-3 py-4">
        <div
          ref={ref}
          className="relative"
          onPointerOver={onPointerOver}
          onPointerOut={onPointerOut}
          onFocus={onFocus}
          onBlur={tip.hide}
          onClick={onClick}
          aria-busy={!findings && !error}
        >
          {board?.bands.map((band, b) => {
            const props: BandProps = {
              band: !findings && !error && board.mode === "columns" ? { ...band, height: LOADING_ROOM } : band,
              size: board.size,
              coarse,
              only: stable,
              fresh,
              picked: coarse ? pickedKey : null,
              onPick,
              countOf,
            };
            return board.mode === "rows" ? (
              <Rows key={b} {...props} />
            ) : (
              <div key={b} className={cn(b > 0 && "mt-4")}>
                <Standing {...props} pitch={board.pitch} />
              </div>
            );
          })}
          {findings && total === 0 && board?.mode !== "rows" && (
            <p className="pointer-events-none absolute inset-x-0 top-[44px] text-center text-sm text-muted-foreground">
              No findings yet. The first one will drop in here.
            </p>
          )}
        </div>
        {findings && total === 0 && board?.mode === "rows" && (
          <p className="pt-3 text-sm text-muted-foreground">No findings yet. The first one will drop in here.</p>
        )}
      </PixelPanel>

      {coarse && (
        <div aria-live="polite">
          {picked ? (
            <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
              <div className="min-w-0 flex-1 text-sm [overflow-wrap:anywhere]">
                <Details {...picked} />
              </div>
              <PixelButton
                icon="arrow-right"
                onClick={() => {
                  const target = squareTarget(picked.column, picked.square);
                  navigate(target.to, { state: target.state });
                }}
              >
                Open {picked.square.findings.length > 1 ? "list" : "finding"}
              </PixelButton>
            </div>
          ) : (
            findings &&
            total > 0 && <p className="text-sm text-muted-foreground">Tap a pile to read one of its squares.</p>
          )}
        </div>
      )}

      <PixelTooltip tip={tip}>
        {({ col, key }) => {
          const c = placed.get(col);
          const square = c?.squares.find((s) => s.findings[0].key === key);
          return c && square ? <Details column={c.column} square={square} /> : null;
        }}
      </PixelTooltip>
    </section>
  );
}
