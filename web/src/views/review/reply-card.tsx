// One assistant reply: its text, and the suggested edits it offers as cards.
// Nothing is changed until the person accepts an edit and opens it in the editor.
import { lazy, Suspense, useEffect, useState } from "react";

import { Button } from "@/components/ui/button";
import type { Ask, AskReply } from "@/lib/ask";
import { drafts } from "@/lib/drafts";
import { blocksApply, type ServerDoc } from "@/lib/edit-session";
import { splitBom, toLf } from "@/lib/line-endings";
import type { FindingRef, ReviewFile } from "@/lib/review";
import { getDocument } from "@/lib/review-api";
import {
  ALREADY_APPLIED_TEXT,
  FILE_CHANGED_TEXT,
  NO_LONGER_FITS_TEXT,
  UNSAFE_TEXT,
  acceptSuggestion,
  editStatus,
  fileChanged,
  suggestionApplied,
  type AcceptedSuggestion,
  type SuggestedEdit,
} from "@/lib/suggest";
import { cn } from "@/lib/utils";
import { Note, RenderGuard, Source, TOUCH } from "./documents";
import type { Editor } from "./use-editor";

const SafeMarkdown = lazy(() => import("@/components/safe-markdown"));

function ReplyText({ text }: { text: string }) {
  return (
    <RenderGuard
      key={text}
      fallback={
        <div className="flex flex-col gap-2">
          <Note>This reply could not be rendered. Its text:</Note>
          <Source text={text} />
        </div>
      }
    >
      <Suspense fallback={<Note>Loading reply…</Note>}>
        <SafeMarkdown text={text} plainLinks />
      </Suspense>
    </RenderGuard>
  );
}

type CurrentText =
  | { status: "loading" }
  | { status: "error"; message: string }
  | { status: "ok"; text: string; sha: string };

/** The text suggestions are matched against: the editor's when open, else the draft or the server copy. */
function useCurrentText(finding: FindingRef, path: string, editor: Editor): CurrentText {
  const editing = editor.editing;
  const editingHere = editing !== null && editing.path === path;
  const ref = finding.platform + "/" + finding.handle + "/" + finding.slug;
  const [doc, setDoc] = useState<
    { status: "loading" } | { status: "error"; message: string } | { status: "ok"; value: ServerDoc }
  >({ status: "loading" });

  useEffect(() => {
    if (editingHere) return;
    const ctrl = new AbortController();
    setDoc({ status: "loading" });
    getDocument(finding, path, ctrl.signal).then(
      (value) => {
        if (ctrl.signal.aborted) return;
        setDoc(value === null ? { status: "error", message: "The file is not on the server any more." } : { status: "ok", value });
      },
      () => {
        if (!ctrl.signal.aborted) setDoc({ status: "error", message: "Couldn't read the file." });
      },
    );
    return () => ctrl.abort();
  }, [ref, path, editingHere]);

  if (editingHere && editing) {
    return { status: "ok", text: editing.session.text, sha: editing.session.server.sha };
  }
  if (doc.status === "error") return doc;
  if (doc.status === "loading") return { status: "loading" };
  const draft = drafts.get(finding, path);
  return {
    status: "ok",
    text: draft ? draft.text : toLf(splitBom(doc.value.raw).body),
    sha: doc.value.sha,
  };
}

