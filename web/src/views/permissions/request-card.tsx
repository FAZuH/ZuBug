// One request. The kinds differ by layout and controls; its text is hostile.
import { useId, useState, type ReactNode } from "react";

import { ExactBlock, Visible } from "@/components/exact-text";
import { ErrorText } from "@/components/shared";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { ActionResult } from "@/lib/campaigns-api";
import { timeLeft } from "@/lib/format";
import {
  allowWords,
  answersOf,
  canApprove,
  EMPTY_ANSWER,
  messageOf,
  type AnswerDraft,
  type Decision,
  type PendingRequest,
  type Question,
} from "@/lib/requests";
import { cn } from "@/lib/utils";
import { visibleText } from "@/lib/visible";

const TOUCH = "pointer-coarse:min-h-11";
const PROSE = "text-sm whitespace-pre-wrap [overflow-wrap:anywhere] [unicode-bidi:isolate]";
const FIELD = "min-w-0 pointer-coarse:h-11";
const REFUSE = cn("shrink-0 border-red-500/40 text-red-300", TOUCH);
const DECIDE_ROW = "flex items-center justify-between gap-6 border-t pt-4";
const STALE_BADGE = "border-zinc-500/40 bg-zinc-500/15 text-zinc-300";
const URGENT_MS = 5 * 60_000;

/** What is missing from the text above: the admin decides on it. */
function Missing({ truncated, redacted, blocks }: { truncated: boolean; redacted: boolean; blocks?: boolean }) {
  if (!truncated && !redacted) return null;
  const words = [
    truncated && (blocks ? "Cut off, cannot be approved" : "Cut off"),
    redacted && "Secrets hidden",
  ].filter(Boolean);
  return <p className="text-xs text-amber-300">{words.join(" · ")}</p>;
}

function QuestionFields({
  question,
  draft,
  onChange,
}: {
  question: Question;
  draft: AnswerDraft;
  onChange: (draft: AnswerDraft) => void;
}) {
  const name = useId();
  const pick = (label: string, on: boolean) => {
    if (!question.multiple) return onChange({ picked: [label], typed: "" });
    onChange({ ...draft, picked: on ? [...draft.picked, label] : draft.picked.filter((other) => other !== label) });
  };

  return (
    <fieldset className="min-w-0 space-y-2">
      <legend className="font-mono text-[11px] text-muted-foreground">
        <Visible text={question.header} />
      </legend>
      <p className={PROSE}>
        <Visible text={question.question} />
      </p>
      {question.options.map((option, i) => (
        <label key={i} className="flex cursor-pointer items-start gap-2 py-1 pointer-coarse:min-h-11">
          <input
            type={question.multiple ? "checkbox" : "radio"}
            name={name}
            checked={draft.picked.includes(option.label)}
            onChange={(e) => pick(option.label, e.target.checked)}
            className="mt-0.5 size-4 shrink-0 accent-primary"
          />
          <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">
            <span className="block text-sm">
              <Visible text={option.label} />
            </span>
            {option.description && (
              <span className="block text-xs text-muted-foreground">
                <Visible text={option.description} />
              </span>
            )}
          </span>
        </label>
      ))}
      {question.custom && (
        <Input
          aria-label="Your answer"
          placeholder={question.options.length > 0 ? "Other answer" : "Answer"}
          value={draft.typed}
          onChange={(e) => onChange({ picked: question.multiple ? draft.picked : [], typed: e.target.value })}
          className={FIELD}
        />
      )}
    </fieldset>
  );
}

export type CardAction = "approve_once" | "approve_campaign" | "refuse" | "answer" | "done" | "dismiss";

/** The exact decision body and outcome word for one card action. */
export function decisionFor(
  action: CardAction,
  message = "",
  answers: string[][] | null = null,
): { decision: Decision; outcome: string } | null {
  const withMessage = messageOf(message);
  if (action === "approve_once") return { decision: { decision: "approve_once" }, outcome: "Approved once" };
  if (action === "approve_campaign") return { decision: { decision: "approve_campaign" }, outcome: "Allowed for the campaign" };
  if (action === "refuse") return { decision: { decision: "refuse", ...withMessage }, outcome: "Refused" };
  if (action === "done") return { decision: { decision: "done", ...withMessage }, outcome: "Done" };
  if (action === "dismiss") return { decision: { decision: "refuse", ...withMessage }, outcome: "Dismissed" };
  return answers ? { decision: { decision: "answer", answers }, outcome: "Answered" } : null;
}

