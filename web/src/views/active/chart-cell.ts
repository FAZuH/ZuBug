// Which room the bugs of each cell get, and where each agent then stands. Pure.
import { STATE_ORDER, type AgentStateId, type LiveAgent } from "@/lib/agent-machine";

import { U, slotsFor, type ChartLayout, type Point, type Rect, type SlotOptions, type Slots } from "./chart-layout";
import type { Group } from "./chart-model";

/** Offline always, Paused on a phone: a flat strip with its title at the left. */
export function isStrip(layout: ChartLayout, id: AgentStateId): boolean {
  return id === "offline" || (layout.compact && id === "paused");
}

/** Room for the title at the left of a strip. */
export const stripTitle = (layout: ChartLayout) => (layout.compact ? 11 : 17) * U;

function options(layout: ChartLayout, id: AgentStateId, button: boolean, touch: boolean): SlotOptions {
  const cell = layout.cells[id];
  const shared = { labels: true, minPitch: touch ? 44 : 0 };
  const foot = button && id === "paused" ? 4 * U : 0;
  if (isStrip(layout, id)) {
    // Centre one row of full-size bugs; the count sits at the right.
    const head = Math.max(U, Math.floor((cell.h - foot - 46) / 2));
    return { ...shared, head, foot, left: stripTitle(layout), right: 5 * U, step: 4 * U };
  }
  if (id === "paused") return { ...shared, head: 4 * U, foot, step: 4 * U };
  const head = (button ? 6.5 : layout.compact ? 3.5 : 5) * U;
  return { ...shared, head, step: (layout.compact || button ? 4 : 5) * U };
}

export interface Placed {
  agent: LiveAgent;
  slot: Rect;
}

export interface CellPlan {
  mode: Slots["mode"];
  scale: Slots["scale"];
  shown: Placed[];
  /** Where "+n" goes, and what it counts. */
  more: { slot: Rect; hidden: number; older: number } | null;
}

export interface Plan {
  cells: Record<AgentStateId, CellPlan>;
  /** Every agent, also those without a bug: they stand where "+n" is. */
  stands: Map<string, { agent: LiveAgent; centre: Point; scale: number }>;
}

export interface PlanInput {
  layout: ChartLayout;
  groups: Record<AgentStateId, Group>;
  agents: LiveAgent[];
  button: AgentStateId | null;
  touch: boolean;
  /** This agent gets a bug even in a full cell. */
  keep?: string;
}

/** The middle of a sprite that stands in a slot. */
export function spriteCorner(slot: Rect, mode: Slots["mode"], scale: number): Point {
  return { x: mode === "labelled" ? slot.x : slot.x + Math.round((slot.w - 11 * scale) / 2), y: slot.y };
}

export function planCells({ layout, groups, agents, button, touch, keep }: PlanInput): Plan {
  const cells = {} as Record<AgentStateId, CellPlan>;
  const stands: Plan["stands"] = new Map();
  const centreOf = (slot: Rect, mode: Slots["mode"], scale: number) => {
    const corner = spriteCorner(slot, mode, scale);
    return { x: corner.x + 5.5 * scale, y: corner.y + 5 * scale };
  };
  for (const id of STATE_ORDER) {
    const { list, older } = groups[id];
    const cell = layout.cells[id];
    const got = slotsFor(cell, list.length, options(layout, id, button === id, touch), older);
    const order = [...list];
    const at = order.findIndex((a) => a.name === keep);
    const last = got.slots.length - 1;
    if (at > last && last >= 0) [order[last], order[at]] = [order[at], order[last]];
    cells[id] = {
      mode: got.mode,
      scale: got.scale,
      shown: got.slots.map((slot, i) => ({ agent: order[i], slot })),
      more: got.more ? { slot: got.more, hidden: got.hidden, older } : null,
    };
    for (const { agent, slot } of cells[id].shown) {
      stands.set(agent.name, { agent, centre: centreOf(slot, got.mode, got.scale), scale: got.scale });
    }
    const fallback = got.more ?? { x: cell.x + U, y: cell.y + 4 * U, w: 22, h: 20 };
    for (const agent of agents) {
      if (agent.state === id && !stands.has(agent.name)) {
        stands.set(agent.name, { agent, centre: centreOf(fallback, "grid", 2), scale: 2 });
      }
    }
  }
  return { cells, stands };
}
