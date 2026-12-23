// The state machine of the agents: a cell per state, the trails between them,
// and every agent as a bug that walks when its state changes.
import {
  useCallback,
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

import { PixelButton } from "@/components/pixel-button";
import { PixelPanel } from "@/components/pixel-panel";
import { PixelTooltip, useTooltip } from "@/components/pixel-tooltip";
import { AGENT_STATES, STATE_ORDER, type AgentStateId, type LiveAgent } from "@/lib/agent-machine";
import { pixelBox, useDevicePixelRatio } from "@/lib/device-pixels";
import { ago, plural, timeLeft } from "@/lib/format";
import { finishedSince, type HistorySnapshot } from "@/lib/history";
import type { LiveSnapshot } from "@/lib/live";
import { updateSearch } from "@/lib/router";
import type { AgentControl } from "@/lib/use-agent-control";
import { useMedia } from "@/lib/use-media";
import { useNow } from "@/lib/use-now";
import { useWidth } from "@/lib/use-width";
import { cn } from "@/lib/utils";

import { ChartBug } from "./chart-bug";
import { onPixel, useDeviceNudge } from "./chart-crisp";
import { isStrip, planCells, spriteCorner, stripTitle, type CellPlan } from "./chart-cell";
import { ExampleBug } from "./chart-example";
import { LINE, U, chartLayout, type ChartLabel, type ChartLayout, type LabelPart } from "./chart-layout";
import { UNREADABLE, buttonFor, groupAgents, highlight, shortName, shownAgents, type Focused, type Group } from "./chart-model";
import { useBugMotion, type Stand } from "./chart-motion";
import { Trails } from "./chart-trails";
import type { Selection } from "./selection";

import "./chart.css";

export interface StateChartProps {
  live: LiveSnapshot;
  history: HistorySnapshot;
  selection: Selection;
  onSelect: (selection: Selection) => void;
  control: AgentControl;
}

const DAY_MS = 24 * 3_600_000;
const NOBODY: Group = { list: [], older: 0, total: 0 };
const NO_GROUPS = Object.fromEntries(STATE_ORDER.map((id) => [id, NOBODY])) as Record<AgentStateId, Group>;

/** Scroll to a part of the page; `search` also sets its filter. */
function goTo(id: "work" | "history") {
  if (id === "work") updateSearch((p) => p.set("work", "ready"));
  const smooth = !window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  // After the filter is on screen, so the list has its height.
  requestAnimationFrame(() =>
    document.getElementById(id)?.scrollIntoView({ behavior: smooth ? "smooth" : "auto", block: "start" }),
  );
}

const PART_TARGET = { ready: "work", finished: "history" } as const;

function Part({ part }: { part: LabelPart }) {
  if (!part.link) return <>{part.text}</>;
  const target = PART_TARGET[part.link];
  return (
    <a
      className="chart-link"
      href={target === "work" ? "?work=ready#work" : "#history"}
      aria-label={part.link === "ready" ? part.text + " to claim: show them" : "Finished " + part.text + ": show them"}
      onClick={(e) => {
        e.preventDefault();
        goTo(target);
      }}
    >
      {part.text}
    </a>
  );
}

function TrailLabel({ label, lit, dim }: { label: ChartLabel; lit: boolean; dim: boolean }) {
  const hasLink = label.parts.some((p) => p.link);
  return (
    <span
      className="absolute font-pixel text-[11px] leading-[14px] whitespace-pre"
      style={{
        left: label.x,
        top: label.y,
        color: lit ? "#fafafa" : dim ? "#8b8b94" : "#a1a1aa",
      }}
      // The words alone only name a drawn line; the numbers lead somewhere.
      aria-hidden={hasLink ? undefined : true}
    >
      {label.parts.map((part, i) => (
        <span key={i} aria-hidden={hasLink && !part.link ? true : undefined}>
          {i > 0 && " "}
          <Part part={part} />
        </span>
      ))}
    </span>
  );
}

function TipBody({ agent }: { agent: LiveAgent }) {
  const now = useNow();
  if (agent.name === UNREADABLE) return <>A presence record that can't be read.</>;
  const [first, ...rest] = agent.work;
  return (
    <span className="block">
      <span className="block font-pixel text-[11px] leading-[14px]">{agent.name}</span>
      <span className="block" style={{ color: agent.state === "offline" ? "#a1a1aa" : `var(--state-${agent.state})` }}>
        {AGENT_STATES[agent.state].label}
        {agent.stopped && ", stopped by you"}
        {!agent.reports && ", sends no heartbeat"}
      </span>
      {first && (
        <span className="block">
          {first.title}
          {rest.length > 0 && " and " + rest.length + " more"}
        </span>
      )}
      <span className="block text-muted-foreground">
        {first?.leaseEndsAt != null && agent.state !== "offline"
          ? timeLeft(first.leaseEndsAt - now) + " left on the lease"
          : agent.lastSeen !== null
            ? "Last heartbeat " + ago(now - agent.lastSeen) + " ago"
            : ""}
      </span>
    </span>
  );
}

/** The next bug in the direction of an arrow key, by where the bugs stand. */
function neighbour(plan: CellPlan, from: string, key: string): string | undefined {
  const names = plan.shown.map((p) => p.agent.name);
  const at = names.indexOf(from);
  if (at < 0) return undefined;
  if (key === "Home") return names[0];
  if (key === "End") return names[names.length - 1];
  const dir = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[key];
  if (!dir) return undefined;
  const [dx, dy] = dir;
  const here = plan.shown[at].slot;
  const ahead = plan.shown
    .map((p, i) => ({ i, along: (p.slot.x - here.x) * dx + (p.slot.y - here.y) * dy, aside: Math.abs((p.slot.x - here.x) * dy + (p.slot.y - here.y) * dx) }))
    .filter((c) => c.along > 0)
    .sort((a, b) => a.aside - b.aside || a.along - b.along);
  if (ahead.length) return names[ahead[0].i];
  return names[at + (dx + dy > 0 ? 1 : -1)];
}

export function StateChart({ live, history, selection, onSelect, control }: StateChartProps) {
  const [measure, width] = useWidth<HTMLElement>();
  const section = useRef<HTMLElement | null>(null);
  const setSection = useCallback(
    (el: HTMLElement | null) => {
      section.current = el;
      measure(el);
    },
    [measure],
  );
  const now = useNow(30_000);
  const touch = useMedia("(pointer: coarse)");
  const dpr = useDevicePixelRatio();
  const tip = useTooltip<string>();
  const [cursor, setCursor] = useState<Partial<Record<AgentStateId, string>>>({});
  const [pointed, setPointed] = useState<string | null>(null);
  /** The agent whose Pause or Resume button was pressed here. */
  const [sent, setSent] = useState<string | null>(null);
  /** The focused bug or button: it follows the agent when it is rebuilt. */
  const holdFocus = useRef<{ name: string; el: Element } | null>(null);

  const agents = useMemo(() => live.agents && shownAgents(live.agents), [live.agents]);
  const byName = useMemo(() => new Map((agents ?? []).map((a) => [a.name, a])), [agents]);
  const chosen = selection?.kind === "agent" ? byName.get(selection.name) : undefined;
  const online = agents?.filter((a) => a.state !== "offline").length ?? 0;
  const ready = live.work ? live.work.filter((w) => w.state === "ready").length : null;
  const finished = history.spans ? finishedSince(history.spans, now - DAY_MS).length : null;
  const button = chosen ? buttonFor(chosen) : null;
  const keep = chosen?.name;

  const paused = agents?.filter((a) => a.state === "paused").length ?? 0;
  const layout = useMemo(
    () => (width ? chartLayout(width, { online, ready, finished, paused, button }) : null),
    [width, online, ready, finished, paused, button],
  );
  const groups = useMemo(() => (agents ? groupAgents(agents, now, keep) : NO_GROUPS), [agents, now, keep]);
  const plan = useMemo(
    () => layout && planCells({ layout, groups, agents: agents ?? [], button, touch, keep }),
    [layout, groups, agents, button, touch, keep],
  );
  const stands = useMemo(() => {
    const out = new Map<string, Stand>();
    for (const [name, s] of plan?.stands ?? []) {
      out.set(name, { centre: s.centre, scale: s.scale, state: s.agent.state, lastSeen: s.agent.lastSeen });
    }
    return out;
  }, [plan]);

  const motion = useBugMotion({ layout, stands, moves: live.moves, agentsAt: live.agentsAt });

  const elements = useRef(new Map<string, HTMLButtonElement>());
  const refs = useRef(new Map<string, (el: HTMLButtonElement | null) => void>());
  const { register } = motion;
  const refFor = (name: string) => {
    let ref = refs.current.get(name);
    if (!ref) {
      ref = (el) => {
        if (el) elements.current.set(name, el);
        else elements.current.delete(name);
        register(name, el);
      };
      refs.current.set(name, ref);
    }
    return ref;
  };

  const focused: Focused = chosen ? { agent: chosen } : selection?.kind === "state" ? { state: selection.id } : null;
  const pointedAgent = pointed ? byName.get(pointed) : undefined;
  const focusKey = JSON.stringify([selection, pointed, chosen?.state, pointedAgent?.state]);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const focus = useMemo(() => highlight(focused, pointedAgent ?? null), [focusKey]);

  // A bug that changes its cell is a new element: the focus goes with the agent.
  // Only then: while the focus merely moves on, it is on the body for a moment.
  useLayoutEffect(() => {
    const held = holdFocus.current;
    if (held && !held.el.isConnected && document.activeElement === document.body) {
      elements.current.get(held.name)?.focus({ preventScroll: true });
    }
  });
  useEffect(() => {
    const away = (e: globalThis.PointerEvent) => {
      if (!section.current?.contains(e.target as Node)) holdFocus.current = null;
    };
    document.addEventListener("pointerdown", away, true);
    return () => document.removeEventListener("pointerdown", away, true);
  }, []);

  // The sprites are sharp only when the chart starts on a device pixel.
  const nudge = useDeviceNudge(section);

  const bugOf = (target: EventTarget) => (target as Element).closest<HTMLElement>("[data-bug]");

  const point = (el: HTMLElement | null, show: boolean) => {
    const name = el?.dataset.bug ?? null;
    setPointed(name);
    if (el && name && show) tip.show(el, name);
    else tip.hide();
  };
  const onPointerOver = (e: PointerEvent) => {
    if (e.pointerType === "touch") return;
    const bug = bugOf(e.target);
    if ((bug?.dataset.bug ?? null) !== pointed) point(bug, true);
  };
  const onFocus = (e: FocusEvent) => {
    const bug = bugOf(e.target);
    holdFocus.current = bug ? { name: bug.dataset.bug!, el: bug } : null;
    if (!bug) return;
    const agent = byName.get(bug.dataset.bug!);
    if (agent) setCursor((c) => ({ ...c, [agent.state]: agent.name }));
    if (bug.matches(":focus-visible")) point(bug, true);
  };
  const onBlur = (e: FocusEvent) => {
    if (e.relatedTarget && !section.current?.contains(e.relatedTarget as Node)) holdFocus.current = null;
    if (e.relatedTarget) point(null, false);
  };
  const onClick = (e: MouseEvent) => {
    const bug = bugOf(e.target);
    if (bug) {
      tip.hide();
      onSelect({ kind: "agent", name: bug.dataset.bug! });
    } else if (!(e.target as Element).closest("button, a")) {
      holdFocus.current = null;
      onSelect(null);
    }
  };

  const onKeyDown = (id: AgentStateId) => (e: KeyboardEvent) => {
    const bug = bugOf(e.target);
    if (!bug || !plan || e.altKey || e.ctrlKey || e.metaKey) return;
    if (!/^(Arrow(Left|Right|Up|Down)|Home|End)$/.test(e.key)) return;
    e.preventDefault();
    const next = neighbour(plan.cells[id], bug.dataset.bug!, e.key);
    if (next) elements.current.get(next)?.focus();
  };

  const act = (agent: LiveAgent) => {
    setSent(agent.name);
    if (document.activeElement) holdFocus.current = { name: agent.name, el: document.activeElement };
    void control.run(agent.name, agent.state === "paused" ? "resume" : "pause");
  };

  return (
    <section ref={setSection} aria-label="Agent states" className="chart relative min-w-0 self-start">
      {layout && plan && (
        <div
          className="relative select-none"
          // A multiple of 4 is whole device pixels at 125%, for what follows.
          style={{ height: Math.ceil(layout.height / 4) * 4, ...nudge }}
          onClick={onClick}
          onPointerOver={onPointerOver}
          onPointerLeave={() => point(null, false)}
          onFocus={onFocus}
          onBlur={onBlur}
        >
          <Ground layout={layout} groups={groups} selection={selection} chosen={chosen} focus={focus} />
          <Trails layout={layout} focus={focus} lit={motion.lit} />

          {STATE_ORDER.map((id) => {
            const cell = layout.cells[id];
            const here = plan.cells[id];
            const total = groups[id].total;
            const strip = isStrip(layout, id);
            const colour = !total ? "#8b8b94" : id === "offline" ? "#a1a1aa" : `var(--state-${id})`;
            const names = here.shown.map((p) => p.agent.name);
            const tabbable = [cursor[id], keep].find((n) => n && names.includes(n)) ?? names[0];
            const { label, means } = AGENT_STATES[id];
            const holdsButton = button === id && chosen;
            const titleWidth = strip ? stripTitle(layout) - 2 * U : cell.w - 2 * U;
            const count = agents ? total : "";
            return (
              <div
                key={id}
                role="group"
                aria-label={agents ? label + ", " + plural(total, "agent", "agents") : label}
                onKeyDown={onKeyDown(id)}
              >
                <button
                  type="button"
                  className="chart-title absolute flex items-center justify-between gap-3 font-pixel text-[22px] leading-[28px]"
                  style={{ left: cell.x + U, top: cell.y + (touch ? 0 : 8), width: titleWidth, height: touch ? 44 : 28 }}
                  aria-pressed={selection?.kind === "state" && selection.id === id}
                  aria-label={(agents ? label + ", " + plural(total, "agent", "agents") : label) + ", " + means}
                  onClick={() => onSelect({ kind: "state", id })}
                >
                  <span style={{ color: colour }}>{label}</span>
                  {!strip && <span style={{ color: total ? "#fafafa" : "#8b8b94" }}>{count}</span>}
                </button>
                {strip && (
                  <span
                    aria-hidden="true"
                    className="pointer-events-none absolute font-pixel text-[22px] leading-[28px]"
                    style={{ right: layout.width - cell.x - cell.w + U, top: cell.y + 8, color: total ? "#fafafa" : "#8b8b94" }}
                  >
                    {count}
                  </span>
                )}
                {motion.fresh.has(id) && (
                  <span
                    className="absolute border border-zinc-300 px-1 font-pixel text-[11px] leading-[14px]"
                    style={{ left: cell.x + U + label.length * 14 + 8, top: cell.y + 14 }}
                  >
                    new
                  </span>
                )}
                {id === "offline" && (
                  <span
                    aria-hidden="true"
                    className="pointer-events-none absolute text-xs leading-4 text-muted-foreground"
                    style={{ left: cell.x + U, top: cell.y + 3 * U + 5 }}
                  >
                    no heartbeat
                  </span>
                )}
                {!strip && id !== "paused" && !layout.compact && !holdsButton && (
                  <span
                    aria-hidden="true"
                    className="pointer-events-none absolute truncate text-xs leading-4 text-muted-foreground"
                    style={{ left: cell.x + U, top: cell.y + 3 * U + 1, width: cell.w - 2 * U }}
                  >
                    {means}
                  </span>
                )}

                {here.shown.map(({ agent, slot }) => {
                  const corner = spriteCorner(slot, here.mode, here.scale);
                  // Put the drawing, not its box, on whole device pixels.
                  const box = pixelBox(11, 10, here.scale, dpr);
                  const snapped = (v: number, margin: number) => onPixel(v + margin, dpr) - margin;
                  const inset = corner.x - slot.x;
                  return (
                    <ChartBug
                      key={agent.name}
                      agent={agent}
                      labelled={here.mode === "labelled"}
                      scale={here.scale}
                      left={snapped(corner.x, box.marginX) - inset}
                      top={snapped(corner.y, box.marginY)}
                      width={slot.w}
                      height={slot.h}
                      selected={agent.name === keep}
                      faded={keep !== undefined && agent.name !== keep}
                      buttonRef={refFor(agent.name)}
                      tabIndex={agent.name === tabbable ? 0 : -1}
                    />
                  );
                })}

                {here.more && (
                  <button
                    type="button"
                    className="absolute flex flex-col justify-center text-left font-pixel text-[11px] leading-[14px] text-foreground hover:underline"
                    style={{ left: here.more.slot.x, top: here.more.slot.y, height: Math.max(here.more.slot.h, 28), minWidth: here.more.slot.w }}
                    aria-label={
                      here.more.older
                        ? here.more.hidden + here.more.older + " more offline agents, show all"
                        : here.more.hidden + " more agents in " + label + ", show all"
                    }
                    onClick={() => onSelect({ kind: "state", id })}
                  >
                    <span>+{here.more.hidden + here.more.older}</span>
                    {here.more.older > 0 && <span className="text-muted-foreground">older</span>}
                  </button>
                )}

                {holdsButton && (
                  <Action
                    layout={layout}
                    id={id}
                    agent={chosen}
                    busy={control.pending && sent === chosen.name}
                    error={sent === chosen.name ? control.error : ""}
                    onPress={() => act(chosen)}
                  />
                )}
              </div>
            );
          })}

          {/* After the cells, so the tab order reads states before numbers. */}
          {layout.labels.map((label) => {
            if (label.key === "online") return null;
            const lit = label.ids.some((i) => focus.march.has(i) || focus.bright.has(i));
            return <TrailLabel key={label.key} label={label} lit={lit} dim={focus.dim && !lit} />;
          })}

          {agents?.length === 0 && <ExampleBug layout={layout} />}
          <PixelTooltip tip={tip}>
            {(name) => {
              const agent = byName.get(name);
              return agent ? <TipBody agent={agent} /> : null;
            }}
          </PixelTooltip>
        </div>
      )}
    </section>
  );
}

interface ActionProps {
  layout: ChartLayout;
  id: AgentStateId;
  agent: LiveAgent;
  busy: boolean;
  error: string;
  onPress: () => void;
}

/** Firing a transition from the diagram. */
function Action({ layout, id, agent, busy, error, onPress }: ActionProps) {
  const cell = layout.cells[id];
  const resume = agent.state === "paused";
  const paused = id === "paused";
  const top = paused ? cell.y + cell.h - 4 * U + 3 : cell.y + 3 * U;
  // The Paused cell is narrow and its button names an agent: nearly full width.
  const inset = paused ? 6 : U;
  const room = cell.w - 2 * inset;
  return (
    <div className={cn("absolute z-10 flex", paused && !layout.compact && "justify-center")} style={{ left: cell.x + inset, top, width: room }}>
      <PixelButton
        icon={resume ? "play" : "pause"}
        tint={resume ? (id as AgentStateId) : "paused"}
        busy={busy}
        aria-label={resume ? "Resume " + agent.name : "Pause " + agent.name}
        title={agent.name}
        className="max-w-full gap-1.5 px-2 whitespace-nowrap"
        onClick={onPress}
      >
        {/* One line: a long name is cut, the button keeps the full one. */}
        <span className="min-w-0 truncate">{resume ? "Resume here" : "Pause " + shortName(agent.name, agent.name.length > 15 ? 12 : 15)}</span>
      </PixelButton>
      {error && (
        <p
          role="alert"
          className="absolute top-full left-0 z-30 mt-1 w-max max-w-[220px] border border-destructive bg-zinc-950 px-2 py-1 text-xs leading-4 text-red-300 [overflow-wrap:anywhere]"
        >
          {error}
        </p>
      )}
    </div>
  );
}

interface GroundProps {
  layout: ChartLayout;
  groups: Record<AgentStateId, Group>;
  selection: Selection;
  chosen: LiveAgent | undefined;
  focus: ReturnType<typeof highlight>;
}

/** The Online region and the cells, under the trails. */
function Ground({ layout, groups, selection, chosen, focus }: GroundProps) {
  const { online, cells } = layout;
  const head = layout.labels.find((l) => l.key === "online")!;
  const goals = new Set<AgentStateId>(chosen ? [chosen.state] : []);
  if (chosen) {
    const to = buttonFor(chosen);
    if (to) goals.add(to);
  }
  return (
    <>
      <div
        className="pixel-panel absolute"
        style={
          {
            left: online.x,
            top: online.y,
            width: online.w,
            height: online.h,
            "--panel-step": "6px",
            "--panel-fill": "#0c0c0f",
          } as CSSProperties
        }
      />
      <span className="absolute font-pixel text-[11px] text-foreground" style={{ left: head.x, top: head.y, lineHeight: LINE + "px" }}>
        {head.parts[0].text}
      </span>
      <span
        className="absolute truncate text-xs text-muted-foreground"
        style={{ left: head.x + head.w + U, top: head.y - 1, lineHeight: "16px", maxWidth: online.w - head.x - head.w - 2 * U }}
      >
        heartbeat in the last 2 min
      </span>
      {STATE_ORDER.map((id) => {
        const cell = cells[id];
        const picked = selection?.kind === "state" && selection.id === id;
        const aside = chosen !== undefined && !goals.has(id);
        const occupied = groups[id].total > 0;
        const style = {
          left: cell.x,
          top: cell.y,
          width: cell.w,
          height: cell.h,
          // The strips have no state colour to speak of: offline is grey.
          ...(picked && { "--panel-border": `var(--state-${id})` }),
          ...(!picked && aside && { "--panel-border": "#1c1c20", "--panel-fill": "#0e0e11" }),
          ...(chosen && focus.dim && goals.has(id) && id !== chosen.state && { "--panel-border": `var(--state-${id})` }),
        } as CSSProperties;
        return <PixelPanel key={id} tint={occupied ? id : undefined} className="!absolute" style={style} />;
      })}
    </>
  );
}
