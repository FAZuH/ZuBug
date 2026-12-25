import { describe, expect, test } from "bun:test";

import { workFromBoard } from "./work";

const NOW = Date.parse("2026-12-25T12:00:00Z");
const OPERATOR = "zubug:user:hunt";

function entry(id: string, kind: string, state = "ready") {
  return {
    message: {
      id,
      channel: "hunts/review",
      text: kind === "review-ask" ? "Question about example/example-program/app-example-test" : "Record the steps",
      createdAt: "2026-12-25T11:00:00.000Z",
      labels: { hunt: "review", program: "example/example-program", kind },
      task: { state, by: OPERATOR, needs: [], epoch: 0, claim: null, blocked: null, result: null, reason: null },
    },
    replies: 0,
    last: null,
  };
}

describe("review asks in workFromBoard", () => {
  test("hides kind=review-ask from the work list and timelines", () => {
    const items = workFromBoard({ tasks: [entry("1", "poc-video"), entry("2", "review-ask")], events: [] }, NOW);

    expect(items.map((i) => i.kind)).toEqual(["poc-video"]);
    expect(items.map((i) => i.id)).toEqual(["#1"]);
  });

  test("a claimed review ask is hidden too", () => {
    const claimed = entry("3", "review-ask", "claimed");
    (claimed.message.task as { claim: unknown }).claim = {
      actor: OPERATOR + "+review-assistant-one",
      until: "2026-12-25T12:30:00.000Z",
    };

    expect(workFromBoard({ tasks: [claimed], events: [] }, NOW)).toEqual([]);
  });
});