function EditCard({
  index,
  total,
  edit,
  text,
  ready,
  changed,
  decision,
  locked,
  applied,
  onDecision,
}: {
  index: number;
  total: number;
  edit: SuggestedEdit;
  text: string | null;
  ready: boolean;
  changed: boolean;
  decision: "accept" | "reject" | undefined;
  locked: boolean;
  applied: boolean;
  onDecision: (decision: "accept" | "reject") => void;
}) {
  const status = editStatus(ready ? (text ?? "") : "", edit);
  const canAccept = ready && status.canAccept;
  const line = applied
    ? null
    : !ready
      ? null
      : status.unsafe
        ? { tone: "alert", text: UNSAFE_TEXT }
        : status.applied
          ? { tone: "status", text: ALREADY_APPLIED_TEXT }
          : status.fit !== "fits"
            ? { tone: "status", text: NO_LONGER_FITS_TEXT }
            : changed
              ? { tone: "status", text: FILE_CHANGED_TEXT }
              : null;
  return (
    <div aria-label={"Suggested edit " + (index + 1) + " of " + total} className="flex flex-col gap-2 rounded-md border px-3 py-2">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="min-w-0 flex-1">
          <div className="font-mono text-[11px] text-muted-foreground [overflow-wrap:anywhere]">
            Edit {index + 1} of {total}
          </div>
          {status.whyText && <p className="text-sm [overflow-wrap:anywhere]">Why: {status.whyText}</p>}
        </div>
        {!(ready && status.applied) && (
          <div className="flex shrink-0 gap-1">
            <Button
              type="button"
              size="sm"
              variant={decision === "accept" ? "secondary" : "outline"}
              className={TOUCH}
              aria-pressed={decision === "accept"}
              disabled={locked || !canAccept}
              onClick={() => onDecision("accept")}
            >
              Accept
            </Button>
            <Button
              type="button"
              size="sm"
              variant={decision === "reject" ? "secondary" : "outline"}
              className={TOUCH}
              aria-pressed={decision === "reject"}
              disabled={locked}
              onClick={() => onDecision("reject")}
            >
              Reject
            </Button>
          </div>
        )}
      </div>
      <div className="flex flex-col gap-1">
        <span className="font-mono text-[11px] uppercase tracking-[0.12em] text-muted-foreground">Removed</span>
        <div className="rounded-md border border-red-500/30 bg-red-500/10 px-2 py-1 font-mono text-xs whitespace-pre-wrap [overflow-wrap:anywhere]">
          {status.oldText}
        </div>
      </div>
      <div className="flex flex-col gap-1">
        <span className="font-mono text-[11px] uppercase tracking-[0.12em] text-muted-foreground">Added</span>
        <div className="rounded-md border border-emerald-500/30 bg-emerald-500/10 px-2 py-1 font-mono text-xs whitespace-pre-wrap [overflow-wrap:anywhere]">
          {status.newText}
        </div>
      </div>
      {line && (
        <p
          role={line.tone}
          className={cn(
            "text-xs whitespace-pre-wrap [overflow-wrap:anywhere]",
            line.tone === "alert"
              ? "text-destructive"
              : line.text === FILE_CHANGED_TEXT
                ? "text-amber-300"
                : line.text === ALREADY_APPLIED_TEXT
                  ? "text-muted-foreground"
                  : "text-destructive",
          )}
        >
          {line.text}
        </p>
      )}
    </div>
  );
}

