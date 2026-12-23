// One agent's claims: its name, then its bars. One tab stop, arrows walk it.
import { memo, useRef, useState, type KeyboardEvent, type SyntheticEvent } from "react";

import { Bug } from "@/components/bug";
import { PixelIcon } from "@/components/pixel-icon";
import { AGENT_STATES } from "@/lib/agent-machine";
import { plural } from "@/lib/format";
import { cn } from "@/lib/utils";
import type { ClaimSpan } from "@/lib/work";

import {
  CHIP,
  GLYPH,
  barGeometry,
  spanSentence,
  type Bar,
  type TimeWindow,
  type TimelineRow,
} from "./timeline-layout";

export const LABEL_WIDTH = 154;
const ROW = 33;
const COARSE_ROW = 44;
/** The line with the name, when it stands above the bars. */
const NAME_LINE = 22;

export interface RowProps {
  row: TimelineRow;
  view: TimeWindow;
  /** Width of the bars' part in px. */
  width: number;
  /** The name stands above the bars instead of beside them. */
  stacked: boolean;
  coarse: boolean;
  /** The agents are loaded, so a row may say what its agent is doing. */
  known: boolean;
  selected: boolean;
  dim: boolean;
  now: number;
  programs: ReadonlyMap<string, string>;
  onSelect: (agent: string, span?: ClaimSpan) => void;
  show: (anchor: Element, span: ClaimSpan) => void;
  hide: () => void;
}

/** Keeps the end of "name-1a2b" when the name must be cut. */
function Name({ name }: { name: string }) {
  const tail = /-[0-9a-z]{2,6}$/i.exec(name)?.[0] ?? "";
  return (
    <span className="flex min-w-0 whitespace-pre font-pixel text-[11px] leading-[14px]">
      <span className="truncate">{name.slice(0, name.length - tail.length)}</span>
      <span className="shrink-0">{tail}</span>
    </span>
  );
}

function barKey(span: ClaimSpan): string {
  return span.workId + "|" + (span.start ?? "e" + span.end);
}

type BarsProps = Pick<RowProps, "row" | "view" | "width" | "coarse" | "now" | "programs" | "onSelect"> & {
  /** Which of the row's items has the tab stop. */
  active: number;
  plot: number;
};

interface BarButtonProps {
  bar: Bar;
  next: Bar | null;
  index: number;
  tab: boolean;
  top: number;
  height: number;
  thin: boolean;
  props: BarsProps;
}

function BarButton({ bar, next, index, tab, top, height, thin, props }: BarButtonProps) {
  const { span } = bar;
  const { width, coarse, now, programs, onSelect } = props;
  const g = barGeometry(bar, next, props.view, width);
  const chip = span.outcome === "blocked" || span.outcome === "lapsed";
  // A failed claim never shrinks below its block; it grows towards the past.
  const shapeWidth = chip ? Math.max(g.width, CHIP) : g.width;
  const shapeLeft = Math.max(0, g.left + g.width - shapeWidth);
  const smallest = coarse ? 24 : 11;
  const hitWidth = Math.max(shapeWidth, smallest);
  const hitLeft = Math.max(0, Math.min(width - hitWidth, shapeLeft - Math.floor((hitWidth - shapeWidth) / 2)));
  const bright = thin ? 11 : 14;
  return (
    <button
      type="button"
      className="tl-bar"
      data-item
      data-index={index}
      tabIndex={tab ? 0 : -1}
      aria-label={spanSentence(span, now, programs.get(span.workId) ?? "")}
      style={{ left: hitLeft, width: hitWidth, top, height }}
      onClick={() => onSelect(span.agent, span)}
    >
      <span
        className="tl-shape"
        // Whole px: centred by hand, a half px would smear the signs.
        style={{ left: shapeLeft - hitLeft, top: Math.floor((height - bright) / 2), width: shapeWidth, height: bright }}
      >
        <span
          className="tl-fill"
          data-outcome={span.outcome}
          data-cut={bar.cut || undefined}
          data-unstarted={span.start === null || undefined}
          data-narrow={shapeWidth < 8 || undefined}
          style={chip ? { right: CHIP - 2 } : undefined}
        />
        {g.label && (
          <span className="tl-kind font-pixel text-[11px]" style={{ lineHeight: bright + "px" }}>
            {span.kind}
          </span>
        )}
        {chip && (
          <span
            className="tl-chip"
            data-outcome={span.outcome}
            style={{ right: 0, top: 0, width: CHIP, height: bright, paddingBottom: (bright - GLYPH) % 2 }}
          >
            <PixelIcon name={span.outcome === "blocked" ? "cross" : "clock"} />
          </span>
        )}
        {g.glyph !== "none" && (
          <span
            className="tl-glyph flex"
            style={{ top: Math.floor((bright - GLYPH) / 2), left: g.glyph === "inside" ? shapeWidth - GLYPH - 4 : shapeWidth + 2 }}
          >
            <PixelIcon name="tick" />
          </span>
        )}
      </span>
    </button>
  );
}

/** Apart from the row, so selecting an agent does not render every bar again. */
const Bars = memo(function Bars(props: BarsProps) {
  const { row, coarse, active, plot } = props;
  const thin = row.tracks > 1;
  const pitch = coarse ? COARSE_ROW : 16;
  const first = Math.floor((plot - row.tracks * pitch) / 2);
  const nextOnTrack = (i: number) => row.bars.slice(i + 1).find((b) => b.track === row.bars[i].track) ?? null;
  return row.bars.map((bar, i) => (
    <li key={barKey(bar.span)}>
      <BarButton
        bar={bar}
        next={nextOnTrack(i)}
        index={i + 1}
        tab={active === i + 1}
        top={thin ? first + bar.track * pitch : 0}
        height={thin ? pitch : plot}
        thin={thin}
        props={props}
      />
    </li>
  ));
});

