import { describe, expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";

import {
  askBlocksNewQuestion,
  askStatus,
  askText,
  isAutomaticReply,
  parseAsks,
  parseAskTask,
  parseAskText,
  parseThread,
  type Ask,
} from "./ask";
import type { ReviewFile } from "./review";
import {
  applySuggestedEdits,
  acceptSuggestion,
  editStatus,
  fileChanged,
  fitOf,
  parseSuggestion,
} from "./suggest";

interface FixtureMessage {
  id: string;
  text: string;
  labels: Record<string, string>;
  createdAt: string;
  deleted: boolean;
  by: { actor: string; profile: string | null };
  task: { state: string; result: string | null; reason: string | null };
}

interface FixtureAsk {
  role: string;
  create: { status: number; body: { task: FixtureMessage } };
  thread: { status: number; body: { message: FixtureMessage; replies: FixtureMessage[] } };
}

interface Fixture {
  version: number;
  finding: {
    ref: string;
    platform: string;
    handle: string;
    slug: string;
    sha: string;
    asset: string;
    title: string;
    files: Record<string, string>;
  };
  asks: FixtureAsk[];
  session: { tools: string[]; toolCalls: unknown[]; assistantTexts: string[] };
}

const FIXTURE_PATH = join(import.meta.dir, "../../../testdata/ask-ai/exchange.json");
const fixture = JSON.parse(readFileSync(FIXTURE_PATH, "utf8")) as Fixture;
const { finding } = fixture;
const FORM = finding.files["FORM.md"]!;
const NOTES = finding.files["NOTES.md"]!;

function askFor(role: string): FixtureAsk {
  const ask = fixture.asks.find((one) => one.role === role);
  if (!ask) throw new Error("fixture has no " + role + " ask");
  return ask;
}

function filesOf(content: Record<string, string>): ReviewFile[] {
  return Object.entries(content).map(([path, text]) => ({
    path,
    size: Buffer.byteLength(text),
    kind: "text",
    write: true,
    target: null,
    outside: false,
  }));
}

function parsedAsk(role: string, turn: "create" | "thread"): Ask {
  const ask = askFor(role);
  const card = turn === "create" ? ask.create.body.task : ask.thread.body;
  const parsed = parseAskTask(turn === "create" ? { message: card } : card, finding.ref);
  if (!parsed) throw new Error("unparsed " + role + " ask from " + turn);
  return parsed;
}

describe("recorded Ask AI exchange", () => {
  test("parses the operator asks from the real board responses and ignores the agent look-alike", () => {
    const tasks = fixture.asks.map((ask) => ask.thread.body);
    const asks = parseAsks({ tasks }, finding.ref);

    expect(asks.map((ask) => ask.id)).toEqual(["101", "105"]);
    expect(parseAskTask(askFor("lookalike").thread.body, finding.ref)).toBeNull();
    expect(parseAskTask(askFor("lookalike").create.body.task, finding.ref)).toBeNull();

    const question = sec(asks, "101");
    expect(question).toMatchObject({
      ref: finding.ref,
      question:
        "What host does the saved NOTES.md list for this finding, and what does the FORM.md summary claim?",
      state: "completed",
      claimedBy: "",
      labels: { kind: "review-ask", hunt: "review", finding: finding.ref, "board.task": "completed" },
    });
    expect(question.meta).toEqual({
      v: 1,
      finding: finding.ref,
      path: "FORM.md",
      sha: finding.sha,
      edit: false,
    });
    expect(question.createdAt).toBe("2026-01-01T00:00:00.000Z");

    const edit = sec(asks, "105");
    expect(edit.meta).toEqual({
      v: 1,
      finding: finding.ref,
      path: "FORM.md",
      sha: finding.sha,
      edit: true,
      follows: "101",
    });
    expect(edit.question).toBe(
      "Suggest an edit to the Summary section of FORM.md so it names the preview route from NOTES.md and the missing ownership check, in one short sentence.",
    );
  });

  test("the recorded ask text round-trips through the web parser and builder", () => {
    for (const role of ["question", "edit"]) {
      const ask = askFor(role);
      const body = ask.create.body.task.text;
      const parsed = parseAskText(body);
      expect(parsed).not.toBeNull();
      expect(parsed!.meta).toEqual(parsedAsk(role, "thread").meta);
      expect(
        askText({
          finding: { platform: finding.platform, handle: finding.handle, slug: finding.slug },
          question: parsed!.question,
          path: parsed!.meta.path,
          sha: parsed!.meta.sha,
          edit: parsed!.meta.edit,
          follows: parsed!.meta.follows,
        }),
      ).toBe(body);
    }
  });

  test("status moves from waiting at creation to done at the recorded thread", () => {
    for (const role of ["question", "edit"]) {
      const created = parsedAsk(role, "create");
      expect(created.state).toBe("ready");
      expect(askStatus(created)).toEqual({ kind: "waiting", text: "Waiting" });
      expect(askBlocksNewQuestion(created)).toBe(true);

      const answered = parsedAsk(role, "thread");
      expect(answered.state).toBe("completed");
      expect(askStatus(answered)).toEqual({ kind: "done", text: "" });
      expect(askBlocksNewQuestion(answered)).toBe(false);
    }
  });

  test("the question thread keeps the assistant answer and hides the automatic Done reply", () => {
    const ask = askFor("question");
    const raw = ask.thread.body.replies;
    expect(raw.map((reply) => reply.id)).toEqual(["102", "103"]);
    expect(isAutomaticReply(raw[0]!.text)).toBe(false);
    expect(isAutomaticReply(raw[1]!.text)).toBe(true);

    const replies = parseThread(ask.thread.body);
    expect(replies).toHaveLength(1);
    expect(replies[0]).toMatchObject({
      id: "102",
      actor: "zubug:user:hunt+review-assistant-00000001",
      author: "review-assistant-00000001",
      createdAt: "2026-01-01T00:00:02.000Z",
    });
    expect(replies[0]!.text).toContain("Host in NOTES.md:** `app.example.test`");
    expect(replies[0]!.text).not.toContain("```zb-suggest");
  });

  test("the edit reply's real suggestion parses, fits FORM.md and applies to the expected text", () => {
    const edit = parsedAsk("edit", "thread");
    const replies = parseThread(askFor("edit").thread.body);
    expect(replies).toHaveLength(1);
    const reply = replies[0]!;
    expect(reply.id).toBe("106");
    expect(reply.author).toBe("review-assistant-00000001");

    expect(createHash("sha256").update(FORM).digest("hex")).toBe(finding.sha);
    expect(fileChanged(edit.meta.sha, finding.sha)).toBe(false);
    expect(edit.meta.edit).toBe(true);
    expect(edit.meta.path).toBe("FORM.md");
    expect(reply.text).toContain("```zb-suggest");

    const parsed = parseSuggestion(reply.text);
    expect(parsed).toEqual({
      path: "FORM.md",
      edits: [
        {
          old: "The saved form says a card preview can show another user's note.",
          new: "The `/cards/preview?card=<id>` route lacks an ownership check, so a card preview can show another user's note.",
          why: "Names the preview route from NOTES.md and the missing ownership check in one short sentence.",
        },
      ],
    });

    const accepted = acceptSuggestion(reply.text, edit, reply.author, filesOf(finding.files));
    expect(accepted).not.toBeNull();
    expect(accepted!.path).toBe("FORM.md");
    expect(accepted!.edits).toEqual(parsed!.edits);
    expect(accepted!.prose).toContain("Read the saved FORM.md (sha 76ea3f51");
    expect(accepted!.prose).toContain("Nothing was saved on my side; accept or reject the change on the review page.");
    expect(accepted!.prose).not.toContain("```zb-suggest");

    const suggestion = parsed!.edits[0]!;
    expect(fitOf(FORM, suggestion.old)).toBe("fits");
    expect(fitOf(NOTES, suggestion.old)).toBe("missing");
    expect(editStatus(FORM, suggestion)).toMatchObject({
      fit: "fits",
      unsafe: false,
      canAccept: true,
      whyText: suggestion.why,
    });

    const result = applySuggestedEdits(FORM, parsed!.edits);
    expect(result).toEqual({ ok: true, text: FORM.replace(suggestion.old, suggestion.new) });
    if (result.ok) {
      expect(result.text).toContain(
        "## Summary\n\nThe `/cards/preview?card=<id>` route lacks an ownership check, so a card preview can show another user's note.\n\n## Description",
      );
      expect(result.text).not.toContain(suggestion.old);
      expect(result.text).toContain("## Suggested fix");
    }
  });
});

function sec(asks: Ask[], id: string): Ask {
  const ask = asks.find((one) => one.id === id);
  if (!ask) throw new Error("missing ask " + id);
  return ask;
}
