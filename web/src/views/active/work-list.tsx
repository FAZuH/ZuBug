// "What is there to do, who has it, what is stuck?" Grouped by that, with
// filters kept in the URL as `work=` and `kind=`.
import { useCallback, useEffect, useId, useMemo, useRef, useState, type CSSProperties } from "react";

import { Bug } from "@/components/bug";
import { SectionHeader } from "@/components/page-header";
import { PixelButton, PixelToggle } from "@/components/pixel-button";
import { PixelIcon } from "@/components/pixel-icon";
import { PixelPanel } from "@/components/pixel-panel";
import { plural } from "@/lib/format";
import type { LiveSnapshot } from "@/lib/live";
import { updateSearch } from "@/lib/router";
import { useNow } from "@/lib/use-now";
import { useWidth } from "@/lib/use-width";
import type { WorkItem } from "@/lib/work";

import { selectionFromSearch, type Selection } from "./selection";
import {
  ALWAYS,
  DEFAULT_STATES,
  FILTERS,
  facets,
  filterOf,
  filtersActive,
  groupWork,
  kindRow,
  matches,
  orderWork,
  readFilters,
  writeFilters,
  type Filter,
  type Filters,
  type KindCount,
} from "./work-order";
import { FILTER_LOOK, WorkRow, rowAgent } from "./work-row";

import "./work.css";

export interface WorkListProps {
  live: LiveSnapshot;
  /** The URL query; `work=` and `kind=` are the list's filters. */
  search: string;
  onSelect: (selection: Selection) => void;
}

const SHOWN = 40;

function toggled<T>(list: Iterable<T>, value: T): T[] {
  const set = new Set(list);
  if (!set.delete(value)) set.add(value);
  return [...set];
}

interface FilterBarProps {
  items: WorkItem[];
  filters: Filters;
  onChange: (states: ReadonlySet<Filter>, kinds: string[]) => void;
}

interface KindToggleProps {
  kind: KindCount;
  chosen: readonly string[];
  onToggle: (kind: string) => void;
}

function KindToggle({ kind: [name, count], chosen, onToggle }: KindToggleProps) {
  return (
    <PixelToggle pressed={chosen.includes(name)} count={count} onClick={() => onToggle(name)}>
      {name}
    </PixelToggle>
  );
}

interface MoreKindsProps {
  id: string;
  kinds: readonly KindCount[];
  chosen: readonly string[];
  onToggle: (kind: string) => void;
  onClose: () => void;
}

/** The kinds that are not in the row: found by name, in a box that scrolls. */
function MoreKinds({ id, kinds, chosen, onToggle, onClose }: MoreKindsProps) {
  const [query, setQuery] = useState("");
  const wanted = query.trim().toLowerCase();
  // By name: a poll must not move them about.
  const byName = [...kinds].sort(([a], [b]) => a.localeCompare(b));
  const found = byName.filter(([name]) => name.toLowerCase().includes(wanted));
  return (
    <PixelPanel
      id={id}
      className="work-frame flex min-w-0 flex-col gap-2 p-3"
      onKeyDown={(e) => {
        if (e.key !== "Escape") return;
        // Also tells the page to leave its selection alone.
        e.preventDefault();
        if (query) setQuery("");
        else onClose();
      }}
    >
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
        <input
          type="search"
          className="work-find h-[33px] w-full min-w-0 max-w-72 px-2 text-base md:text-[13px] pointer-coarse:h-11"
          aria-label="Find a kind by name"
          placeholder="Find a kind"
          autoComplete="off"
          spellCheck={false}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        <p role="status" className="text-sm text-muted-foreground">
          {wanted ? found.length + " of " + plural(kinds.length, "kind", "kinds") : plural(kinds.length, "kind", "kinds")}
        </p>
      </div>
      {found.length === 0 ? (
        <p className="text-sm text-muted-foreground [overflow-wrap:anywhere]">No kind has that in its name.</p>
      ) : (
        <div className="flex max-h-[min(264px,45vh)] flex-wrap content-start gap-2 overflow-y-auto p-1">
          {found.map((kind) => (
            <KindToggle key={kind[0]} kind={kind} chosen={chosen} onToggle={onToggle} />
          ))}
        </div>
      )}
    </PixelPanel>
  );
}