export const ClaimRow = memo(function ClaimRow(props: RowProps) {
  const { row, stacked, coarse, selected, dim, show, hide, onSelect } = props;
  // 0 is the name, then the bars from the oldest.
  const [focused, setFocused] = useState(0);
  const ref = useRef<HTMLLIElement>(null);
  const active = Math.min(focused, row.bars.length);

  const pitch = coarse ? COARSE_ROW : 16;
  const plot = Math.max(coarse ? COARSE_ROW : stacked ? NAME_LINE + 4 : ROW, row.tracks * pitch);
  const nameLine = coarse ? COARSE_ROW : NAME_LINE + 4;

  const items = () => [...(ref.current?.querySelectorAll<HTMLButtonElement>("[data-item]") ?? [])];

  const onKeyDown = (e: KeyboardEvent) => {
    const list = items();
    const at = list.indexOf(e.target as HTMLButtonElement);
    if (at < 0) return;
    let to: HTMLElement | undefined;
    if (e.key === "ArrowRight") to = list[at + 1];
    else if (e.key === "ArrowLeft") to = list[at - 1];
    else if (e.key === "Home") to = list[0];
    else if (e.key === "End") to = list[list.length - 1];
    else if (e.key === "ArrowUp" || e.key === "ArrowDown") {
      // The bar of the next row that is nearest in time, or the name from a name.
      const rows = [...(ref.current?.parentElement?.querySelectorAll(":scope > .tl-row") ?? [])];
      const other = rows[rows.indexOf(ref.current!) + (e.key === "ArrowUp" ? -1 : 1)];
      const there = [...(other?.querySelectorAll<HTMLButtonElement>("[data-item]") ?? [])];
      const middle = (el: Element) => el.getBoundingClientRect().x + el.getBoundingClientRect().width / 2;
      const x = middle(list[at]);
      to = at === 0 ? there[0] : there.slice(1).sort((a, b) => Math.abs(middle(a) - x) - Math.abs(middle(b) - x))[0];
    } else return;
    e.preventDefault();
    to?.focus();
  };

  const barAt = (target: EventTarget): [Element, Bar] | null => {
    const el = (target as Element).closest("[data-index]");
    const bar = el && row.bars[Number((el as HTMLElement).dataset.index) - 1];
    return el && bar ? [el, bar] : null;
  };
  const onFocus = (e: SyntheticEvent) => {
    const index = (e.target as HTMLElement).dataset.index;
    if (index === undefined) return;
    setFocused(Number(index));
    const hit = barAt(e.target);
    if (hit && hit[0].matches(":focus-visible")) show(hit[0], hit[1].span);
  };

  return (
    <li
      ref={ref}
      className={cn("tl-row", stacked ? "flex flex-col" : "flex items-stretch")}
      data-selected={selected || undefined}
      data-dim={dim || undefined}
      style={
        {
          "--tl-mark": `var(--state-${row.state})`,
          // Rows out of view are not laid out; this is the room they keep.
          containIntrinsicSize: "auto " + (stacked ? nameLine + plot : plot) + "px",
        } as React.CSSProperties
      }
      onKeyDown={onKeyDown}
      onFocus={onFocus}
      onBlur={hide}
    >
      <button
        type="button"
        className={cn(
          "tl-who relative flex min-w-0 shrink-0 cursor-pointer items-center gap-1.5 pl-2 pr-1 text-left",
          dim ? "text-muted-foreground" : "text-foreground",
          // Over the bars' room, so a finger's rows are not mostly air.
          stacked && "tl-over self-start pr-2",
          stacked && coarse && "-mb-2.5",
        )}
        data-item
        data-index={0}
        tabIndex={active === 0 ? 0 : -1}
        aria-pressed={selected}
        aria-label={[row.agent, props.known && AGENT_STATES[row.state].label, plural(row.bars.length, "claim", "claims")]
          .filter(Boolean)
          .join(", ")}
        title={row.agent}
        style={
          stacked
            ? { maxWidth: "100%", height: nameLine }
            : // An even height left over keeps the bug on a whole px.
              { width: LABEL_WIDTH, paddingBottom: plot % 2 }
        }
        onClick={() => onSelect(row.agent)}
      >
        <span className="flex shrink-0">
          <Bug name={row.agent} state={row.state} scale={2} still />
        </span>
        <Name name={row.agent} />
      </button>
      <ul
        className="tl-plot relative shrink-0"
        aria-label={"Claims of " + row.agent + ", arrow keys move between them"}
        style={{ width: props.width, height: plot }}
        onPointerOver={(e) => {
          if (e.pointerType === "touch") return;
          const hit = barAt(e.target);
          if (hit) show(hit[0], hit[1].span);
        }}
        onPointerOut={(e) => {
          if (e.pointerType !== "touch" && barAt(e.target)) hide();
        }}
      >
        <Bars
          row={row}
          view={props.view}
          width={props.width}
          coarse={coarse}
          now={props.now}
          programs={props.programs}
          onSelect={onSelect}
          active={active}
          plot={plot}
        />
      </ul>
    </li>
  );
});
