// The Ask panel: one question at a time, its replies, and Ask again.
import { useState, type FormEvent } from "react";

import { Eyebrow } from "@/components/shared";
import { Button } from "@/components/ui/button";
import {
  ASSISTANT_ONLINE_TEXT,
  ASSISTANT_PAUSED_TEXT,
  MAX_QUESTION,
  NO_ASSISTANT_TEXT,
  NO_BOARD_TEXT,
  SAVED_VERSION_TEXT,
  askBlocksNewQuestion,
  askStatus,
  type Ask,
} from "@/lib/ask";
import type { FindingRef, ReviewFile } from "@/lib/review";
import { assistantReadable, writableFile } from "@/lib/suggest";
import { cn } from "@/lib/utils";
import { Note, TOUCH } from "./documents";
import { ReplyCard } from "./reply-card";
import { useAsk } from "./use-ask";
import type { Editor } from "./use-editor";

function QuestionCard({
  ask,
  replies,
  threadLoading,
  busy,
  onCancel,
  onAskAgain,
}: {
  ask: Ask;
  replies: number;
  threadLoading: boolean;
  busy: boolean;
  onCancel: () => void;
  onAskAgain: () => void;
}) {
  const status = askStatus(ask);
  const open = status.kind === "waiting" || status.kind === "answering";
  const answeredWithoutReply = status.kind === "done" && !threadLoading && replies === 0;
  return (
    <div className="flex flex-col gap-2 rounded-md border px-3 py-2">
      <div className="font-mono text-[11px] text-muted-foreground">You</div>
      <p className="text-sm whitespace-pre-wrap [overflow-wrap:anywhere]">{ask.question}</p>
      {status.kind === "waiting" && (
        <p role="status" className="text-xs text-muted-foreground">
          {status.text}
        </p>
      )}
      {status.kind === "answering" && (
        <p role="status" className="text-xs text-muted-foreground">
          {status.text}
        </p>
      )}
      {answeredWithoutReply && (
        <p role="status" className="text-xs text-muted-foreground">
          The assistant answered, but no reply is shown.
        </p>
      )}
      {status.kind === "failed" && (
        <div className="flex flex-wrap items-center gap-2">
          <p role="alert" className="text-xs text-destructive whitespace-pre-wrap [overflow-wrap:anywhere]">
            {status.text || "Failed."}
          </p>
          <Button type="button" variant="outline" size="sm" className={TOUCH} disabled={busy} onClick={onAskAgain}>
            Ask again
          </Button>
        </div>
      )}
      {status.kind === "stopped" && (
        <div className="flex flex-wrap items-center gap-2">
          <p role="status" className="text-xs text-amber-300 [overflow-wrap:anywhere]">
            {status.text}
          </p>
          <Button type="button" variant="outline" size="sm" className={TOUCH} disabled={busy} onClick={onAskAgain}>
            Ask again
          </Button>
        </div>
      )}
      {status.kind === "other" && status.text && (
        <p role="status" className="text-xs text-muted-foreground">
          {status.text}
        </p>
      )}
      {open && (
        <div>
          <Button type="button" variant="ghost" size="sm" className={cn(TOUCH, "-ml-2")} disabled={busy} onClick={onCancel}>
            Cancel
          </Button>
        </div>
      )}
    </div>
  );
}

export function AskPanel({
  finding,
  openPath,
  unsaved,
  files,
  editor,
}: {
  finding: FindingRef;
  openPath: string;
  unsaved: boolean;
  files: ReviewFile[] | null;
  editor: Editor;
}) {
  const ask = useAsk(finding);
  const [text, setText] = useState("");
  const question = text.trim();
  const shown = ask.shown;
  const blocked = askBlocksNewQuestion(shown);
  const canSuggest = !!openPath && assistantReadable(openPath) && writableFile(files, openPath);

  const submitWith = async (edit: boolean) => {
    if (ask.busy || blocked || (!edit && !question)) return;
    if (await ask.ask(question, openPath, edit)) setText("");
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    void submitWith(false);
  };

  const hint =
    ask.presence === "none"
      ? NO_ASSISTANT_TEXT
      : ask.presence === "paused"
        ? ASSISTANT_PAUSED_TEXT
        : ask.presence === "online"
          ? ASSISTANT_ONLINE_TEXT
          : "";

  return (
    <div className="flex min-w-0 flex-col gap-3">
      <Eyebrow>Ask</Eyebrow>
      {ask.board === "loading" && <Note>Loading questions…</Note>}
      {ask.board === "none" && <Note>{NO_BOARD_TEXT}</Note>}
      {ask.board === "error" && (
        <div className="flex flex-wrap items-center gap-2">
          <Note>Couldn't load the questions. {ask.error}</Note>
          <Button type="button" variant="outline" size="sm" className={TOUCH} onClick={ask.reload}>
            Retry
          </Button>
        </div>
      )}
      {ask.board === "ok" && (
        <>
          {unsaved && <Note>{SAVED_VERSION_TEXT}</Note>}
          {hint && (
            <p role="status" className="text-xs text-muted-foreground [overflow-wrap:anywhere]">
              {hint}
            </p>
          )}
          {shown && (
            <div className="flex flex-col gap-2" aria-label="Question and replies">
              <QuestionCard
                ask={shown}
                replies={ask.replies.length}
                threadLoading={ask.threadLoading}
                busy={ask.busy}
                onCancel={() => void ask.cancelCurrent()}
                onAskAgain={() => void ask.askAgain()}
              />
              {ask.threadLoading && ask.replies.length === 0 && <Note>Loading replies…</Note>}
              {ask.replies.map((reply) => (
                <ReplyCard
                  key={reply.id}
                  reply={reply}
                  ask={shown}
                  files={files}
                  finding={finding}
                  editor={editor}
                  busy={ask.busy}
                  onAskAgain={() => void ask.askAgain()}
                />
              ))}
            </div>
          )}
          <form onSubmit={submit} className="flex flex-col gap-2">
            <textarea
              aria-label="Question"
              placeholder="Ask about this finding…"
              value={text}
              rows={3}
              maxLength={MAX_QUESTION}
              disabled={ask.busy || blocked}
              onChange={(e) => setText(e.target.value)}
              className="min-h-24 w-full min-w-0 rounded-md border bg-zinc-950 p-2 text-base leading-relaxed [overflow-wrap:anywhere] placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-60"
            />
            <div className="flex items-center justify-between gap-2">
              <span className="font-mono text-[11px] text-muted-foreground tabular-nums">
                {blocked
                  ? "Wait for this answer or cancel it before asking another."
                  : text.length > 0
                    ? text.length + "/" + MAX_QUESTION
                    : ""}
              </span>
              <div className="flex items-center gap-2">
                {canSuggest && (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    className={TOUCH}
                    disabled={ask.busy || blocked}
                    onClick={() => void submitWith(true)}
                  >
                    Suggest an edit
                  </Button>
                )}
                <Button type="submit" size="sm" className={TOUCH} disabled={ask.busy || blocked || !question}>
                  {ask.busy ? "Sending…" : "Send"}
                </Button>
              </div>
            </div>
            <p className="text-xs text-muted-foreground">
              Replies arrive in a board thread, usually not instantly.
            </p>
            {ask.actionError && (
              <p role="alert" className="text-sm text-destructive [overflow-wrap:anywhere]">
                {ask.actionError}
              </p>
            )}
          </form>
        </>
      )}
    </div>
  );
}
