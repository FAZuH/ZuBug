// What the review page decides without a DOM: form parsing, link policy, files and queue.
import { enc } from "./api";

export interface ReviewFile {
  path: string;
  size: number;
  kind: "text" | "image" | "video" | "other";
  write: boolean;
  /** Where a link under attachments/ leads, relative to the finding folder. */
  target: string | null;
  /** A link that leaves the finding or is missing: name only. */
  outside: boolean;
}

export interface FindingRef {
  platform: string;
  handle: string;
  slug: string;
}

export interface FormDoc {
  frontMatter: "present" | "missing" | "unclosed";
  fields: { key: string; value: string }[];
  /** What gets pasted on the platform. Empty when front matter is not closed. */
  body: string;
}

function unquote(value: string): string {
  const t = value.trim();
  const quoted = t.length >= 2 && (t[0] === '"' || t[0] === "'") && t.endsWith(t[0]);
  return quoted ? t.slice(1, -1) : t;
}

/** Reads FORM.md the way `zb check` does (crates/cli/src/check.rs), plus a BOM. */
export function parseForm(text: string): FormDoc {
  const lines = text.replace(/^\uFEFF/, "").split(/\r?\n/);
  if (lines[0].trim() !== "---") return { frontMatter: "missing", fields: [], body: lines.join("\n") };
  const close = lines.findIndex((line, i) => i > 0 && line.trim() === "---");
  if (close < 0) return { frontMatter: "unclosed", fields: [], body: "" };
  const fields = new Map<string, string>();
  for (const raw of lines.slice(1, close)) {
    const line = raw.trim();
    const colon = line.indexOf(":");
    if (line.startsWith("#") || colon < 0) continue;
    const key = line.slice(0, colon).trim().toLowerCase();
    if (key) fields.set(key, unquote(line.slice(colon + 1)));
  }
  let start = close + 1;
  while (start < lines.length && !lines[start].trim()) start++;
  return {
    frontMatter: "present",
    fields: [...fields].map(([key, value]) => ({ key, value })),
    body: lines.slice(start).join("\n"),
  };
}

/** The address a document link may open, as the browser will read it; null for anything else. */
export function safeHref(href: string): string | null {
  // Absolute only: a relative link would reach this server with the owner's cookie.
  if (!/^(https?:\/\/|mailto:)/i.test(href)) return null;
  try {
    return new URL(href).href;
  } catch {
    return null;
  }
}

const byPath = (a: ReviewFile, b: ReviewFile) => a.path.localeCompare(b.path);

export function fileGroups(files: ReviewFile[]): { attachments: ReviewFile[]; files: ReviewFile[] } {
  const attached = (f: ReviewFile) => f.path.startsWith("attachments/");
  return {
    attachments: files.filter(attached).sort(byPath),
    files: files.filter((f) => !attached(f)).sort(byPath),
  };
}

/** The file that opening this entry shows: a link shows its target. */
export function openTarget(file: ReviewFile, all: ReviewFile[]): ReviewFile | null {
  if (file.outside) return null;
  if (file.target === null) return file;
  return all.find((f) => f.path === file.target && !f.outside) ?? { ...file, path: file.target, target: null };
}

const VIDEOS = ["POC.mp4", ".scratch/video/final.mp4"];

export function videoFiles(files: ReviewFile[]): ReviewFile[] {
  return VIDEOS.flatMap((path) => files.filter((f) => f.path === path && !f.outside));
}

export const MAX_TEXT_BYTES = 1024 * 1024;

export type ViewerKind = "markdown" | "source" | "image" | "video" | "download";

export function viewerKind(file: ReviewFile): ViewerKind {
  if (file.kind === "video") return "video";
  // SVG can carry script and remote references: it is never shown as a picture.
  if (file.kind === "image") return /\.(png|jpe?g|gif|webp)$/i.test(file.path) ? "image" : "download";
  if (file.kind !== "text" || file.size > MAX_TEXT_BYTES) return "download";
  return /\.(md|markdown)$/i.test(file.path) ? "markdown" : "source";
}

/** FORM.md and NOTES.md are read into the page only within the limits of any other text file. */
export function shownDocument(
  files: ReviewFile[],
  path: string,
): { kind: "absent" } | { kind: "text" } | { kind: "download"; file: ReviewFile } {
  const entry = files.find((f) => f.path === path);
  const file = entry && openTarget(entry, files);
  if (!file) return { kind: "absent" };
  return file.kind === "text" && file.size <= MAX_TEXT_BYTES ? { kind: "text" } : { kind: "download", file };
}

export function sizeText(bytes: number): string {
  if (bytes < 1024) return bytes + " B";
  if (bytes < 1024 * 1024) return (bytes / 1024).toFixed(1) + " KB";
  return (bytes / 1024 / 1024).toFixed(1) + " MB";
}

/** Findings waiting for the owner: ready to report, not yet sent. */
export const QUEUE_STATE = "reportable";

export function queuePosition(queue: FindingRef[], current: FindingRef) {
  const index = queue.findIndex(
    (f) => f.platform === current.platform && f.handle === current.handle && f.slug === current.slug,
  );
  return {
    index,
    total: queue.length,
    previous: index > 0 ? queue[index - 1] : null,
    next: queue[index + 1] ?? null,
  };
}

export function verdictTone(result: string): "good" | "bad" | "plain" {
  const word = result.trim().split(/\s+/)[0].toUpperCase();
  if (word === "PASS" || word === "READY") return "good";
  if (word === "REWORK") return "bad";
  return "plain";
}

/**
 * `error`: the check could not run. `justified`: already explained, so not a
 * warning. Everything else, `unjustified` included, is one. `EVIDENCE`
 * warnings are set apart so the page shows each file by name on its own.
 */
export function splitChecks<T extends { code: string; level: string }>(checks: T[]) {
  return {
    failed: checks.filter((c) => c.level === "error"),
    evidence: checks.filter((c) => c.level !== "error" && c.level !== "justified" && c.code === "EVIDENCE"),
    warnings: checks.filter((c) => c.level !== "error" && c.level !== "justified" && c.code !== "EVIDENCE"),
    explained: checks.filter((c) => c.level === "justified"),
  };
}

export function reviewPath(platform: string, handle: string, slug: string): string {
  return `/findings/${enc(platform)}/${enc(handle)}/${enc(slug)}/review`;
}
