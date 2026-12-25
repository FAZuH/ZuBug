// Unsaved text, kept in the browser until it is saved, cancelled or logged out.
// Storage can be full or blocked: the text then lives in memory only.
import type { Draft } from "./edit-session";
import type { FindingRef } from "./review";

export type DraftStorage = Pick<Storage, "length" | "key" | "getItem" | "setItem" | "removeItem">;

const PREFIX = "zb-draft:";
/** Changes at every logout, so that every tab can tell. */
const LOGOUT = "zb-logout";
/** Not a file path: the review page's unsaved video comments, with the same lifetime as drafts. */
export const VIDEO_COMMENTS_DRAFT = "/video-comments";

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
  let seen: string | undefined;
  const epoch = (): string => {
    const now = attempt((s) => s.getItem(LOGOUT), null) ?? "";
    // What memory holds was typed before another tab logged out.
    if (seen !== undefined && now !== seen) memory.clear();
    seen = now;
    return now;
  };
  const keys = (prefix: string): string[] => {
    epoch();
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
    /** Read when editing starts, and given back with every write. */
    epoch,
    get(f: FindingRef, path: string): Draft | null {
      epoch();
      const key = findingPrefix(f) + path;
      return parse(memory.get(key) ?? attempt((s) => s.getItem(key), null));
    },
    /**
     * False: nothing keeps it beyond this page, because storage refused it or
     * someone logged out since `since`, which must not bring the text back.
     */
    put(f: FindingRef, path: string, draft: Draft, since: string): boolean {
      if (epoch() !== since) return false;
      const key = findingPrefix(f) + path;
      const value = JSON.stringify(draft);
      const kept = attempt((s) => (s.setItem(key, value), true), false);
      if (kept) memory.delete(key);
      else memory.set(key, value);
      return kept;
    },
    /** False: the draft is in memory only. */
    lasting(f: FindingRef, path: string): boolean {
      return !memory.has(findingPrefix(f) + path);
    },
    remove(f: FindingRef, path: string) {
      drop(findingPrefix(f) + path);
    },
    paths(f: FindingRef): string[] {
      const prefix = findingPrefix(f);
      return keys(prefix)
        .map((k) => k.slice(prefix.length))
        .filter((path) => path !== VIDEO_COMMENTS_DRAFT)
        .sort();
    },
    clear() {
      keys(PREFIX).forEach(drop);
      // Not randomUUID: it is missing on a plain-http page.
      attempt((s) => s.setItem(LOGOUT, `${Date.now()}:${Math.random()}`), undefined);
    },
  };
}

export const drafts = draftStore(() => window.localStorage);
