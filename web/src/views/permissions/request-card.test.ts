import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import type { PendingRequest } from "@/lib/requests";
import { pendingRequest } from "@/lib/test-request";

import { RequestCard, RequestCardView, type RequestCardViewProps } from "./request-card";

const NOW = Date.parse("2026-01-05T10:48:00Z");

const render = (over: Partial<PendingRequest> = {}, closed: string | null = null, others = 0) =>
  renderToStaticMarkup(
    createElement(RequestCard, {
      request: pendingRequest(over),
      now: NOW,
      closed,
      others,
      onDecide: async () => ({ kind: "ok" as const }),
    }),
  );

/** Button text to whether it is disabled. */
const buttons = (html: string) =>
  Object.fromEntries(
    [...html.matchAll(/<button([^>]*)>(.*?)<\/button>/g)].map(([, attrs, label]) => [
      label.replace(/<[^>]*>/g, ""),
      / disabled=""/.test(attrs),
    ]),
  );

describe("a permission", () => {
  test("shows the tool, the target as plain text, the time left and the grant's reach", () => {
    const html = render({ target: "curl 'https://app.example.com/a?b=1&c=<x>'" }, null, 2);

    expect(html).toContain("curl &#x27;https://app.example.com/a?b=1&amp;c=&lt;x&gt;&#x27;");
    expect(html).not.toContain("<a ");
    expect(html).toContain("12 min left");
    expect(buttons(html)).toEqual({
      "Approve once": false,
      "Allow this command for the campaign": false,
      "Refuse +2 others": false,
    });
  });

  test("has no form, so Enter in the message box decides nothing", () => {
    expect(render()).not.toContain("<form");
  });

  test("spells out a character that would hide part of the command", () => {
    const html = render({ target: "rm \u202etxt.exe" });
    expect(html).toContain("U+202E");
    expect(html).not.toContain("\u202e");
  });

  test("spells out a tab in the exact target and keeps newlines", () => {
    const html = render({ target: "printf 'a\tb'\nnext" });
    expect(html).toContain("U+0009");
    expect(html).not.toContain("\t");
    expect(html.match(/aria-hidden="true"/g)).toHaveLength(2);
  });

  test("the card label spells out hidden characters in the machine name", () => {
    const html = render({ machine: "box\u202e-1" });
    expect(html).toContain('aria-label="Request from boxU+202E-1"');
    expect(html).not.toContain("\u202e");
  });

  test("numbers the lines, so a new line cannot pass for a wrap", () => {
    expect(render({ target: "echo a\nrm b" }).match(/aria-hidden="true"/g)).toHaveLength(2);
    expect(render({ target: "echo a" })).not.toContain('aria-hidden="true"');
  });

  test("cannot be approved when the target is cut off, only refused", () => {
    const html = render({ target_truncated: true });
    expect(html).toContain("Cut off, cannot be approved");
    expect(buttons(html)).toEqual({
      "Approve once": true,
      "Allow this command for the campaign": true,
      Refuse: false,
    });
  });

  test("says when the target hides secrets, and still lets the admin approve", () => {
    const html = render({ target_redacted: true });
    expect(html).toContain("Secrets hidden");
    expect(buttons(html)).toMatchObject({ "Approve once": false, "Allow this command for the campaign": false });
  });

  test("says when the detail is not all shown", () => {
    expect(render({ detail: "patch", detail_truncated: true, detail_redacted: true })).toContain("Cut off · Secrets hidden");
  });

  test("says when a wholly hidden detail is empty too", () => {
    const html = render({ detail: "", detail_redacted: true });
    expect(html).toContain("Secrets hidden");
  });

  test("links and markdown in request text stay literal", () => {
    const target = "[x](https://evil.example/export)";
    const html = render({ target, detail: "**bold** _em_" });
    expect(html).toContain("[x](https://evil.example/export)");
    expect(html).toContain("**bold** _em_");
    expect(html).not.toContain("<a ");
    expect(html).not.toContain("<strong>");
    expect(html).not.toContain("<em>");
  });

  test("once closed, says what became of it and takes no more clicks", () => {
    const html = render({}, "Approved once");
    expect(html).toContain("Approved once");
    expect(html).not.toContain("min left");
    expect(Object.values(buttons(html))).toEqual([true, true, true]);
  });

  test("a stale permission is marked stale and has no actions", () => {
    const html = render({ status: "stale" });
    expect(html).toContain("stale");
    expect(html).not.toContain("min left");
    expect(html).not.toContain('aria-label="Message to the agent"');
    expect(buttons(html)).toEqual({});
  });
});

