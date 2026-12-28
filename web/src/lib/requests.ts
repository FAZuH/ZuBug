// Requests waiting for the admin, as GET /api/requests lists them, and the
// rules of the permissions page. Every string in a request is hostile: it is
// kept exactly as sent.
import { rec, text } from "./campaigns";

export interface Option {
  label: string;
  description: string;
}

export interface Question {
  header: string;
  question: string;
  options: Option[];
  multiple: boolean;
  custom: boolean;
}

export type RequestKind = "permission" | "question" | "needs_you";
export type RequestStatus = "pending" | "stale";

export interface PendingRequest {
  id: string;
  campaign: string;
  machine: string;
  session: string;
  role: string;
  kind: RequestKind;
  tool: string;
  target: string;
  target_truncated: boolean;
  target_redacted: boolean;
  detail: string;
  detail_truncated: boolean;
  detail_redacted: boolean;
  questions: Question[];
  deadline: string | null;
  status: RequestStatus;
}

export interface RequestList {
  total: number;
  requests: PendingRequest[];
}

export type Decision =
  | { decision: "approve_once" }
  | { decision: "approve_campaign" }
  | { decision: "refuse"; message?: string }
  | { decision: "answer"; answers: string[][] }
  | { decision: "done"; message?: string };

// Every question keeps its place: an answer is matched to it by position.
function parseQuestion(value: unknown): Question {
  const raw = rec(value);
  const options = Array.isArray(raw?.options) ? raw.options : [];
  return {
    header: text(raw?.header),
    question: text(raw?.question),
    options: options.flatMap((item) => {
      const option = rec(item);
      return text(option?.label) ? [{ label: text(option?.label), description: text(option?.description) }] : [];
    }),
    multiple: raw?.multiple === true,
    custom: raw?.custom === true,
  };
}

export function parseRequest(value: unknown): PendingRequest | null {
  const raw = rec(value);
  const kind = raw?.kind;
  if (!raw || !text(raw.id) || (kind !== "permission" && kind !== "question" && kind !== "needs_you")) return null;
  return {
    id: text(raw.id),
    campaign: text(raw.campaign),
    machine: text(raw.machine),
    session: text(raw.session),
    role: text(raw.role),
    kind,
    tool: text(raw.tool),
    target: text(raw.target),
    target_truncated: raw.target_truncated === true,
    target_redacted: raw.target_redacted === true,
    detail: text(raw.detail),
    detail_truncated: raw.detail_truncated === true,
    detail_redacted: raw.detail_redacted === true,
    questions: Array.isArray(raw.questions) ? raw.questions.map(parseQuestion) : [],
    deadline: text(raw.deadline) || null,
    status: raw.status === "stale" ? "stale" : "pending",
  };
}

/** One page of pending requests, with the server's page count and total. */
export function parseRequestPage(
  body: unknown,
): { items: PendingRequest[]; count: number; total: number } | null {
  const raw = rec(body);
  if (!raw || !Array.isArray(raw.requests) || typeof raw.total !== "number" || !Number.isFinite(raw.total)) {
    return null;
  }
  const requests = raw.requests.map(parseRequest).filter((r): r is PendingRequest => r !== null);
  return {
    items: requests,
    count: typeof raw.count === "number" && Number.isFinite(raw.count) ? raw.count : requests.length,
    total: raw.total,
  };
}

/** Pending requests in the server's order. */
export function parseRequestList(body: unknown): RequestList | null {
  const page = parseRequestPage(body);
  return page ? { total: page.total, requests: page.items } : null;
}

/** What became of it; another's refusal is never shown as the admin's. */
export function outcomeText(outcome: unknown, fallback: string): string {
  return outcome === "refused_with_other" ? "Closed" : fallback;
}

/** Approve only what is on screen in full. */
export function canApprove(request: PendingRequest): boolean {
  return request.tool !== "" && request.target !== "" && !request.target_truncated;
}

export function allowWords(tool: string): string {
  if (tool === "shell") return "Allow this command for the campaign";
  if (tool === "edit") return "Allow any change to these files for the campaign";
  if (tool === "external_directory") return "Allow any command on this path for the campaign";
  return "Allow for the campaign";
}

/** How many other permissions close when this one is refused. */
export function refusedWith(request: PendingRequest, pending: PendingRequest[]): number {
  if (request.status !== "pending") return 0;
  return pending.filter(
    (other) =>
      other.status === "pending" &&
      other.kind === "permission" &&
      other.id !== request.id &&
      other.campaign === request.campaign &&
      other.machine === request.machine &&
      other.session === request.session,
  ).length;
}

/** Any non-blank message as typed; blank means none. */
export function messageOf(message: string): { message?: string } {
  return message.trim() ? { message } : {};
}

export interface AnswerDraft {
  picked: string[];
  typed: string;
}

export const EMPTY_ANSWER: AnswerDraft = { picked: [], typed: "" };

function answerOf(question: Question, draft: AnswerDraft): string[] | null {
  const picked = question.options.map((option) => option.label).filter((label) => draft.picked.includes(label));
  const typed = question.custom && draft.typed.trim() ? draft.typed : "";
  const answer = [...new Set(typed ? [...picked, typed] : picked)];
  return answer.length === 0 || (!question.multiple && answer.length > 1) ? null : answer;
}

/** null until every question has an answer the server takes. */
export function answersOf(questions: Question[], drafts: ReadonlyMap<number, AnswerDraft>): string[][] | null {
  const answers = questions.map((question, i) => answerOf(question, drafts.get(i) ?? EMPTY_ANSWER));
  return answers.length > 0 && answers.every((a): a is string[] => a !== null) ? answers : null;
}

// ------- the cards on screen -------

export interface Card {
  /** Everything a decision is about: a changed request is another card. */
  key: string;
  request: PendingRequest;
  /** No longer pending. */
  gone: boolean;
}

function cardKey({ deadline: _, role: __, status: ___, ...shown }: PendingRequest): string {
  return JSON.stringify(shown);
}

/**
 * A card never moves and is never taken away by a refresh, so a click cannot
 * land on another request: new ones go to the end, ones no longer pending stay.
 */
export function mergeCards(cards: Card[], pending: PendingRequest[]): Card[] {
  const incoming = new Map(pending.map((request) => [cardKey(request), request]));
  const kept = cards.map((card) => {
    const request = incoming.get(card.key);
    incoming.delete(card.key);
    return { key: card.key, request: request ?? card.request, gone: !request };
  });
  return [...kept, ...[...incoming].map(([key, request]) => ({ key, request, gone: false }))];
}
