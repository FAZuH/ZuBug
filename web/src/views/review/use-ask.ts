// The Ask panel's data: the asks of one finding, the shown thread (polled while
// open), an online hint, and create / cancel / ask-again actions.
import { useCallback, useEffect, useMemo, useState } from "react";

import { getBoard, getJSON, isAbortError } from "@/lib/api";
import {
  ASK_POLL_MS,
  askTaskBody,
  assistantPresence,
  cancelAsk,
  createAsk,
  needsPoll,
  previousAskId,
  readAskThread,
  readAsks,
  shownAsk,
  type Ask,
  type AskReply,
  type AssistantPresence,
  type FetchLike,
} from "@/lib/ask";
import type { FindingRef } from "@/lib/review";
import { getDocument } from "@/lib/review-api";

export type AskBoard = "loading" | "none" | "ok" | "error";
export type AskPresence = "loading" | AssistantPresence | "unknown";

const browserFetch: FetchLike = (input, init) => fetch(input, init);
const PRESENCE_POLL_MS = 30_000;

export interface AskState {
  board: AskBoard;
  error: string;
  presence: AskPresence;
  shown: Ask | null;
  replies: AskReply[];
  threadLoading: boolean;
  busy: boolean;
  actionError: string;
  reload: () => void;
  ask: (question: string, openPath: string, edit?: boolean) => Promise<boolean>;
  cancelCurrent: () => Promise<boolean>;
  askAgain: () => Promise<boolean>;
}