function SuggestionCards({
  suggestion,
  askSha,
  finding,
  editor,
  busy,
  onAskAgain,
}: {
  suggestion: AcceptedSuggestion;
  askSha: string | undefined;
  finding: FindingRef;
  editor: Editor;
  busy: boolean;
  onAskAgain: () => void;
}) {
  const current = useCurrentText(finding, suggestion.path, editor);
  const [decisions, setDecisions] = useState<Record<number, "accept" | "reject">>({});
  const [applied, setApplied] = useState(false);
  const [applySaveCount, setApplySaveCount] = useState<number | null>(null);
  const [applying, setApplying] = useState(false);
  const [applyError, setApplyError] = useState("");

  const ready = current.status === "ok";
  const text = current.status === "ok" ? current.text : null;
  const statuses = suggestion.edits.map((edit) => editStatus(text ?? "", edit));
  const changed = current.status === "ok" && fileChanged(askSha, current.sha);
  const accepted = suggestion.edits.filter((_, i) => decisions[i] === "accept" && ready && statuses[i].canAccept);
  const alreadyApplied = ready && suggestionApplied(text ?? "", suggestion.edits);
  const anyNoFit = ready && statuses.some((status) => status.fit !== "fits" && !status.applied);
  const askAgainOffer = anyNoFit || applyError === NO_LONGER_FITS_TEXT || current.status === "error";
  const saving = blocksApply(editor.editing, suggestion.path);
  const saved = applied && applySaveCount !== null && (editor.saved[suggestion.path] ?? 0) > applySaveCount;
  const count = accepted.length;

  const decide = (index: number, decision: "accept" | "reject") => {
    if (applied || applying) return;
    setApplyError("");
    setDecisions((prev) => ({ ...prev, [index]: decision }));
  };

  const apply = async () => {
    if (applying || count === 0 || blocksApply(editor.editing, suggestion.path)) return;
    setApplying(true);
    setApplyError("");
    const result = await editor.applyEdits(
      suggestion.path,
      accepted.map(({ old, new: next }) => ({ old, new: next })),
    );
    setApplying(false);
    if (result.ok) {
      setApplied(true);
      setApplySaveCount(editor.saved[suggestion.path] ?? 0);
    } else setApplyError(result.error || "Couldn't add the changes.");
  };

  return (
    <div aria-label={"Suggested edits for " + suggestion.path} className="flex flex-col gap-2">
      <div className="font-mono text-[11px] text-muted-foreground [overflow-wrap:anywhere]">
        Suggested edits for {suggestion.path}
      </div>
      {suggestion.edits.map((edit, index) => (
        <EditCard
          key={index}
          index={index}
          total={suggestion.edits.length}
          edit={edit}
          text={text}
          ready={ready}
          changed={changed}
          decision={decisions[index]}
          locked={applied || applying}
          applied={applied}
          onDecision={(decision) => decide(index, decision)}
        />
      ))}
      {current.status === "loading" && <Note>Checking the file…</Note>}
      {current.status === "error" && (
        <p role="alert" className="text-xs text-destructive [overflow-wrap:anywhere]">
          {current.message}
        </p>
      )}
      {applied ? (
        <p role="status" className="text-xs text-muted-foreground [overflow-wrap:anywhere]">
          {saved ? "Saved to " + suggestion.path + "." : "Applied to the draft. Read it in the editor, then Save."}
        </p>
      ) : alreadyApplied ? (
        <p role="status" className="text-xs text-muted-foreground [overflow-wrap:anywhere]">
          {ALREADY_APPLIED_TEXT}
        </p>
      ) : (
        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            size="sm"
            className={TOUCH}
            disabled={busy || applying || saving || count === 0}
            onClick={() => void apply()}
          >
            {applying
              ? "Opening…"
              : "Open in editor with " + count + " " + (count === 1 ? "change" : "changes")}
          </Button>
          {askAgainOffer && (
            <Button type="button" variant="outline" size="sm" className={TOUCH} disabled={busy} onClick={onAskAgain}>
              Ask again
            </Button>
          )}
        </div>
      )}
      {saving && !applied && (
        <p role="status" className="text-xs text-muted-foreground [overflow-wrap:anywhere]">
          Saving this file. The changes can be added after the save finishes.
        </p>
      )}
      {applyError && (
        <p role="alert" className="text-xs text-destructive whitespace-pre-wrap [overflow-wrap:anywhere]">
          {applyError}
        </p>
      )}
    </div>
  );
}

export function ReplyCard({
  reply,
  ask,
  files,
  finding,
  editor,
  busy,
  onAskAgain,
}: {
  reply: AskReply;
  ask: Ask;
  files: ReviewFile[] | null;
  finding: FindingRef;
  editor: Editor;
  busy: boolean;
  onAskAgain: () => void;
}) {
  const accepted = acceptSuggestion(reply.text, ask, reply.author, files);
  return (
    <div className="flex flex-col gap-1 rounded-md border px-3 py-2">
      <div className="font-mono text-[11px] text-muted-foreground [overflow-wrap:anywhere]">{reply.author}</div>
      {accepted ? (
        <>
          {accepted.prose && <ReplyText text={accepted.prose} />}
          <SuggestionCards
            suggestion={accepted}
            askSha={ask.meta.sha}
            finding={finding}
            editor={editor}
            busy={busy}
            onAskAgain={onAskAgain}
          />
        </>
      ) : (
        <ReplyText text={reply.text} />
      )}
    </div>
  );
}
