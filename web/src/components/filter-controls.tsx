import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import type { ComponentProps, ReactNode, RefObject } from "react";

import { CloseIcon } from "@/components/icons";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { TableHead } from "@/components/ui/table";
import {
  multiValues,
  nextSort,
  writeMulti,
  writeSort,
  type SortDir,
  type SortState,
} from "@/lib/filters";
import { popoverShift } from "@/lib/popover-shift";
import { updateSearch } from "@/lib/router";
import { cn } from "@/lib/utils";

// Shared list-page filter controls. Hand-rolled (no popover/listbox
// dependency): outside-click close, Escape, keyboard arrows/enter and the
// matching ARIA roles. Every control reads and writes the URL query string,
// which stays the single source of truth for the page's filters.

function ChevronDownIcon(props: ComponentProps<"svg">) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.75}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      {...props}
    >
      <path d="m6 9 6 6 6-6" />
    </svg>
  );
}

/** Close a popover on outside mousedown. */
function useOutsideClose(
  open: boolean,
  rootRef: RefObject<HTMLElement | null>,
  close: () => void,
) {
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) close();
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [open, rootRef, close]);
}

function useValueOptions(field: string, query: string, enabled: boolean): string[] {
  const [options, setOptions] = useState<string[]>([]);
  useEffect(() => {
    if (!enabled || !field) return;
    const ctrl = new AbortController();
    const timer = setTimeout(() => {
      const qs = new URLSearchParams({ field, limit: "50" });
      if (query.trim()) qs.set("q", query.trim());
      fetch("/api/values?" + qs.toString(), {
        signal: ctrl.signal,
        credentials: "same-origin",
      })
        .then((r) => (r.ok ? r.json() : { values: [] }))
        .then((d: { values?: unknown }) => {
          setOptions(Array.isArray(d.values) ? d.values.map(String) : []);
        })
        .catch((e: unknown) => {
          if ((e as { name?: string } | null)?.name !== "AbortError") setOptions([]);
        });
    }, 250);
    return () => {
      clearTimeout(timer);
      ctrl.abort();
    };
  }, [field, query, enabled]);
  return options;
}

