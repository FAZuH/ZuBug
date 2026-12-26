// Every call the review page makes. The file and review routes are newer than the
// rest of the API, so an older server answers them with 404.
import { enc, notifyUnauthenticated, type AnyObj } from "./api";
import type { ServerDoc } from "./edit-session";
import { parseEvidenceZip, type EvidenceZip } from "./evidence-zip";
import { QUEUE_STATE, type FindingRef, type ReviewFile } from "./review";
import { MAX_BRIEF_ROUND, briefPath, briefText, type VideoComment } from "./video-feedback";

/** null: the server does not have this. */
export type Maybe<T> = T | null;

export interface Verdict {
  name: string;
  result: string;
  at: string;
}

export interface Check {
  code: string;
  level: string;
  message: string;
}

export interface Review {
  verdicts: Verdict[];
  checks: Check[];
}

const findingPart = (f: FindingRef) => `${enc(f.platform)}/${enc(f.handle)}/${enc(f.slug)}`;

export const recordUrl = (f: FindingRef) => "/api/findings/" + findingPart(f);
export const filesUrl = (f: FindingRef) => "/api/files/finding/" + findingPart(f);
export const fileUrl = (f: FindingRef, path: string) => filesUrl(f) + "?path=" + enc(path);

export const FINDING_UNASSIGNED_MESSAGE = "This finding is no longer assigned to you.";

export type FindingAccess = "present" | "unassigned" | "unknown";

/** Ask the finding route a reviewer may call; 403/404 means the finding is no longer theirs. */
export async function checkFindingAccess(f: FindingRef, signal?: AbortSignal): Promise<FindingAccess> {
  try {
    const r = await fetch(recordUrl(f), { signal, credentials: "same-origin" });
    if (r.status === 401) notifyUnauthenticated();
    if (r.status === 403 || r.status === 404) return "unassigned";
    if (r.ok) return "present";
    return "unknown";
  } catch {
    return "unknown";
  }
}

/** The reason an edit or save failed: a reviewer's lost finding is not a deleted file. */
export async function describeFileFailure(
  f: FindingRef,
  fallback: string,
  reviewer: boolean,
  signal?: AbortSignal,
): Promise<{ message: string; findingUnassigned: boolean }> {
  if (reviewer && (await checkFindingAccess(f, signal)) === "unassigned") {
    return { message: FINDING_UNASSIGNED_MESSAGE, findingUnassigned: true };
  }
  return { message: fallback, findingUnassigned: false };
}

/** A record load error carrying 403/404 means a reviewer may no longer open the finding. */
export function isFindingUnavailableError(error: string): boolean {
  return /^(?:Error:\s*)?(?:403|404)\b/.test(error.trim());
}

async function get(url: string, signal?: AbortSignal): Promise<Maybe<Response>> {
  const r = await fetch(url, { signal, credentials: "same-origin" });
  if (r.status === 401) notifyUnauthenticated();
  if (r.status === 404) return null;
  if (!r.ok) throw new Error(r.status + " " + url);
  return r;
}

// A server without the route may answer with the web app's own page.
async function getObject(url: string, signal?: AbortSignal): Promise<Maybe<AnyObj>> {
  const r = await get(url, signal);
  if (!r || (r.headers.get("content-type") ?? "").startsWith("text/html")) return null;
  return (await r.json()) as AnyObj;
}

const objects = (v: unknown): AnyObj[] =>
  Array.isArray(v) ? v.filter((x): x is AnyObj => !!x && typeof x === "object") : [];
const str = (v: unknown): string => (typeof v === "string" ? v : "");

export interface FilesListing {
  files: ReviewFile[];
  /** null: the server has no evidence_zip field (older server), or no evidence folder. */
  evidenceZip: EvidenceZip | null;
}

export async function getFiles(f: FindingRef, signal?: AbortSignal): Promise<Maybe<FilesListing>> {
  const body = await getObject(filesUrl(f), signal);
  if (!body) return null;
  return {
    files: objects(body.files).map((x) => ({
      path: str(x.path),
      size: typeof x.size === "number" ? x.size : 0,
      kind: x.kind === "text" || x.kind === "image" || x.kind === "video" ? x.kind : "other",
      write: x.write === true,
      target: str(x.target) || null,
      outside: x.outside === true,
    })),
    evidenceZip: parseEvidenceZip(body.evidence_zip),
  };
}

export async function getFileText(f: FindingRef, path: string, signal?: AbortSignal): Promise<Maybe<string>> {
  const r = await get(fileUrl(f, path), signal);
  return r && r.text();
}