export interface RequestCardViewProps {
  request: PendingRequest;
  now: number;
  /** What became of it; null while it waits. */
  closed: string | null;
  /** Other permissions of the same campaign, machine and session, which close with a refusal. */
  others: number;
  busy: boolean;
  error: string;
  message: string;
  drafts: ReadonlyMap<number, AnswerDraft>;
  onMessage: (value: string) => void;
  onDraft: (index: number, draft: AnswerDraft) => void;
  onDecide: (decision: Decision, outcome: string) => void;
}

export function RequestCardView({
  request,
  now,
  closed,
  others,
  busy,
  error,
  message,
  drafts,
  onMessage,
  onDraft,
  onDecide,
}: RequestCardViewProps) {
  const stale = request.status === "stale";
  const off = busy || closed !== null || stale;
  const left = request.deadline === null ? null : Date.parse(request.deadline) - now;
  const send = (action: CardAction, answers: string[][] | null = null, text = message) => {
    const payload = decisionFor(action, text, answers);
    if (payload) onDecide(payload.decision, payload.outcome);
  };

  const messageField = (label: string, placeholder: string) => (
    <Input
      aria-label={label}
      placeholder={placeholder}
      value={message}
      disabled={off}
      onChange={(e) => onMessage(e.target.value)}
      className={cn(FIELD, "flex-1")}
    />
  );

  let body: ReactNode;
  if (request.kind === "permission") {
    const approvable = canApprove(request);
    body = (
      <>
        <div className="space-y-1">
          <p className="font-mono text-[11px] text-muted-foreground">
            <Visible text={request.tool} exact />
          </p>
          <ExactBlock label="Target" text={request.target} />
          <Missing truncated={request.target_truncated} redacted={request.target_redacted} blocks />
        </div>
        {(request.detail || request.detail_truncated || request.detail_redacted) && (
          <div className="space-y-1">
            {request.detail && <ExactBlock label="Detail" text={request.detail} quiet />}
            <Missing truncated={request.detail_truncated} redacted={request.detail_redacted} />
          </div>
        )}
        {!stale && (
          <>
            <div className="flex flex-col gap-2 sm:flex-row sm:flex-wrap">
              <Button
                type="button"
                disabled={off || !approvable}
                onClick={() => send("approve_once")}
                className={TOUCH}
              >
                Approve once
              </Button>
              <Button
                type="button"
                variant="outline"
                disabled={off || !approvable}
                onClick={() => send("approve_campaign")}
                className={cn("h-auto min-h-9 py-2 whitespace-normal", TOUCH)}
              >
                {allowWords(request.tool)}
              </Button>
            </div>
            <div className="flex items-center gap-2 border-t pt-4">
              {messageField("Message to the agent", "Message")}
              <Button
                type="button"
                variant="outline"
                disabled={off}
                onClick={() => send("refuse")}
                className={REFUSE}
              >
                Refuse{others > 0 && ` +${others} ${others === 1 ? "other" : "others"}`}
              </Button>
            </div>
          </>
        )}
      </>
    );
  } else if (request.kind === "question") {
    const answers = answersOf(request.questions, drafts);
    body = stale ? (
      <div className="min-w-0 space-y-4">
        {request.questions.map((question, i) => (
          <div key={i} className="min-w-0 space-y-2">
            <p className="font-mono text-[11px] text-muted-foreground">
              <Visible text={question.header} />
            </p>
            <p className={PROSE}>
              <Visible text={question.question} />
            </p>
            {question.options.length > 0 && (
              <ul className="space-y-1">
                {question.options.map((option, j) => (
                  <li key={j} className="min-w-0 [overflow-wrap:anywhere]">
                    <span className="block text-sm">
                      <Visible text={option.label} />
                    </span>
                    {option.description && (
                      <span className="block text-xs text-muted-foreground">
                        <Visible text={option.description} />
                      </span>
                    )}
                  </li>
                ))}
              </ul>
            )}
          </div>
        ))}
      </div>
    ) : (
      <>
        <fieldset disabled={off} className="min-w-0 space-y-4">
          {request.questions.map((question, i) => (
            <QuestionFields
              key={i}
              question={question}
              draft={drafts.get(i) ?? EMPTY_ANSWER}
              onChange={(draft) => onDraft(i, draft)}
            />
          ))}
        </fieldset>
        <div className={DECIDE_ROW}>
          <Button
            type="button"
            disabled={off || !answers}
            onClick={() => answers && send("answer", answers)}
            className={TOUCH}
          >
            Answer
          </Button>
          <Button
            type="button"
            variant="outline"
            disabled={off}
            onClick={() => send("refuse", null, "")}
            className={REFUSE}
          >
            Refuse
          </Button>
        </div>
      </>
    );
  } else {
    body = (
      <>
        <div className="space-y-1">
          <p className={PROSE}>
            <Visible text={request.detail} />
          </p>
          <Missing truncated={request.detail_truncated} redacted={request.detail_redacted} />
        </div>
        {!stale && (
          <>
            <div className="flex">{messageField("Message to the agent", "deadbolt://vault/item/field")}</div>
            <div className={DECIDE_ROW}>
              <Button
                type="button"
                disabled={off}
                onClick={() => send("done")}
                className={TOUCH}
              >
                Done
              </Button>
              <Button
                type="button"
                variant="outline"
                disabled={off}
                onClick={() => send("dismiss")}
                className={REFUSE}
              >
                Dismiss
              </Button>
            </div>
          </>
        )}
      </>
    );
  }

  return (
    <article
      aria-label={"Request from " + visibleText(request.machine)}
      className={cn("space-y-3 rounded-lg border bg-card p-4", closed !== null && "opacity-60")}
    >
      <div className="flex items-baseline justify-between gap-3">
        <p className="min-w-0 font-mono text-sm break-all">
          <span className="font-semibold">
            <Visible text={request.machine} />
          </span>
          <span className="ml-2 text-muted-foreground">
            <Visible text={request.role} />
          </span>
        </p>
        {closed !== null ? (
          <p aria-live="polite" className="shrink-0 text-xs text-muted-foreground">
            {closed}
          </p>
        ) : stale ? (
          <Badge variant="outline" className={cn("shrink-0 font-mono text-[11px]", STALE_BADGE)}>
            stale
          </Badge>
        ) : (
          <p
            // Only the outcome is announced, not every passing minute.
            aria-live="off"
            className={cn("shrink-0 text-xs text-muted-foreground", left !== null && left < URGENT_MS && "text-amber-300")}
          >
            {left === null ? "" : timeLeft(left) + " left"}
          </p>
        )}
      </div>
      {body}
      {error && (
        <ErrorText>
          <Visible text={error} />
        </ErrorText>
      )}
    </article>
  );
}

export interface RequestCardProps {
  request: PendingRequest;
  now: number;
  closed: string | null;
  others: number;
  /** `outcome` is what the card says once the server took the decision. */
  onDecide: (decision: Decision, outcome: string) => Promise<ActionResult>;
}

export function RequestCard({ request, now, closed, others, onDecide }: RequestCardProps) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const [drafts, setDrafts] = useState<ReadonlyMap<number, AnswerDraft>>(() => new Map());

  async function decide(decision: Decision, outcome: string) {
    if (busy || closed !== null || request.status === "stale") return;
    setBusy(true);
    setError("");
    const result = await onDecide(decision, outcome);
    setBusy(false);
    if (result.kind === "failed") setError(result.message);
  }

  return (
    <RequestCardView
      request={request}
      now={now}
      closed={closed}
      others={others}
      busy={busy}
      error={error}
      message={message}
      drafts={drafts}
      onMessage={setMessage}
      onDraft={(index, draft) => setDrafts((old) => new Map(old).set(index, draft))}
      onDecide={(decision, outcome) => void decide(decision, outcome)}
    />
  );
}
