// The one file being edited on the review page: draft, save, conflict, leaving.
import { useEffect, useRef, useState } from "react";

import { drafts } from "@/lib/drafts";
import { blocksApply, isDirty, openSession, rebase, sessionRaw, withServerText, type Session } from "@/lib/edit-session";
import type { FindingRef } from "@/lib/review";
import { describeFileFailure, getDocument, saveFile } from "@/lib/review-api";
import { setLeaveGuard } from "@/lib/router";
import { applySuggestedEdits, type SuggestedEdit } from "@/lib/suggest";

export interface Editing {
  path: string;
  /** Tells one opening of a file from the next. */
  id: number;
  /** From drafts.epoch(), when the file was opened. */
  epoch: string;
  session: Session;
  /** Changes when the editor must be given new text. */
  revision: number;
  saving: boolean;
  /** Why the last save did not happen. */
  problem: string;
  /** True: the reviewer no longer has this finding, not that the file was deleted. */
  findingUnassigned: boolean;
  /** False: no copy of the text outlives this page. */
  kept: boolean;
}

export interface Notice {
  text: string;
  tone: "good" | "bad";
  findingUnassigned?: boolean;
}

const DRAFT_DELAY_MS = 300;

export function useEditor(finding: FindingRef, onSaved: () => void, reviewer = false) {
  const [editing, setState] = useState<Editing | null>(null);
  const [opening, setOpening] = useState("");
  const [notice, setNotice] = useState<Notice | null>(null);
  const [saved, setSaved] = useState<Record<string, number>>({});
  const current = useRef<Editing | null>(null);
  const request = useRef(0);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);

  const set = (next: Editing | null) => {
    current.current = next;
    setState(next);
  };

  const persist = () => {
    clearTimeout(timer.current);
    timer.current = undefined;
    const e = current.current;
    if (!e) return;
    let kept = true;
    if (!isDirty(e.session)) drafts.remove(finding, e.path);
    else kept = drafts.put(finding, e.path, { base: e.session.draftBase, text: e.session.text }, e.epoch);
    if (kept !== e.kept) set({ ...e, kept });
  };
  // Only what is still waiting to be written.
  const flush = () => {
    if (timer.current !== undefined) persist();
  };

  const start = async (path: string) => {
    persist();
    const mine = ++request.current;
    setOpening(path);
    setNotice(null);
    const epoch = drafts.epoch();
    const openFailure = async (fallback: string) => {
      const described = await describeFileFailure(finding, fallback, reviewer);
      if (mine !== request.current) return;
      setNotice({ tone: "bad", text: described.message, findingUnassigned: described.findingUnassigned });
    };
    try {
      const doc = await getDocument(finding, path);
      if (mine !== request.current) return;
      if (!doc) {
        await openFailure(`${path} is not on the server any more.`);
        return;
      }
      // What was typed into the open file while this one was loading.
      persist();
      const session = openSession(doc, drafts.get(finding, path));
      set({ path, id: mine, epoch, session, revision: mine, saving: false, problem: "", findingUnassigned: false, kept: true });
      persist();
    } catch {
      await openFailure(`Couldn't open ${path} for editing.`);
    } finally {
      if (mine === request.current) setOpening("");
    }
  };

  const change = (text: string) => {
    const e = current.current;
    if (!e) return;
    set({ ...e, session: { ...e.session, text } });
    clearTimeout(timer.current);
    timer.current = setTimeout(persist, DRAFT_DELAY_MS);
  };

  const applyEdits = async (
    path: string,
    edits: Pick<SuggestedEdit, "old" | "new">[],
  ): Promise<{ ok: boolean; error: string }> => {
    persist();
    const open = current.current;
    const same = !!open && open.path === path;
    if (same && blocksApply(open, path)) {
      return { ok: false, error: "This file is saving. Apply the changes after the save finishes." };
    }
    let mine = 0;
    if (!same) {
      mine = ++request.current;
      setOpening(path);
    }
    setNotice(null);
    const epoch = same ? open.epoch : drafts.epoch();
    try {
      let session: Session;
      if (same) {
        session = open.session;
      } else {
        const doc = await getDocument(finding, path);
        if (mine !== request.current) {
          return { ok: false, error: `Another file opened before the changes could be added to ${path}.` };
        }
        if (!doc) {
          const message = `${path} is not on the server any more.`;
          setNotice({ tone: "bad", text: message });
          return { ok: false, error: message };
        }
        persist();
        session = openSession(doc, drafts.get(finding, path));
      }
      const applied = applySuggestedEdits(session.text, edits);
      if (!applied.ok) {
        setNotice({ tone: "bad", text: applied.error });
        return { ok: false, error: applied.error };
      }
      const id = same ? open.id : mine;
      const revision = (same ? open.revision : 0) + 1;
      set({
        path,
        id,
        epoch,
        session: { ...session, text: applied.text },
        revision,
        saving: same ? open.saving : false,
        problem: "",
        findingUnassigned: false,
        kept: true,
      });
      persist();
      setNotice({
        tone: "good",
        text: `Added ${edits.length} ${edits.length === 1 ? "change" : "changes"} to ${path}. Read them, then Save.`,
      });
      return { ok: true, error: "" };
    } catch {
      if (same || mine === request.current) setNotice({ tone: "bad", text: `Couldn't open ${path} to add the changes.` });
      return { ok: false, error: `Couldn't open ${path} to add the changes.` };
    } finally {
      if (!same && mine === request.current) setOpening("");
    }
  };

  /** Closes the editor and leaves a file that is still loading to open. */
  const shut = () => {
    clearTimeout(timer.current);
    timer.current = undefined;
    set(null);
  };

  const close = () => {
    request.current++;
    setOpening("");
    shut();
  };

  const cancel = () => {
    const e = current.current;
    if (!e) return;
    if (isDirty(e.session) && !window.confirm(`Discard your changes to ${e.path}? This cannot be undone.`)) return;
    drafts.remove(finding, e.path);
    close();
  };

  /** True when there is nothing to lose, or the owner chose to leave it. */
  const mayLeave = () => {
    // Also drops the draft of a text that was edited back to the server's.
    persist();
    const e = current.current;
    if (!e || !isDirty(e.session)) return true;
    const kept = e.kept
      ? "They are kept in this browser until you save or log out."
      : "No copy of them is kept: they are lost if you close the page.";
    return window.confirm(`You have unsaved changes to ${e.path}. Leave? ${kept}`);
  };

  const save = async () => {
    const e = current.current;
    if (!e || e.saving || !isDirty(e.session)) return;
    persist();
    // Another file may be opening, or open, by the time the server answers.
    const stillHere = () => current.current?.id === e.id;
    const update = (part: Partial<Editing>) => stillHere() && set({ ...current.current!, ...part });
    update({ saving: true, problem: "", findingUnassigned: false });
    const result = await saveFile(finding, e.path, sessionRaw(e.session), e.session.server.sha);
    if (result.kind === "failed") {
      const described = await describeFileFailure(finding, result.message, reviewer);
      update({ saving: false, problem: described.message, findingUnassigned: described.findingUnassigned });
      return;
    }
    if (result.kind === "saved") {
      drafts.remove(finding, e.path);
      if (stillHere()) shut();
      setSaved((prev) => ({ ...prev, [e.path]: (prev[e.path] ?? 0) + 1 }));
      setNotice(
        result.committed
          ? { tone: "good", text: `${e.path} saved.` }
          : { tone: "bad", text: `${e.path} saved, not committed: ${result.commitError || "the server gave no reason"}` },
      );
      return onSaved();
    }
    // undefined: could not be loaded. null: the file is gone.
    const doc = await getDocument(finding, e.path).catch(() => undefined);
    if (!stillHere()) return;
    if (!doc) {
      const fallback =
        doc === null
          ? "The file is not on the server any more."
          : "The file changed on the server, and its new version could not be loaded. Save again to retry.";
      const described = await describeFileFailure(finding, fallback, reviewer);
      update({ saving: false, problem: described.message, findingUnassigned: described.findingUnassigned });
      return;
    }
    const session = rebase(current.current!.session, doc);
    if (!isDirty(session)) {
      drafts.remove(finding, e.path);
      shut();
      setNotice({ tone: "good", text: `The server already has this text in ${e.path}.` });
      return onSaved();
    }
    update({ session, saving: false, revision: current.current!.revision + 1, findingUnassigned: false });
  };

  const takeServer = () => {
    const e = current.current;
    if (!e || !window.confirm(`Replace your text with the server's version of ${e.path}?`)) return;
    clearTimeout(timer.current);
    timer.current = undefined;
    drafts.remove(finding, e.path);
    set({ ...e, session: withServerText(e.session), revision: e.revision + 1, problem: "", findingUnassigned: false, kept: true });
  };

  const discardDraft = (path: string) => {
    if (!window.confirm(`Discard your unsaved text for ${path}? This cannot be undone.`)) return;
    drafts.remove(finding, path);
    setNotice({ tone: "good", text: `Unsaved text for ${path} discarded.` });
  };

  const dirty = !!editing && isDirty(editing.session);
  const actions = useRef({ save, flush, persist, mayLeave });
  actions.current = { save, flush, persist, mayLeave };

  useEffect(() => {
    if (!dirty) return;
    const unguard = setLeaveGuard(() => actions.current.mayLeave());
    const beforeUnload = (event: BeforeUnloadEvent) => {
      actions.current.persist();
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", beforeUnload);
    return () => {
      unguard();
      window.removeEventListener("beforeunload", beforeUnload);
    };
  }, [dirty]);

  const open = editing !== null;
  useEffect(() => {
    if (!open) return;
    const keydown = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.key.toLowerCase() !== "s") return;
      event.preventDefault();
      void actions.current.save();
    };
    window.addEventListener("keydown", keydown);
    return () => window.removeEventListener("keydown", keydown);
  }, [open]);

  // A phone may drop a hidden tab without any other warning.
  useEffect(() => {
    const hide = () => actions.current.flush();
    window.addEventListener("pagehide", hide);
    document.addEventListener("visibilitychange", hide);
    return () => {
      window.removeEventListener("pagehide", hide);
      document.removeEventListener("visibilitychange", hide);
      actions.current.flush();
    };
  }, []);

  return {
    editing,
    opening,
    notice,
    saved,
    dismissNotice: () => setNotice(null),
    start,
    change,
    applyEdits,
    save,
    cancel,
    close,
    mayLeave,
    takeServer,
    discardDraft,
  };
}

export type Editor = ReturnType<typeof useEditor>;
