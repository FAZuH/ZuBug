// The one file being edited on the review page: draft, save, conflict, leaving.
import { useEffect, useRef, useState } from "react";

import { drafts } from "@/lib/drafts";
import { isDirty, openSession, rebase, sessionRaw, withServerText, type Session } from "@/lib/edit-session";
import type { FindingRef } from "@/lib/review";
import { getDocument, saveFile } from "@/lib/review-api";
import { setLeaveGuard } from "@/lib/router";

export interface Editing {
  path: string;
  session: Session;
  /** Changes when the editor must be given new text. */
  revision: number;
  saving: boolean;
  /** Why the last save did not happen. */
  problem: string;
  /** False: the browser could not keep a copy of the text. */
  kept: boolean;
}

export interface Notice {
  text: string;
  tone: "good" | "bad";
}

const DRAFT_DELAY_MS = 300;

export function useEditor(finding: FindingRef, onSaved: () => void) {
  const [editing, setState] = useState<Editing | null>(null);
  const [opening, setOpening] = useState("");
  const [notice, setNotice] = useState<Notice | null>(null);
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
    if (!isDirty(e.session)) return drafts.remove(finding, e.path);
    const kept = drafts.put(finding, e.path, { base: e.session.draftBase, text: e.session.text });
    if (kept !== e.kept) set({ ...e, kept });
  };
  // Only what is still waiting: a logout in another tab must not be undone.
  const flush = () => {
    if (timer.current !== undefined) persist();
  };

  const start = async (path: string) => {
    persist();
    const mine = ++request.current;
    setOpening(path);
    setNotice(null);
    try {
      const doc = await getDocument(finding, path);
      if (mine !== request.current) return;
      if (!doc) return setNotice({ tone: "bad", text: `${path} is not on the server any more.` });
      set({ path, session: openSession(doc, drafts.get(finding, path)), revision: mine, saving: false, problem: "", kept: true });
      persist();
    } catch {
      if (mine === request.current) setNotice({ tone: "bad", text: `Couldn't open ${path} for editing.` });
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

  const close = () => {
    request.current++;
    setOpening("");
    set(null);
  };

  const cancel = () => {
    const e = current.current;
    if (!e) return;
    if (isDirty(e.session) && !window.confirm(`Discard your changes to ${e.path}? This cannot be undone.`)) return;
    clearTimeout(timer.current);
    timer.current = undefined;
    drafts.remove(finding, e.path);
    close();
  };

  /** True when there is nothing to lose, or the owner chose to leave it. */
  const mayLeave = () => {
    const e = current.current;
    if (!e || !isDirty(e.session)) return true;
    persist();
    const kept = current.current?.kept
      ? "They are kept in this browser until you save or log out."
      : "This browser could not keep a copy: they are lost if you close the page.";
    return window.confirm(`You have unsaved changes to ${e.path}. Leave? ${kept}`);
  };

  const save = async () => {
    const e = current.current;
    if (!e || e.saving || !isDirty(e.session)) return;
    persist();
    const mine = request.current;
    const stillHere = () => mine === request.current && current.current !== null;
    const update = (part: Partial<Editing>) => stillHere() && set({ ...current.current!, ...part });
    update({ saving: true, problem: "" });
    const result = await saveFile(finding, e.path, sessionRaw(e.session), e.session.server.sha);
    if (result.kind === "failed") return void update({ saving: false, problem: result.message });
    if (result.kind === "saved") {
      clearTimeout(timer.current);
      timer.current = undefined;
      drafts.remove(finding, e.path);
      if (!stillHere()) return;
      close();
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
    if (!doc)
      return void update({
        saving: false,
        problem:
          doc === null
            ? "The file is not on the server any more."
            : "The file changed on the server, and its new version could not be loaded. Save again to retry.",
      });
    const session = rebase(current.current!.session, doc);
    if (!isDirty(session)) {
      drafts.remove(finding, e.path);
      close();
      setNotice({ tone: "good", text: `The server already has this text in ${e.path}.` });
      return onSaved();
    }
    update({ session, saving: false, revision: current.current!.revision + 1 });
  };

  const takeServer = () => {
    const e = current.current;
    if (!e || !window.confirm(`Replace your text with the server's version of ${e.path}?`)) return;
    clearTimeout(timer.current);
    timer.current = undefined;
    drafts.remove(finding, e.path);
    set({ ...e, session: withServerText(e.session), revision: e.revision + 1, problem: "" });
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
    dismissNotice: () => setNotice(null),
    start,
    change,
    save,
    cancel,
    close,
    mayLeave,
    takeServer,
    discardDraft,
  };
}

export type Editor = ReturnType<typeof useEditor>;
