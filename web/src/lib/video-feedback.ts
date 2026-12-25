// The user's comments on the video and the feedback brief saved from them.
export interface VideoComment {
  /** Whole seconds into the video. */
  at: number;
  /** One line of text. */
  text: string;
}

export const BRIEF_HEADING = "# Video feedback";
export const BRIEF_DIR = ".scratch/video/feedback/";
export const MAX_BRIEF_ROUND = 99;

/** m:ss, with the minutes not padded. */
export function formatStamp(seconds: number): string {
  const whole = Number.isFinite(seconds) && seconds > 0 ? Math.floor(seconds) : 0;
  const minutes = Math.floor(whole / 60);
  return `${minutes}:${String(whole % 60).padStart(2, "0")}`;
}

/** A brief entry and a list item are one line each. */
export function oneLine(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

export function newComment(at: number, text: string): VideoComment | null {
  const clean = oneLine(text);
  if (!clean) return null;
  const whole = Number.isFinite(at) ? Math.max(0, Math.floor(at)) : 0;
  return { at: whole, text: clean };
}

export function briefPath(round: number): string {
  if (!Number.isInteger(round) || round < 1 || round > MAX_BRIEF_ROUND) {
    throw new RangeError(`a feedback brief round is 01 to ${MAX_BRIEF_ROUND}`);
  }
  return `${BRIEF_DIR}${String(round).padStart(2, "0")}.md`;
}

/** Video-time order; comments at the same second keep their insertion order. */
export function byTime(comments: VideoComment[]): VideoComment[] {
  return [...comments].sort((a, b) => a.at - b.at);
}

export function briefText(comments: VideoComment[]): string {
  const lines = byTime(comments).map((comment) => `- ${formatStamp(comment.at)} — ${oneLine(comment.text)}`);
  return `${BRIEF_HEADING}\n\n${lines.join("\n")}\n`;
}

export function encodeComments(comments: VideoComment[]): string {
  return JSON.stringify(byTime(comments));
}

export function parseComments(raw: string | null | undefined): VideoComment[] {
  if (!raw) return [];
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [];
  }
  if (!Array.isArray(parsed)) return [];
  const comments: VideoComment[] = [];
  for (const entry of parsed) {
    if (!entry || typeof entry !== "object") continue;
    const { at, text } = entry as { at?: unknown; text?: unknown };
    if (typeof at !== "number" || !Number.isFinite(at) || at < 0) continue;
    if (typeof text !== "string") continue;
    const clean = oneLine(text);
    if (clean) comments.push({ at: Math.floor(at), text: clean });
  }
  return byTime(comments);
}
