// Asking the review assistant about a finding: the board task text, the thread
// replies and what the Ask panel shows. Board metadata is read from the
// operator's message, not from labels any agent can change.
import { notifyUnauthenticated, type AnyObj, type BoardReply } from "./api";
import type { FindingRef } from "./review";

export const ASK_CHANNEL = "hunts/review";
export const ASK_KIND = "review-ask";
export const ASK_HUNT = "review";
export const OPERATOR_ACTOR = "zubug:user:hunt";
export const ASSISTANT_PREFIX = "review-assistant-";
export const MAX_QUESTION = 4000;
export const ASK_POLL_MS = 5000;

export const NO_BOARD_TEXT = "Asking needs a server with a board.";
export const NO_ASSISTANT_TEXT = "No assistant is online. Your question will wait.";
export const ASSISTANT_PAUSED_TEXT = "The assistant is paused.";
export const ASSISTANT_ONLINE_TEXT = "The assistant is online.";
export const STOPPED_TEXT = "The assistant stopped before answering.";
export const SAVED_VERSION_TEXT = "The assistant reads the saved version.";
export const WAITING_TEXT = "Waiting";
export const ANSWERING_TEXT = "Being answered";

export interface AskMeta {
  v: 1;
  finding: string;
  path?: string;
  sha?: string;
  edit: boolean;
  follows?: string;
}

export interface ParsedAskText {
  meta: AskMeta;
  question: string;
}

export interface AskDraft {
  finding: FindingRef;
  question: string;
  path?: string | null;
  sha?: string | null;
  edit?: boolean;
  follows?: string | null;
}

export interface Ask {
  /** The board task id. */
  id: string;
  ref: string;
  meta: AskMeta;
  question: string;
  state: string;
  claimedBy: string;
  reason: string;
  createdAt: string;
  labels: Record<string, string>;
}

export interface AskReply {
  id: string;
  actor: string;
  author: string;
  text: string;
  createdAt: string;
}

export interface AskThread {
  ask: Ask | null;
  replies: AskReply[];
}

export type AskStatus =
  | { kind: "waiting"; text: string }
  | { kind: "answering"; text: string }
  | { kind: "stopped"; text: string }
  | { kind: "failed"; text: string }
  | { kind: "done"; text: string }
  | { kind: "canceled"; text: string }
  | { kind: "other"; text: string };

export type AssistantPresence = "online" | "paused" | "none";
export type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;
export type AskGet = (path: string, signal: AbortSignal) => Promise<BoardReply | null>;

export interface AskResult {
  ok: boolean;
  status: number;
  error: string;
}

export interface CreateAskResult extends AskResult {
  taskId: string;
}

function obj(v: unknown): AnyObj | null {
  return v !== null && typeof v === "object" && !Array.isArray(v) ? (v as AnyObj) : null;
}

function str(v: unknown): string {
  return typeof v === "string" ? v : "";
}

function idOf(v: unknown): string {
  return typeof v === "string" ? v : typeof v === "number" && Number.isFinite(v) ? String(v) : "";
}

export function findingRef(f: FindingRef): string {
  return f.platform + "/" + f.handle + "/" + f.slug;
}

export function newAskId(now: number = Date.now(), rand: number = Math.random()): string {
  return "ask-" + now + "-" + Math.floor(rand * 0x100000000).toString(36);
}

const SHA = /^[0-9a-f]{64}$/i;

export function askMeta(draft: AskDraft): AskMeta {
  const meta = { v: 1 as const, finding: findingRef(draft.finding) } as AskMeta;
  if (draft.path && draft.sha && SHA.test(draft.sha)) {
    meta.path = draft.path;
    meta.sha = draft.sha;
  }
  meta.edit = draft.edit === true;
  if (draft.follows) meta.follows = draft.follows;
  return meta;
}

export function askText(draft: AskDraft): string {
  const ref = findingRef(draft.finding);
  const question = draft.question.trim().slice(0, MAX_QUESTION);
  const meta = JSON.stringify(askMeta(draft));
  return "Question about " + ref + "\n\n```zb-ask\n" + meta + "\n```\n\n" + question;
}

export function askTaskBody(
  draft: AskDraft,
  options: { id?: string; now?: number; rand?: number } = {},
): AnyObj {
  const ref = findingRef(draft.finding);
  return {
    channel: ASK_CHANNEL,
    id: options.id ?? newAskId(options.now, options.rand),
    labels: { kind: ASK_KIND, hunt: ASK_HUNT, finding: ref },
    text: askText(draft),
  };
}

const ASK_TEXT = /^Question about ([^\r\n]+)\r?\n\r?\n```zb-ask\r?\n([\s\S]*?)\r?\n```(?:\r?\n\r?\n([\s\S]*))?$/;

