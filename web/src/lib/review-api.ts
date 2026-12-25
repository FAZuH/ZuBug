// Every call the review page makes. The file and review routes are newer than the
// rest of the API, so an older server answers them with 404.
import { enc, notifyUnauthenticated, type AnyObj } from "./api";
import { QUEUE_STATE, type FindingRef, type ReviewFile } from "./review";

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

export async function getFiles(f: FindingRef, signal?: AbortSignal): Promise<Maybe<ReviewFile[]>> {
  const body = await getObject(filesUrl(f), signal);
  if (!body) return null;
  return objects(body.files).map((x) => ({
    path: str(x.path),
    size: typeof x.size === "number" ? x.size : 0,
    kind: x.kind === "text" || x.kind === "image" || x.kind === "video" ? x.kind : "other",
    write: x.write === true,
    target: str(x.target) || null,
    outside: x.outside === true,
  }));
}

export async function getFileText(f: FindingRef, path: string, signal?: AbortSignal): Promise<Maybe<string>> {
  const r = await get(fileUrl(f, path), signal);
  return r && r.text();
}

export async function getReview(f: FindingRef, signal?: AbortSignal): Promise<Maybe<Review>> {
  const body = await getObject(recordUrl(f) + "/review", signal);
  if (!body) return null;
  return {
    verdicts: objects(body.verdicts).map((v) => ({ name: str(v.name), result: str(v.result), at: str(v.at) })),
    checks: objects(body.checks).map((c) => ({ code: str(c.code), level: str(c.level), message: str(c.message) })),
  };
}

export async function getQueue(signal?: AbortSignal): Promise<FindingRef[]> {
  const body = await getObject(`/api/findings?state=${QUEUE_STATE}&sort=severity&dir=desc`, signal);
  return objects(body?.findings)
    .map((f) => ({ platform: str(f.platform), handle: str(f.handle), slug: str(f.slug) }))
    .filter((f) => f.platform && f.handle && f.slug);
}

/** A <video> or <img> cannot say why it failed: ask once, so a 401 is handled. */
export async function probeFile(url: string): Promise<void> {
  const r = await fetch(url, { credentials: "same-origin", headers: { Range: "bytes=0-0" } });
  if (r.status === 401) notifyUnauthenticated();
}
