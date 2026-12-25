// One file being edited: the server's version and the owner's text.
import { applyEdit, splitBom, toLf } from "./line-endings";

export interface ServerDoc {
  /** The file as stored, with its byte-order mark and line endings. */
  raw: string;
  sha: string;
}

export interface Draft {
  /** The version the text was started from. */
  base: string;
  /** With "\n" line endings. */
  text: string;
}

export interface Session {
  server: ServerDoc;
  text: string;
  draftBase: string;
  /** The server's version moved under the owner's text: show both before saving. */
  conflict: boolean;
}

const serverText = (server: ServerDoc) => toLf(splitBom(server.raw).body);

export function openSession(server: ServerDoc, draft: Draft | null): Session {
  const own = serverText(server);
  if (!draft || draft.text === own) return { server, text: own, draftBase: server.sha, conflict: false };
  return { server, text: draft.text, draftBase: draft.base, conflict: draft.base !== server.sha };
}

/** What a save sends. */
export function sessionRaw(s: Session): string {
  const { bom, body } = splitBom(s.server.raw);
  return bom + applyEdit(body, s.text);
}

export function isDirty(s: Session): boolean {
  return s.text !== serverText(s.server);
}

/** The save was refused: keep the text, and save against the new version from now on. */
export function rebase(s: Session, server: ServerDoc): Session {
  if (s.text === serverText(server)) return openSession(server, null);
  return { ...s, server, conflict: true };
}

export function withServerText(s: Session): Session {
  return openSession(s.server, null);
}

/** Changing a file's edits must wait while that same file is being saved. */
export function blocksApply(editing: { path: string; saving: boolean } | null, path: string): boolean {
  return !!editing && editing.saving && editing.path === path;
}

/** Changing these changes what was recorded as proof of a run. */
export function isEvidence(path: string): boolean {
  return /^(evidence|attachments|\.scratch)\//.test(path);
}
