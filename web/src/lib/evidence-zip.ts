// The evidence zip shown on the review page, and rebuilding it through the server.
import { enc, notifyUnauthenticated, type AnyObj } from "./api";
import { sizeText, type FindingRef } from "./review";

export interface EvidenceZip {
  path: string;
  stale: boolean;
}

/** null: the server has no `evidence_zip` field (older server), no evidence folder, or a malformed answer. */
export function parseEvidenceZip(value: unknown): EvidenceZip | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const raw = value as AnyObj;
  if (typeof raw.path !== "string" || !raw.path || typeof raw.stale !== "boolean") return null;
  return { path: raw.path, stale: raw.stale };
}

export const evidenceZipUrl = (f: FindingRef) =>
  `/api/findings/${enc(f.platform)}/${enc(f.handle)}/${enc(f.slug)}/evidence-zip`;

export type RebuildResult =
  | { kind: "rebuilt"; path: string; size: number; sha256: string }
  | { kind: "failed"; message: string };

const REFUSALS: Record<number, string> = {
  401: "You are logged out. Log in, then try again.",
  403: "The server did not accept this page's request. Reload the page and try again.",
  404: "The server found no evidence folder for this finding.",
  405: "This server cannot rebuild the evidence zip. It may be older than this page.",
  409: "A link is in the way of the evidence zip. Nothing was rebuilt.",
  413: "The evidence is too large to zip here (over 256 MiB).",
  500: "The evidence zip could not be built.",
  503: "The server is busy with this finding. Try again in a moment.",
};

export async function rebuildEvidenceZip(f: FindingRef): Promise<RebuildResult> {
  let r: Response;
  try {
    r = await fetch(evidenceZipUrl(f), {
      method: "POST",
      credentials: "same-origin",
      body: "",
    });
  } catch {
    return { kind: "failed", message: "Couldn't reach the server." };
  }
  if (r.status === 401) notifyUnauthenticated();
  if (!r.ok) {
    return {
      kind: "failed",
      message: REFUSALS[r.status] ?? `The server refused to rebuild the zip (${r.status}).`,
    };
  }
  const body = (await r.json().catch(() => null)) as AnyObj | null;
  if (
    !body ||
    typeof body.path !== "string" ||
    !body.path ||
    typeof body.size !== "number" ||
    typeof body.sha256 !== "string"
  ) {
    return { kind: "failed", message: "The server's answer was not understood. Reload the page to check the zip." };
  }
  return { kind: "rebuilt", path: body.path, size: body.size, sha256: body.sha256 };
}

export function zipStatus(stale: boolean): string {
  return stale ? "The evidence zip is out of date." : "The evidence zip is up to date.";
}

export function rebuiltMessage(size: number): string {
  return `Evidence zip rebuilt (${sizeText(size)}).`;
}
