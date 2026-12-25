// Suggested edits in a review-assistant reply: the zb-suggest block, what may
// be accepted, and applying the accepted changes to the editor's "\n" text.
import { ASSISTANT_PREFIX, type Ask } from "./ask";
import { toLf } from "./line-endings";
import { MAX_TEXT_BYTES, openTarget, type ReviewFile } from "./review";

export interface SuggestedEdit {
  old: string;
  new: string;
  why: string;
}

export interface Suggestion {
  path: string;
  edits: SuggestedEdit[];
}

export interface AcceptedSuggestion extends Suggestion {
  /** The reply without the suggestion block. */
  prose: string;
}

export type Fit = "fits" | "missing" | "doubled";

export interface EditStatus {
  fit: Fit;
  maybeApplied: boolean;
  unsafe: boolean;
  canAccept: boolean;
  oldText: string;
  newText: string;
  whyText: string;
}

export type ApplyResult = { ok: true; text: string } | { ok: false; error: string };

export const FILE_CHANGED_TEXT = "The file changed since you asked.";
export const NO_LONGER_FITS_TEXT = "No longer fits.";
export const MAYBE_APPLIED_TEXT =
  "The text to replace is no longer in the file. This may already be applied.";
export const UNSAFE_TEXT = "Text with control, bidi or zero-width characters cannot be accepted.";

// Control characters other than tab and LF, bidi controls and zero-width marks.
const UNSAFE =
  /[\u0000-\u0008\u000B-\u001F\u007F-\u009F\u00AD\u061C\u180E\u200B-\u200F\u202A-\u202E\u2060-\u2064\u2066-\u2069\uFEFF]/;

export function hasUnsafeText(text: string): boolean {
  return UNSAFE.test(toLf(text));
}

/** Text as shown in a card: line endings normalized and unsafe characters spelled out. */
export function showText(text: string): string {
  const every = new RegExp(UNSAFE.source, "g");
  return toLf(text).replace(every, (ch) => "\\u" + ch.charCodeAt(0).toString(16).toUpperCase().padStart(4, "0"));
}

/** FORM.md, NOTES.md and `.scratch/**\/*.md` are what the assistant can read. */
export function assistantReadable(path: string): boolean {
  if (path === "FORM.md" || path === "NOTES.md") return true;
  const segments = path.split("/");
  if (segments[0] !== ".scratch" || segments.length < 2 || !path.endsWith(".md")) return false;
  return segments.every((segment) => segment && segment !== "." && segment !== ".." && segment !== ".git");
}

/** The server says which files may be written; this is the page's reading of its listing. */
export function writableFile(files: ReviewFile[] | null, path: string): boolean {
  if (!files || !path) return false;
  const entry = files.find((f) => f.path === path);
  const file = entry && openTarget(entry, files);
  return !!file && file.write && !file.outside && file.kind === "text" && file.size <= MAX_TEXT_BYTES;
}

interface Fence {
  body: string;
  start: number;
  end: number;
}

function findBlocks(text: string): { lines: string[]; blocks: Fence[] } {
  const lines = toLf(text).split("\n");
  const blocks: Fence[] = [];
  let i = 0;
  while (i < lines.length) {
    const open = /^[ \t]{0,3}(`{3,}|~{3,})(.*)$/.exec(lines[i]);
    if (!open) {
      i++;
      continue;
    }
    const marker = open[1][0];
    const length = open[1].length;
    const info = open[2].trim();
    let j = i + 1;
    while (j < lines.length) {
      const close = /^[ \t]{0,3}(`{3,}|~{3,})[ \t]*$/.exec(lines[j]);
      if (close && close[1][0] === marker && close[1].length >= length) break;
      j++;
    }
    if (j >= lines.length) break;
    if (info === "zb-suggest") blocks.push({ body: lines.slice(i + 1, j).join("\n"), start: i, end: j });
    i = j + 1;
  }
  return { lines, blocks };
}

function obj(v: unknown): Record<string, unknown> | null {
  return v !== null && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : null;
}