export function parseAskText(raw: string): ParsedAskText | null {
  const match = ASK_TEXT.exec(raw);
  if (!match) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(match[2]);
  } catch {
    return null;
  }
  const data = obj(parsed);
  if (!data || data.v !== 1 || typeof data.finding !== "string" || !data.finding.trim() || typeof data.edit !== "boolean") {
    return null;
  }
  const meta: AskMeta = { v: 1, finding: data.finding, edit: data.edit };
  if (typeof data.path === "string" && data.path && typeof data.sha === "string" && SHA.test(data.sha)) {
    meta.path = data.path;
    meta.sha = data.sha;
  }
  if (typeof data.follows === "string" && data.follows) meta.follows = data.follows;
  return { meta, question: (match[3] ?? "").trim().slice(0, MAX_QUESTION) };
}

function labelsOf(v: unknown): Record<string, string> {
  const out: Record<string, string> = {};
  const raw = obj(v);
  if (!raw) return out;
  for (const [key, value] of Object.entries(raw)) {
    if (typeof value === "string") out[key] = value;
  }
  return out;
}

export function parseAskTask(raw: unknown, ref: string): Ask | null {
  const card = obj(raw);
  const message = obj(card?.message);
  if (!message || message.deleted === true) return null;
  if (obj(message.by)?.actor !== OPERATOR_ACTOR) return null;
  const parsed = parseAskText(str(message.text));
  if (!parsed || parsed.meta.finding !== ref) return null;
  const task = obj(message.task);
  const id = idOf(message.id);
  if (!task || !id) return null;
  return {
    id,
    ref: parsed.meta.finding,
    meta: parsed.meta,
    question: parsed.question,
    state: str(task.state),
    claimedBy: labelsOf(message.labels)["claimed-by"] ?? "",
    reason: str(task.reason),
    createdAt: str(message.createdAt),
    labels: labelsOf(message.labels),
  };
}

function askOrder(a: Ask, b: Ask): number {
  const timeA = Date.parse(a.createdAt);
  const timeB = Date.parse(b.createdAt);
  const ta = Number.isFinite(timeA) ? timeA : 0;
  const tb = Number.isFinite(timeB) ? timeB : 0;
  if (ta !== tb) return ta - tb;
  const na = Number(a.id);
  const nb = Number(b.id);
  if (Number.isFinite(na) && Number.isFinite(nb) && na !== nb) return na - nb;
  return a.id.localeCompare(b.id);
}

export function parseAsks(body: unknown, ref: string): Ask[] {
  const tasks = obj(body)?.tasks;
  if (!Array.isArray(tasks)) throw new Error("unexpected answer from the board: no tasks list");
  return tasks
    .flatMap((raw) => {
      const ask = parseAskTask(raw, ref);
      return ask ? [ask] : [];
    })
    .sort(askOrder);
}

export function shownAsk(asks: Ask[]): Ask | null {
  const visible = asks.filter((ask) => ask.state !== "canceled");
  return visible.length ? visible[visible.length - 1] : null;
}

export function previousAskId(asks: Ask[]): string | undefined {
  return shownAsk(asks)?.id;
}

export function askStatus(ask: Ask): AskStatus {
  if (ask.state === "ready") {
    return ask.claimedBy
      ? { kind: "stopped", text: STOPPED_TEXT }
      : { kind: "waiting", text: WAITING_TEXT };
  }
  if (ask.state === "claimed") return { kind: "answering", text: ANSWERING_TEXT };
  if (ask.state === "failed") return { kind: "failed", text: ask.reason };
  if (ask.state === "completed") return { kind: "done", text: "" };
  if (ask.state === "canceled") return { kind: "canceled", text: "" };
  return { kind: "other", text: ask.state };
}

/** Waiting or being answered: one question at a time, so the form takes no new one. */
export function askBlocksNewQuestion(ask: Ask | null): boolean {
  if (!ask) return false;
  if (ask.state === "claimed") return true;
  return ask.state === "ready" && !ask.claimedBy;
}

export function needsPoll(ask: Ask | null, visible: boolean): boolean {
  return visible && !!ask && (ask.state === "ready" || ask.state === "claimed");
}

export function isAutomaticReply(text: string): boolean {
  const plain = text.replace(/^(?:\s*@\[[^\]]+\])+\s*/, "").trimStart();
  return /^(?:Done|Failed)\.(?:\s|$)/.test(plain);
}

export function authorName(actor: string): string {
  if (!actor) return "";
  if (actor === OPERATOR_ACTOR) return "you";
  const prefix = OPERATOR_ACTOR + "+";
  return actor.startsWith(prefix) ? actor.slice(prefix.length) : actor;
}

export function parseThread(body: unknown): AskReply[] {
  const replies = obj(body)?.replies;
  if (!Array.isArray(replies)) return [];
  return replies.flatMap((raw) => {
    const message = obj(raw);
    if (!message || message.deleted === true) return [];
    const text = str(message.text);
    if (!text || isAutomaticReply(text)) return [];
    const actor = str(obj(message.by)?.actor);
    return [
      {
        id: idOf(message.id),
        actor,
        author: authorName(actor),
        text,
        createdAt: str(message.createdAt),
      },
    ];
  });
}