/** Checkbox popover bound to a repeated URL param. */
export function MultiSelect({
  id,
  label,
  paramKey,
  search,
  options,
  field,
}: {
  id?: string;
  label: string;
  paramKey: string;
  search: string;
  options?: string[];
  /** When set, options come from /api/values and the popover gains a filter box. */
  field?: string;
}) {
  const selected = multiValues(new URLSearchParams(search), paramKey);
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const rootRef = useRef<HTMLDivElement>(null);
  const idBase = useId();
  const fetched = useValueOptions(field ?? "", query, open && Boolean(field));
  const shown = options ?? fetched;

  const close = () => {
    setOpen(false);
    setQuery("");
  };
  useOutsideClose(open, rootRef, close);

  const popoverRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const popover = popoverRef.current;
    const root = rootRef.current;
    if (!open || !popover || !root) return;
    const place = () => {
      const { left } = root.getBoundingClientRect();
      popover.style.left = popoverShift(left, popover.offsetWidth, document.documentElement.clientWidth) + "px";
    };
    place();
    // Only now: focusing a box that is off the screen scrolls the page sideways.
    popover.querySelector<HTMLInputElement>("input[data-find]")?.focus();
    window.addEventListener("resize", place);
    window.addEventListener("orientationchange", place);
    return () => {
      window.removeEventListener("resize", place);
      window.removeEventListener("orientationchange", place);
    };
  }, [open]);

  const write = (values: string[]) => {
    updateSearch((p) => {
      writeMulti(p, paramKey, values);
      p.delete("page");
    });
  };
  const toggle = (value: string) => {
    write(
      selected.includes(value)
        ? selected.filter((v) => v !== value)
        : [...selected, value],
    );
  };
  const summary =
    selected.length === 0
      ? "All " + label
      : selected.length === 1
        ? selected[0]
        : selected.length + " selected";

  return (
    <div
      ref={rootRef}
      className="relative"
      onKeyDown={(e) => {
        if (e.key !== "Escape" || !open) return;
        e.preventDefault();
        close();
        rootRef.current?.querySelector("button")?.focus();
      }}
    >
      <Button
        id={id}
        type="button"
        variant="outline"
        size="sm"
        className="h-9 w-full min-w-36 justify-between gap-2 font-normal"
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={"Filter by " + label}
        onClick={() => (open ? close() : setOpen(true))}
      >
        <span className="min-w-0 truncate font-mono text-xs">{summary}</span>
        <ChevronDownIcon className="size-3.5 shrink-0 text-muted-foreground" />
      </Button>
      {open && (
        <div
          ref={popoverRef}
          role="dialog"
          aria-label={label + " filter"}
          className="absolute left-0 z-30 mt-1 w-64 max-w-[calc(100vw-1rem)] rounded-lg border bg-popover p-2 text-popover-foreground shadow-md"
        >
          {field && (
            <Input
              data-find
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Filter values…"
              aria-label={"Filter " + label + " values"}
              className="mb-2 h-8 font-mono text-xs"
            />
          )}
          <div className="flex items-center justify-between px-1 pb-1">
            <button
              type="button"
              className="text-xs text-muted-foreground hover:text-foreground pointer-coarse:min-w-11"
              onClick={() => write(Array.from(new Set([...selected, ...shown])))}
            >
              Select all
            </button>
            <button
              type="button"
              className="text-xs text-muted-foreground hover:text-foreground pointer-coarse:min-w-11"
              onClick={() => write([])}
            >
              Clear
            </button>
          </div>
          <ul
            role="listbox"
            aria-multiselectable="true"
            aria-label={label}
            className="max-h-64 overflow-auto"
          >
            {shown.length === 0 && (
              <li className="px-2 py-1.5 text-xs text-muted-foreground">No values.</li>
            )}
            {shown.map((value, i) => (
              <li key={value} role="option" aria-selected={selected.includes(value)}>
                <label
                  htmlFor={`${idBase}-${i}`}
                  className="flex cursor-pointer items-center gap-2 rounded px-1.5 py-1 text-sm hover:bg-accent pointer-coarse:min-h-11"
                >
                  <input
                    id={`${idBase}-${i}`}
                    type="checkbox"
                    checked={selected.includes(value)}
                    onChange={() => toggle(value)}
                    className="size-3.5 shrink-0 accent-primary"
                  />
                  <span className="min-w-0 truncate font-mono text-xs" title={value}>
                    {value}
                  </span>
                </label>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}

/** Autocomplete input bound to one URL param; typing only narrows the
 *  suggestions, the param changes when a suggestion is chosen. */
export function Combobox({
  id,
  label,
  paramKey,
  search,
  field,
  placeholder,
}: {
  id?: string;
  label: string;
  paramKey: string;
  search: string;
  field: string;
  placeholder?: string;
}) {
  const param = new URLSearchParams(search).get(paramKey) ?? "";
  const [text, setText] = useState(param);
  const [open, setOpen] = useState(false);
  const [highlight, setHighlight] = useState(-1);
  const written = useRef(param);
  const rootRef = useRef<HTMLDivElement>(null);
  const idBase = useId();
  const options = useValueOptions(field, text, open);

  useEffect(() => {
    if (param !== written.current) {
      written.current = param;
      setText(param);
    }
  }, [param]);

  const close = () => {
    setOpen(false);
    setText(param);
    setHighlight(-1);
  };
  useOutsideClose(open, rootRef, close);

  const choose = (value: string) => {
    written.current = value;
    setText(value);
    setOpen(false);
    setHighlight(-1);
    updateSearch((p) => {
      p.set(paramKey, value);
      p.delete("page");
    });
  };
  const clear = () => {
    written.current = "";
    setText("");
    setOpen(false);
    updateSearch((p) => {
      p.delete(paramKey);
      p.delete("page");
    });
  };

  return (
    <div ref={rootRef} className="relative">
      <Input
        id={id}
        value={text}
        placeholder={placeholder}
        role="combobox"
        aria-expanded={open}
        aria-controls={idBase + "-list"}
        aria-autocomplete="list"
        aria-activedescendant={
          open && highlight >= 0 ? idBase + "-opt-" + highlight : undefined
        }
        aria-label={"Filter by " + label}
        className="pr-8 font-mono text-xs pointer-coarse:pr-11"
        onChange={(e) => {
          setText(e.target.value);
          setOpen(true);
          setHighlight(-1);
        }}
        onFocus={() => setOpen(true)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") {
            e.preventDefault();
            setOpen(true);
            setHighlight((h) => Math.min(h + 1, options.length - 1));
          } else if (e.key === "ArrowUp") {
            e.preventDefault();
            setHighlight((h) => Math.max(h - 1, 0));
          } else if (e.key === "Enter") {
            if (open && highlight >= 0 && options[highlight]) {
              e.preventDefault();
              choose(options[highlight]);
            }
          } else if (e.key === "Escape") {
            e.preventDefault();
            close();
          }
        }}
      />
      {(text || param) && (
        <button
          type="button"
          aria-label={"Clear " + label}
          onClick={clear}
          className="absolute top-1/2 right-1.5 -translate-y-1/2 rounded p-1 text-muted-foreground hover:text-foreground pointer-coarse:right-0 pointer-coarse:flex pointer-coarse:size-11 pointer-coarse:items-center pointer-coarse:justify-center"
        >
          <CloseIcon className="size-3.5" />
        </button>
      )}
      {open && (
        <ul
          id={idBase + "-list"}
          role="listbox"
          aria-label={label + " values"}
          className="absolute z-30 mt-1 max-h-56 w-full overflow-auto rounded-lg border bg-popover py-1 text-popover-foreground shadow-md"
        >
          {options.length === 0 && (
            <li className="px-3 py-1.5 text-xs text-muted-foreground">No matches.</li>
          )}
          {options.map((value, i) => (
            <li
              key={value}
              id={idBase + "-opt-" + i}
              role="option"
              aria-selected={i === highlight}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => choose(value)}
              onMouseEnter={() => setHighlight(i)}
              className={cn(
                "cursor-pointer px-3 py-1.5 font-mono text-xs [overflow-wrap:anywhere] pointer-coarse:py-3.5",
                i === highlight && "bg-accent",
              )}
            >
              {value}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** Table header that sorts through the whitelisted sort/dir URL params. */
export function SortableHead({
  column,
  sort,
  defaultDir = "asc",
  className,
  children,
}: {
  column: string;
  sort: SortState;
  defaultDir?: SortDir;
  className?: string;
  children: ReactNode;
}) {
  const active = sort.column === column;
  const dir = active ? sort.dir : defaultDir;
  return (
    <TableHead
      aria-sort={active ? (dir === "asc" ? "ascending" : "descending") : "none"}
      className={className}
    >
      <button
        type="button"
        onClick={() => {
          const next = nextSort(sort, column, defaultDir);
          updateSearch((p) => {
            writeSort(p, next);
            p.delete("page");
          });
        }}
        className={cn(
          "inline-flex items-center gap-1 font-medium pointer-coarse:min-w-11",
          active ? "text-foreground" : "text-muted-foreground hover:text-foreground",
        )}
      >
        {children}
        <span aria-hidden="true" className="text-[10px] leading-none">
          {active ? (dir === "asc" ? "▲" : "▼") : "↕"}
        </span>
      </button>
    </TableHead>
  );
}