function parseBlock(body: string): Suggestion | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(body.trim());
  } catch {
    return null;
  }
  const data = obj(parsed);
  if (!data || data.v !== 1 || typeof data.path !== "string" || !data.path) return null;
  if (!Array.isArray(data.edits) || data.edits.length === 0) return null;
  const edits: SuggestedEdit[] = [];
  for (const raw of data.edits) {
    const edit = obj(raw);
    if (!edit || typeof edit.old !== "string" || !toLf(edit.old) || typeof edit.new !== "string") return null;
    if (edit.why !== undefined && typeof edit.why !== "string") return null;
    edits.push({ old: edit.old, new: edit.new, why: typeof edit.why === "string" ? edit.why : "" });
  }
  return { path: data.path, edits };
}

/** One valid zb-suggest block in the reply; null when missing, malformed or repeated. */
export function parseSuggestion(text: string): Suggestion | null {
  const { blocks } = findBlocks(text);
  if (blocks.length !== 1) return null;
  return parseBlock(blocks[0].body);
}

function proseWithout(text: string, blocks: Fence[]): string {
  const { lines } = findBlocks(text);
  const kept: string[] = [];
  let skipped = false;
  for (let at = 0; at < lines.length; at++) {
    if (blocks.some((block) => at >= block.start && at <= block.end)) {
      skipped = true;
      continue;
    }
    if (skipped) {
      skipped = false;
      if (lines[at] === "" && (kept.length === 0 || kept[kept.length - 1] === "")) continue;
    }
    kept.push(lines[at]);
  }
  return kept.join("\n").trim();
}

function acceptChecks(
  ask: Pick<Ask, "meta">,
  author: string,
  files: ReviewFile[] | null,
  suggestion: Suggestion,
): boolean {
  if (ask.meta.edit !== true) return false;
  if (!author.startsWith(ASSISTANT_PREFIX)) return false;
  if (!ask.meta.path || suggestion.path !== ask.meta.path) return false;
  return writableFile(files, suggestion.path);
}

export function acceptSuggestion(
  text: string,
  ask: Pick<Ask, "meta">,
  author: string,
  files: ReviewFile[] | null,
): AcceptedSuggestion | null {
  const { blocks } = findBlocks(text);
  if (blocks.length !== 1) return null;
  const suggestion = parseBlock(blocks[0].body);
  if (!suggestion || !acceptChecks(ask, author, files, suggestion)) return null;
  return { prose: proseWithout(text, blocks), path: suggestion.path, edits: suggestion.edits };
}

export function fitOf(text: string, old: string): Fit {
  const body = toLf(text);
  const needle = toLf(old);
  if (!needle) return "missing";
  const first = body.indexOf(needle);
  if (first < 0) return "missing";
  if (body.indexOf(needle, first + 1) >= 0) return "doubled";
  return "fits";
}

// A hint, not proof: another field may already hold the new text or the old
// text may have been changed by hand. Deletions have no new text to recognise.
function editMaybeApplied(text: string, edit: Pick<SuggestedEdit, "old" | "new">): boolean {
  const old = toLf(edit.old);
  const next = toLf(edit.new);
  if (!old || !next || hasUnsafeText(old) || hasUnsafeText(next)) return false;
  const body = toLf(text);
  return !body.includes(old) && body.includes(next);
}

export function editStatus(text: string, edit: SuggestedEdit): EditStatus {
  const old = toLf(edit.old);
  const next = toLf(edit.new);
  const why = toLf(edit.why);
  const unsafe = hasUnsafeText(old) || hasUnsafeText(next);
  const fit = fitOf(text, old);
  return {
    fit,
    maybeApplied: editMaybeApplied(text, edit),
    unsafe,
    canAccept: !unsafe && fit === "fits",
    oldText: showText(old),
    newText: showText(next),
    whyText: showText(why),
  };
}

export function fileChanged(askSha: string | undefined, currentSha: string | null | undefined): boolean {
  return !!askSha && !!currentSha && askSha !== currentSha;
}

export function applySuggestedEdits(
  text: string,
  edits: Pick<SuggestedEdit, "old" | "new">[],
): ApplyResult {
  let current = toLf(text);
  for (const edit of edits) {
    const old = toLf(edit.old);
    const next = toLf(edit.new);
    if (hasUnsafeText(old) || hasUnsafeText(next)) return { ok: false, error: UNSAFE_TEXT };
    if (fitOf(current, old) !== "fits") return { ok: false, error: NO_LONGER_FITS_TEXT };
    const at = current.indexOf(old);
    current = current.slice(0, at) + next + current.slice(at + old.length);
  }
  return { ok: true, text: current };
}