export function assistantPresence(agents: unknown): AssistantPresence {
  const rows = Array.isArray(agents) ? agents : obj(agents)?.agents;
  if (!Array.isArray(rows)) return "none";
  const online = rows.flatMap((raw) => {
    const row = obj(raw);
    const name = str(row?.agent);
    return row && name.startsWith(ASSISTANT_PREFIX) && str(row.state) !== "offline" ? [row] : [];
  });
  if (online.length === 0) return "none";
  return online.every((row) => str(row.state) === "paused") ? "paused" : "online";
}

export function askListPath(ref: string): string {
  return (
    "/board/api/tasks?" +
    new URLSearchParams([
      ["channel", ASK_CHANNEL],
      ["state", "all"],
      ["latest", "true"],
      ["label", "kind=" + ASK_KIND],
      ["label", "finding=" + ref],
    ]).toString()
  );
}

export function askThreadPath(id: string): string {
  return "/board/api/messages/" + encodeURIComponent(id) + "?limit=50";
}

export function askCancelPath(id: string): string {
  return "/board/api/tasks/" + encodeURIComponent(id) + "/cancel";
}

function errorText(data: AnyObj): string {
  const error = data.error;
  if (typeof error === "string") return error;
  const detail = obj(error);
  return str(detail?.message) || str(detail?.code) || "";
}

async function readJson(response: Response): Promise<AnyObj> {
  try {
    return (await response.json()) as AnyObj;
  } catch {
    return {};
  }
}

export async function createAsk(fetchImpl: FetchLike, body: AnyObj): Promise<CreateAskResult> {
  try {
    const response = await fetchImpl("/board/api/tasks", {
      method: "POST",
      credentials: "same-origin",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
    if (response.status === 401) notifyUnauthenticated();
    const data = await readJson(response);
    const taskId = idOf(obj(data.task)?.id);
    return {
      ok: response.ok,
      status: response.status,
      error: response.ok ? "" : errorText(data) || "Request failed (" + response.status + ")",
      taskId: response.ok ? taskId : "",
    };
  } catch {
    return { ok: false, status: 0, error: "Couldn't reach the server.", taskId: "" };
  }
}

export async function cancelAsk(fetchImpl: FetchLike, id: string, reason: string): Promise<AskResult> {
  try {
    const response = await fetchImpl(askCancelPath(id), {
      method: "POST",
      credentials: "same-origin",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ reason }),
    });
    if (response.status === 401) notifyUnauthenticated();
    const data = await readJson(response);
    return {
      ok: response.ok,
      status: response.status,
      error: response.ok ? "" : errorText(data) || "Request failed (" + response.status + ")",
    };
  } catch {
    return { ok: false, status: 0, error: "Couldn't reach the server." };
  }
}

export interface ReplaceAskResult {
  ok: boolean;
  status: number;
  error: string;
  taskId: string;
  canceled: boolean;
}

/** Ask again: create the new ask first, then cancel the old open one. */
export async function replaceAsk(
  fetchImpl: FetchLike,
  old: Pick<Ask, "id" | "state">,
  body: AnyObj,
): Promise<ReplaceAskResult> {
  const created = await createAsk(fetchImpl, body);
  if (!created.ok) {
    return {
      ok: false,
      status: created.status,
      error: created.error || "Couldn't ask the question again.",
      taskId: "",
      canceled: false,
    };
  }
  if (!created.taskId) {
    return { ok: false, status: created.status, error: "The board did not return the new question.", taskId: "", canceled: false };
  }
  if (old.state === "ready" || old.state === "claimed") {
    const canceled = await cancelAsk(fetchImpl, old.id, "Ask again");
    if (!canceled.ok) {
      return {
        ok: true,
        status: canceled.status,
        error: canceled.error || "Couldn't cancel the old question.",
        taskId: created.taskId,
        canceled: false,
      };
    }
    return { ok: true, status: created.status, error: "", taskId: created.taskId, canceled: true };
  }
  return { ok: true, status: created.status, error: "", taskId: created.taskId, canceled: false };
}

export async function readAsks(get: AskGet, ref: string, signal: AbortSignal): Promise<Ask[] | null> {
  const reply = await get(askListPath(ref), signal);
  if (!reply) return null;
  return parseAsks(reply.body, ref);
}

export async function readAskThread(get: AskGet, ask: Ask, signal: AbortSignal): Promise<AskThread | null> {
  const reply = await get(askThreadPath(ask.id), signal);
  if (!reply) return null;
  const updated = parseAskTask(reply.body, ask.ref);
  return { ask: updated ?? ask, replies: parseThread(reply.body) };
}