/** Below this the row of kinds may take a second line. */
const NARROW = 560;
/** "Only" and the "more" button. */
const BESIDE_KINDS = 180;

interface KindFilterProps {
  offered: KindCount[];
  filters: Filters;
  onChange: FilterBarProps["onChange"];
}

function KindFilter({ offered, filters, onChange }: KindFilterProps) {
  const [measure, width] = useWidth();
  const [open, setOpen] = useState(false);
  const panelId = useId();
  const moreRef = useRef<HTMLButtonElement>(null);

  // A chosen kind gets a place in the row and keeps it when released, so no
  // button leaves from under the pointer. While the others are open the row
  // stands still. Other states: start again.
  const states = FILTERS.filter((f) => filters.states.has(f)).join();
  const [kept, setKept] = useState(() => ({ states, kinds: new Set(filters.kinds) }));
  if (kept.states !== states) setKept({ states, kinds: new Set(filters.kinds) });
  else if (!open && filters.kinds.some((k) => !kept.kinds.has(k))) {
    setKept({ states, kinds: new Set([...kept.kinds, ...filters.kinds]) });
  }

  const room = (width < NARROW ? 2 * width : width) - BESIDE_KINDS;
  const { row, rest } = kindRow(offered, kept.kinds, room);
  if (open && rest.length === 0) setOpen(false);
  if (offered.length < 2 && filters.kinds.length === 0 && kept.kinds.size === 0) return null;

  const toggle = (kind: string) => onChange(filters.states, toggled(filters.kinds, kind));
  const close = () => {
    setOpen(false);
    moreRef.current?.focus();
  };

  return (
    <div role="group" aria-label="Only these kinds" className="flex min-w-0 flex-col gap-2">
      <div ref={measure} className="flex min-w-0 flex-wrap items-center gap-2">
        <span aria-hidden="true" className="text-sm text-muted-foreground">
          Only
        </span>
        {row.map((kind) => (
          <KindToggle key={kind[0]} kind={kind} chosen={filters.kinds} onToggle={toggle} />
        ))}
        {rest.length > 0 && (
          <PixelButton ref={moreRef} aria-expanded={open} aria-controls={open ? panelId : undefined} onClick={() => setOpen((v) => !v)}>
            {open ? "Fewer kinds" : "+" + rest.length + " more " + (rest.length === 1 ? "kind" : "kinds")}
          </PixelButton>
        )}
      </div>
      {open && <MoreKinds id={panelId} kinds={rest} chosen={filters.kinds} onToggle={toggle} onClose={close} />}
    </div>
  );
}

function FilterBar({ items, filters, onChange }: FilterBarProps) {
  const counts = facets(items, filters);
  const existing = new Set(items.map(filterOf));
  return (
    <div className="flex min-w-0 flex-col gap-2">
      <div role="group" aria-label="Show by state" className="flex flex-wrap gap-2">
        {FILTERS.filter((f) => ALWAYS.has(f) || existing.has(f)).map((filter) => (
          <PixelToggle
            key={filter}
            pressed={filters.states.has(filter)}
            count={counts.states[filter]}
            mark={
              <span style={{ color: FILTER_LOOK[filter].color }} className="flex">
                <PixelIcon name={FILTER_LOOK[filter].icon} size={12} />
              </span>
            }
            onClick={() => onChange(new Set(toggled(filters.states, filter)), filters.kinds)}
          >
            {FILTER_LOOK[filter].label}
          </PixelToggle>
        ))}
      </div>
      <KindFilter offered={counts.kinds} filters={filters} onChange={onChange} />
    </div>
  );
}

/** "Blocked, Claimed; kind poc", for a filter that matches nothing. */
function chosenWords(filters: Filters, items: WorkItem[]): string {
  const existing = new Set(items.map(filterOf));
  const chosen = FILTERS.filter((f) => f !== "other" && filters.states.has(f));
  // Only what has a toggle is named, unless that leaves nothing to name.
  const offered = chosen.filter((f) => ALWAYS.has(f) || existing.has(f));
  const states = (offered.length ? offered : chosen).map((f) => FILTER_LOOK[f].label.toLowerCase());
  const words = states.length ? states.join(" or ") : "no state";
  return filters.kinds.length ? words + ", only " + filters.kinds.join(" or ") : words;
}

