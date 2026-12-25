// Unsaved text, kept in the browser until it is saved, cancelled or logged out.
// Storage can be full or blocked: the text then lives in memory only.
import type { Draft } from "./edit-session";
import type { FindingRef } from "./review";

export type DraftStorage = Pick<Storage, "length" | "key" | "getItem" | "setItem" | "removeItem">;

const PREFIX = "zb-draft:";

const findingPrefix = (f: FindingRef) => PREFIX + JSON.stringify([f.platform, f.handle, f.slug]) + "\n";

function parse(value: string | null): Draft | null {
  if (value === null) return null;
  try {
    const d = JSON.parse(value) as Partial<Draft> | null;
    return d && typeof d.base === "string" && typeof d.text === "string" ? { base: d.base, text: d.text } : null;
  } catch {
    return null;
  }
}

export function draftStore(open: () => DraftStorage) {
  // What storage refused to take.
  const memory = new Map<string, string>();
  const attempt = <T>(use: (storage: DraftStorage) => T, otherwise: T): T => {
    try {
      return use(open());
    } catch {
      return otherwise;
    }
  };
  const keys = (prefix: string): string[] => {
    const stored = attempt(
      (s) => Array.from({ length: s.length }, (_, i) => s.key(i)).filter((k): k is string => !!k),
      [],
    );
    return [...new Set([...stored, ...memory.keys()])].filter((k) => k.startsWith(prefix));
  };
  const drop = (key: string) => {
    memory.delete(key);
    attempt((s) => s.removeItem(key), undefined);
  };
  return {
    get(f: FindingRef, path: string): Draft | null {
      const key = findingPrefix(f) + path;
      return parse(memory.get(key) ?? attempt((s) => s.getItem(key), null));
    },
    /** False: the browser could not keep it, so it is lost if the tab closes. */
    put(f: FindingRef, path: string, draft: Draft): boolean {
      const key = findingPrefix(f) + path;
      const value = JSON.stringify(draft);
      const kept = attempt((s) => (s.setItem(key, value), true), false);
      if (kept) memory.delete(key);
      else memory.set(key, value);
      return kept;
    },
    remove(f: FindingRef, path: string) {
      drop(findingPrefix(f) + path);
    },
    paths(f: FindingRef): string[] {
      const prefix = findingPrefix(f);
      return keys(prefix)
        .map((k) => k.slice(prefix.length))
        .sort();
    },
    clear() {
      keys(PREFIX).forEach(drop);
    },
  };
}

export const drafts = draftStore(() => window.localStorage);