/** A file to edit: every byte of it, and the version a save must name. null: gone. */
export async function getDocument(f: FindingRef, path: string, signal?: AbortSignal): Promise<Maybe<ServerDoc>> {
  const r = await get(fileUrl(f, path), signal);
  if (!r) return null;
  const sha = (r.headers.get("etag") ?? "").replace(/^W\//, "").replace(/"/g, "");
  if (!sha) throw new Error("the server sent no version for this file, so it cannot be saved");
  // r.text() would drop the byte-order mark and replace bytes that are not UTF-8.
  const raw = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(await r.arrayBuffer());
  return { raw, sha };
}

export type SaveResult =
  | { kind: "saved"; sha: string; committed: boolean; commitError: string }
  | { kind: "changed" }
  | { kind: "failed"; message: string };

const REFUSALS: Record<number, string> = {
  401: "You are logged out. Log in, then save again.",
  403: "Saving this file is not allowed.",
  404: "The file was not found on the server.",
  405: "This server cannot save files. It may be older than this page.",
  409: "The server could not keep the original file, so nothing was saved. Reload the page, then try again.",
  413: "The file is too large to save.",
  422: "The text is not valid UTF-8 or has a NUL character, so it was not saved.",
  428: "The server did not get the file's version. Reload the page, then save again.",
  503: "The finding's folder is busy, so nothing was written. Try again in a moment.",
};

export async function saveFile(f: FindingRef, path: string, raw: string, sha: string): Promise<SaveResult> {
  const failed = (message: string): SaveResult => ({ kind: "failed", message });
  let r: Response;
  try {
    r = await fetch(fileUrl(f, path), {
      method: "PUT",
      credentials: "same-origin",
      headers: { "Content-Type": "text/plain; charset=utf-8", "If-Match": `"${sha}"` },
      body: raw,
    });
  } catch {
    return failed("Couldn't reach the server.");
  }
  if (r.status === 401) notifyUnauthenticated();
  if (r.status === 412) return { kind: "changed" };
  if (!r.ok) return failed(REFUSALS[r.status] ?? `The server refused the save (${r.status}).`);
  const body = (await r.json().catch(() => null)) as AnyObj | null;
  if (!str(body?.sha256)) return failed("The server's answer was not understood. Reload to see what was saved.");
  return {
    kind: "saved",
    sha: str(body?.sha256),
    committed: body?.committed === true,
    commitError: str(body?.commit_error),
  };
}

export type BriefSaveResult =
  | { kind: "saved"; path: string; sha: string; committed: boolean; commitError: string }
  | { kind: "failed"; message: string };

const BRIEF_REFUSALS: Record<number, string> = {
  ...REFUSALS,
  403: "The server does not allow saving a feedback brief here.",
  409: "This finding's folder cannot take a new brief.",
  428: "This server cannot save a feedback brief. It may be older than this page; update it, then save again.",
};

/** Save all comments as the next new feedback brief: 01, then 02 after a 412, and so on. */
export async function saveBrief(f: FindingRef, comments: VideoComment[]): Promise<BriefSaveResult> {
  const failed = (message: string): BriefSaveResult => ({ kind: "failed", message });
  if (comments.length === 0) return failed("There are no comments to save.");
  const text = briefText(comments);
  for (let round = 1; round <= MAX_BRIEF_ROUND; round++) {
    const path = briefPath(round);
    let r: Response;
    try {
      r = await fetch(fileUrl(f, path), {
        method: "PUT",
        credentials: "same-origin",
        headers: { "Content-Type": "text/plain; charset=utf-8", "If-None-Match": "*" },
        body: text,
      });
    } catch {
      return failed("Couldn't reach the server.");
    }
    if (r.status === 401) notifyUnauthenticated();
    if (r.status === 412) continue;
    if (!r.ok) return failed(BRIEF_REFUSALS[r.status] ?? `The server refused the save (${r.status}).`);
    const body = (await r.json().catch(() => null)) as AnyObj | null;
    if (!str(body?.sha256)) return failed("The server's answer was not understood. Reload to see what was saved.");
    return {
      kind: "saved",
      path,
      sha: str(body?.sha256),
      committed: body?.committed === true,
      commitError: str(body?.commit_error),
    };
  }
  return failed(`Every feedback brief number, 01 to ${MAX_BRIEF_ROUND}, is taken.`);
}

export async function getReview(f: FindingRef, signal?: AbortSignal): Promise<Maybe<Review>> {
  const body = await getObject(recordUrl(f) + "/review", signal);
  if (!body) return null;
  return {
    verdicts: objects(body.verdicts).map((v) => ({ name: str(v.name), result: str(v.result), at: str(v.at) })),
    checks: objects(body.checks).map((c) => ({ code: str(c.code), level: str(c.level), message: str(c.message) })),
  };
}

/** The largest page the server gives. */
const QUEUE_PAGE = 5000;

export const queueUrl = (limit: number, offset = 0) =>
  `/api/findings?state=${QUEUE_STATE}&sort=severity&dir=desc&limit=${limit}&offset=${offset}`;

export async function getQueue(signal?: AbortSignal): Promise<Maybe<FindingRef[]>> {
  const rows: AnyObj[] = [];
  for (;;) {
    const url = queueUrl(QUEUE_PAGE, rows.length);
    const body = await getObject(url, signal);
    if (!body) return null;
    const page = objects(body.findings);
    rows.push(...page);
    if (!page.length || !(typeof body.total === "number" && rows.length < body.total)) break;
  }
  return rows
    .map((f) => ({ platform: str(f.platform), handle: str(f.handle), slug: str(f.slug) }))
    .filter((f) => f.platform && f.handle && f.slug);
}

/** A <video> or <img> cannot say why it failed: ask once, so a 401 is handled. */
export async function probeFile(url: string): Promise<void> {
  try {
    const r = await fetch(url, { credentials: "same-origin", headers: { Range: "bytes=0-0" } });
    if (r.status === 401) notifyUnauthenticated();
  } catch {
    // Unreachable: the element that failed already shows it.
  }
}