describe("a stale request", () => {
  test("a stale question shows its text and options without answer controls", () => {
    const html = render({
      status: "stale",
      kind: "question",
      questions: [
        {
          header: "Test account",
          question: "Which test account?",
          options: [{ label: "account A", description: "Owns the export." }],
          multiple: false,
          custom: true,
        },
      ],
    });
    expect(html).toContain("stale");
    expect(html).toContain("Which test account?");
    expect(html).toContain("account A");
    expect(html).not.toContain("<input");
    expect(html).not.toContain("<fieldset");
    expect(buttons(html)).toEqual({});
  });

  test("a stale needs-you request shows its detail without actions", () => {
    const html = render({ status: "stale", kind: "needs_you", deadline: null, detail: "Needs a second account." });
    expect(html).toContain("stale");
    expect(html).toContain("Needs a second account.");
    expect(html).not.toContain("<input");
    expect(buttons(html)).toEqual({});
  });
});

const viewProps: RequestCardViewProps = {
  request: pendingRequest(),
  now: NOW,
  closed: null,
  others: 0,
  busy: false,
  error: "",
  message: "",
  drafts: new Map(),
  onMessage: () => {},
  onDraft: () => {},
  onDecide: () => {},
};

const renderView = (over: Partial<typeof viewProps> = {}) =>
  renderToStaticMarkup(createElement(RequestCardView, { ...viewProps, ...over }));

test("a failed decision shows the server's error on that card", () => {
  const html = renderView({ error: "The request was already decided.", closed: "Closed" });
  const article = html.slice(html.indexOf("<article"), html.indexOf("</article>") + 10);
  expect(article).toContain('role="alert"');
  expect(article).toContain("The request was already decided.");
  expect(article).toContain(">Closed</p>");
  expect(Object.values(buttons(html))).toEqual([true, true, true]);
});

test("a refresh keeps the typed message and answer in the card", () => {
  for (const machine of ["__proto__", "constructor", "toString"]) {
    const permission = renderView({ request: pendingRequest({ machine, role: "toString", session: "__proto__" }), message: " Use the test account. " });
    expect(permission).toContain(machine);
    expect(permission).toContain('value=" Use the test account. "');
  }
  const question = renderView({
    request: pendingRequest({
      kind: "question",
      questions: [
        {
          header: "Account",
          question: "Which?",
          options: [{ label: "account A", description: "" }],
          multiple: false,
          custom: true,
        },
      ],
    }),
    drafts: new Map([[0, { picked: [], typed: " account C " }]]),
  });
  expect(question).toContain('value=" account C "');
});

test("a question cannot be answered before something is chosen", () => {
  const html = render({
    kind: "question",
    questions: [
      {
        header: "Test account",
        question: "Which test account?",
        options: [{ label: "account A", description: "Owns the export." }],
        multiple: false,
        custom: true,
      },
    ],
  });

  expect(html).toContain("Owns the export.");
  expect(html).toContain('type="radio"');
  expect(html).toContain('placeholder="Other answer"');
  expect(buttons(html)).toEqual({ Answer: true, Refuse: false });
});

test("a multiple-choice question takes checkboxes and free text only when custom", () => {
  const html = render({
    kind: "question",
    questions: [
      {
        header: "Scope",
        question: "Which pages?",
        options: [
          { label: "exports", description: "Export list." },
          { label: "uploads", description: "" },
        ],
        multiple: true,
        custom: false,
      },
    ],
  });

  expect(html.match(/type="checkbox"/g)).toHaveLength(2);
  expect(html).not.toContain('type="radio"');
  expect(html).not.toContain("Your answer");
  expect(buttons(html)).toEqual({ Answer: true, Refuse: false });
});

test("a request for you has no countdown and warns off secrets in its box", () => {
  const html = render({ kind: "needs_you", deadline: null, detail: "Needs a second account." });

  expect(html).toContain("Needs a second account.");
  expect(html).toContain('placeholder="deadbolt://vault/item/field"');
  expect(html).not.toContain("left</p>");
  expect(buttons(html)).toEqual({ Done: false, Dismiss: false });
});