export function useAsk(finding: FindingRef): AskState {
  const ref = finding.platform + "/" + finding.handle + "/" + finding.slug;
  const [board, setBoard] = useState<AskBoard>("loading");
  const [asks, setAsks] = useState<Ask[]>([]);
  const [error, setError] = useState("");
  const [presence, setPresence] = useState<AskPresence>("loading");
  const [thread, setThread] = useState<{ id: string; replies: AskReply[] } | null>(null);
  const [threadLoading, setThreadLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState("");
  const [reloadTick, setReloadTick] = useState(0);
  const shown = useMemo(() => shownAsk(asks), [asks]);
  const loadingThread = board === "ok" && !!shown && (thread?.id !== shown.id || threadLoading);

  const reload = useCallback(() => setReloadTick((t) => t + 1), []);

  useEffect(() => {
    const ctrl = new AbortController();
    let cancelled = false;
    setBoard((current) => (current === "ok" ? current : "loading"));
    setError("");
    readAsks(getBoard, ref, ctrl.signal).then(
      (list) => {
        if (cancelled) return;
        if (list === null) {
          setBoard("none");
          setAsks([]);
          return;
        }
        setBoard("ok");
        setAsks(list);
      },
      (e) => {
        if (cancelled || isAbortError(e)) return;
        setBoard("error");
        setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => {
      cancelled = true;
      ctrl.abort();
    };
  }, [ref, reloadTick]);

  useEffect(() => {
    const ctrl = new AbortController();
    let cancelled = false;
    const load = () => {
      getJSON("/api/agents", ctrl.signal).then(
        (data) => !cancelled && setPresence(assistantPresence(data)),
        (e) => !cancelled && !isAbortError(e) && setPresence("unknown"),
      );
    };
    load();
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") load();
    }, PRESENCE_POLL_MS);
    const onVisibility = () => {
      if (document.visibilityState === "visible") load();
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      cancelled = true;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisibility);
      ctrl.abort();
    };
  }, [ref]);

  const shownId = shown?.id ?? "";
  const shownState = shown?.state ?? "";

  useEffect(() => {
    if (board !== "ok" || !shown) {
      setThread(null);
      setThreadLoading(false);
      return;
    }
    const ask = shown;
    let cancelled = false;
    const controllers = new Set<AbortController>();
    const load = (initial: boolean) => {
      if (initial) setThreadLoading(true);
      const ctrl = new AbortController();
      controllers.add(ctrl);
      readAskThread(getBoard, ask, ctrl.signal).then(
        (result) => {
          controllers.delete(ctrl);
          if (cancelled || !result) return;
          setThread({ id: ask.id, replies: result.replies });
          if (result.ask) {
            setAsks((prev) => {
              const index = prev.findIndex((item) => item.id === result.ask!.id);
              if (index < 0) return prev;
              const old = prev[index];
              const next = result.ask!;
              if (old.state === next.state && old.reason === next.reason && old.claimedBy === next.claimedBy) return prev;
              const copy = prev.slice();
              copy[index] = next;
              return copy;
            });
          }
          if (initial) setThreadLoading(false);
        },
        (e) => {
          controllers.delete(ctrl);
          if (cancelled || isAbortError(e)) return;
          if (initial) setThreadLoading(false);
        },
      );
    };
    load(true);
    const open = needsPoll(ask, true);
    const timer = open
      ? window.setInterval(() => {
          if (needsPoll(ask, document.visibilityState === "visible")) load(false);
        }, ASK_POLL_MS)
      : undefined;
    const onVisibility = () => {
      if (document.visibilityState === "visible" && needsPoll(ask, true)) load(false);
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      cancelled = true;
      if (timer !== undefined) clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisibility);
      for (const ctrl of controllers) ctrl.abort();
    };
  }, [board, shownId, shownState]);

  const ask = useCallback(
    async (question: string, openPath: string, edit = false): Promise<boolean> => {
      if (busy) return false;
      setBusy(true);
      setActionError("");
      try {
        let path: string | null = null;
        let sha: string | null = null;
        if (openPath) {
          try {
            const doc = await getDocument(finding, openPath);
            if (doc) {
              path = openPath;
              sha = doc.sha;
            } else if (edit) {
              setActionError("Couldn't read the version of " + openPath + ".");
              return false;
            }
          } catch {
            setActionError("Couldn't read the version of " + openPath + ".");
            return false;
          }
        }
        const body = askTaskBody({
          finding,
          question,
          path,
          sha,
          edit,
          follows: previousAskId(asks),
        });
        const result = await createAsk(browserFetch, body);
        if (!result.ok) {
          setActionError(result.error || "Couldn't ask the question.");
          return false;
        }
        reload();
        return true;
      } finally {
        setBusy(false);
      }
    },
    [busy, finding, asks, reload],
  );

  const cancelCurrent = useCallback(async (): Promise<boolean> => {
    if (busy || !shown) return false;
    setBusy(true);
    setActionError("");
    try {
      const result = await cancelAsk(browserFetch, shown.id, "Canceled on the review page.");
      if (!result.ok) {
        setActionError(result.error || "Couldn't cancel the question.");
        return false;
      }
      reload();
      return true;
    } finally {
      setBusy(false);
    }
  }, [busy, shown, reload]);

  const askAgain = useCallback(async (): Promise<boolean> => {
    if (busy || !shown) return false;
    setBusy(true);
    setActionError("");
    try {
      if (shown.state === "ready" || shown.state === "claimed") {
        const canceled = await cancelAsk(browserFetch, shown.id, "Ask again");
        if (!canceled.ok) {
          setActionError(canceled.error || "Couldn't cancel the old question.");
          return false;
        }
      }
      let path = shown.meta.path ?? null;
      let sha = shown.meta.sha ?? null;
      if (path) {
        try {
          const doc = await getDocument(finding, path);
          if (doc) sha = doc.sha;
          else {
            path = null;
            sha = null;
          }
        } catch {
          // Keep the version the ask had; the page shows that it changed.
        }
      }
      const body = askTaskBody({
        finding,
        question: shown.question,
        path,
        sha,
        edit: shown.meta.edit,
        follows: shown.id,
      });
      const created = await createAsk(browserFetch, body);
      if (!created.ok) {
        setActionError(created.error || "Couldn't ask the question again.");
        return false;
      }
      reload();
      return true;
    } finally {
      setBusy(false);
    }
  }, [busy, shown, finding, reload]);

  return {
    board,
    error,
    presence,
    shown,
    replies: thread?.id === shownId ? thread.replies : [],
    threadLoading: loadingThread,
    busy,
    actionError,
    reload,
    ask,
    cancelCurrent,
    askAgain,
  };
}
