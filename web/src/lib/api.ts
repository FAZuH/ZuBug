// Same-origin JSON calls against zb serve, and the two tiny string helpers every view uses.
export const UNAUTH_EVENT = "zb-unauthenticated";

export function notifyUnauthenticated() {
  window.dispatchEvent(new Event(UNAUTH_EVENT));
}

export async function postJSON(path: string, body?: unknown): Promise<{ status: number; data: AnyObj }> {
  const r = await fetch(path, {
    method: "POST",
    credentials: "same-origin",
    headers: body === undefined ? {} : { "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (r.status === 401) notifyUnauthenticated();
  let data: AnyObj = {};
  try {
    data = (await r.json()) as AnyObj;
  } catch {
    // Empty or non-JSON body: callers only read optional fields.
  }
  return { status: r.status, data };
}

export type AnyObj = Record<string, unknown>;

export function isAbortError(e: unknown): boolean {
  return (e as { name?: string } | null)?.name === "AbortError";
}

export async function getJSON(path: string, signal?: AbortSignal): Promise<AnyObj> {
  const r = await fetch(path, { signal, credentials: "same-origin" });
  if (r.status === 401) notifyUnauthenticated();
  if (!r.ok) throw new Error(r.status + " " + path + ": " + (await r.text()));
  return (await r.json()) as AnyObj;
}

// Lanes errors: surface the API's {error} message, not the raw envelope.
export async function getLanes(signal?: AbortSignal): Promise<AnyObj> {
  const r = await fetch("/api/lanes", { signal, credentials: "same-origin" });
  if (r.status === 401) notifyUnauthenticated();
  if (!r.ok) {
    let msg = r.status + " /api/lanes";
    try {
      const body = (await r.json()) as AnyObj;
      if (typeof body.error === "string" && body.error) msg = body.error;
    } catch {
      msg += ": " + r.statusText;
    }
    throw new Error(msg);
  }
  return (await r.json()) as AnyObj;
}

export interface BoardReply {
  body: AnyObj;
  /** The board's clock as it answered, NaN if it did not say. */
  date: number;
}

/**
 * One call to the board, on this origin. A server without a board answers its
 * paths with the web app's own page: that is null, not an error.
 */
export async function getBoard(path: string, signal: AbortSignal): Promise<BoardReply | null> {
  const r = await fetch(path, { signal, credentials: "same-origin" });
  if (r.status === 401) notifyUnauthenticated();
  if (r.ok && (r.headers.get("content-type") ?? "").startsWith("text/html")) return null;
  if (!r.ok) throw new Error(r.status + " from the board");
  return { body: (await r.json()) as AnyObj, date: Date.parse(r.headers.get("date") ?? "") };
}

export function s(v: unknown): string {
  if (v == null) return "";
  if (typeof v === "object") return JSON.stringify(v);
  return String(v);
}

export function enc(v: string): string {
  return encodeURIComponent(v);
}