export function WorkList({ live, search, onSelect }: WorkListProps) {
  const now = useNow(60_000);
  const [measure, width] = useWidth();
  const filters = useMemo(() => readFilters(search), [search]);
  const [all, setAll] = useState(false);

  const items = live.work;
  const listed = useMemo(() => orderWork((items ?? []).filter((w) => matches(w, filters)), now), [items, filters, now]);
  const shown = all ? listed : listed.slice(0, SHOWN);
  const groups = groupWork(shown);
  // A group's number counts all of it, also what is behind "Show all".
  const totals = useMemo(() => new Map(groupWork(listed).map((g) => [g.filter, g.rows.length])), [listed]);

  // The page knows which agent is selected; its rows are marked here too.
  const selection = selectionFromSearch(search);
  const selectedName = selection?.kind === "agent" ? selection.name : "";
  const states = useMemo(() => new Map((live.agents ?? []).map((a) => [a.name, a.state])), [live.agents]);

  const select = useRef(onSelect);
  select.current = onSelect;
  const onAgent = useCallback((name: string) => select.current({ kind: "agent", name }), []);

  // A link to "blocked work" from elsewhere must show the list, which is far down.
  const asked = new URLSearchParams(search).get("work");
  const own = useRef<string | null>(null);
  const ready = items !== null;
  useEffect(() => {
    if (!ready || asked === null || asked === own.current) return;
    own.current = asked;
    if (!window.history.state?.scrollY) document.getElementById("work")?.scrollIntoView({ block: "start" });
  }, [asked, ready]);

  const change = (next: ReadonlySet<Filter>, kinds: string[]) =>
    updateSearch((p) => {
      writeFilters(p, next, kinds);
      own.current = p.get("work");
    });

  const blank = (text: string, clear?: boolean) => (
    <div className="flex min-h-[132px] flex-col items-center justify-center gap-2 px-3 py-4 text-center">
      <Bug name="nobody" state="offline" scale={3} still />
      <p className="text-sm text-muted-foreground [overflow-wrap:anywhere]">{text}</p>
      {clear && <PixelButton onClick={() => change(new Set(DEFAULT_STATES), [])}>Clear filters</PixelButton>}
    </div>
  );

  return (
    <section id="work" aria-labelledby="work-title" className="flex min-w-0 flex-col gap-3">
      <SectionHeader id="work-title" title="Work" />
      {items !== null && items.length > 0 && <FilterBar items={items} filters={filters} onChange={change} />}
      <PixelPanel className="work-frame px-3 py-2">
        <div ref={measure} className="@container min-w-0">
          {items === null ? (
            blank(live.workError ? "No work to show." : "Loading work.")
          ) : items.length === 0 ? (
            blank("No work yet. Work shows up here when a hunt adds it.")
          ) : listed.length === 0 ? (
            blank("No work matches: " + chosenWords(filters, items) + ".", filtersActive(filters))
          ) : (
            groups.map(({ filter, rows }) => (
              <div key={filter} className="pb-2 last:pb-0">
                <h3
                  id={"work-" + filter}
                  className="flex items-center gap-2 pb-1 pt-2 font-pixel text-[11px] leading-[14px]"
                  style={{ color: FILTER_LOOK[filter].color } as CSSProperties}
                >
                  <span>{FILTER_LOOK[filter].label}</span>
                  <span className="text-foreground">{totals.get(filter)}</span>
                  <span aria-hidden="true" className="work-trail min-w-0 flex-1" />
                </h3>
                <ul aria-labelledby={"work-" + filter}>
                  {rows.map((item) => {
                    const name = rowAgent(item);
                    return (
                      <WorkRow
                        key={item.id}
                        item={item}
                        agentState={states.get(name) ?? "offline"}
                        selected={name !== "" && name === selectedName}
                        width={width}
                        onAgent={onAgent}
                      />
                    );
                  })}
                </ul>
              </div>
            ))
          )}
          {listed.length > SHOWN && (
            <div className="flex justify-center border-t border-dotted border-[#232327] py-2">
              <PixelButton aria-expanded={all} onClick={() => setAll((v) => !v)}>
                {all ? "Show fewer" : "Show all " + listed.length}
              </PixelButton>
            </div>
          )}
        </div>
      </PixelPanel>
    </section>
  );
}
