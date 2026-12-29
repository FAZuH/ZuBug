import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import type { Machine, ModelRef } from "@/lib/machines";

import { MachineDialogBody, MachineRow, MachinesList, withoutError } from "./machines-view";

const modelA: ModelRef = { providerID: "example-provider", id: "example-model-a" };
const modelB: ModelRef = { providerID: "example-provider", id: "example-model-b", variant: "high" };

const machine: Machine = {
  name: "hunt-box-1",
  healthy: false,
  problems: ["no_check_in", "version", "workspace", "model", "context_watch"],
  last_check_in: "2026-01-05T11:30:05Z",
  zb_version: "9.9.9",
  auto_accept: false,
  excluded: false,
  assignment: { coordinator: true, orchestrator: true },
  warnings: [
    { kind: "woken_without_work", session: "ses_a1", at: "2026-01-05T11:00:00Z" },
    { kind: "gave_up", session: "ses_b2", at: "2026-01-05T11:10:00Z" },
  ],
  subagent_cap: 2,
  work_blocked: null,
  model: modelA,
  current_model: modelA,
  models: [modelA, modelB],
  stop: null,
};

const now = Date.parse("2026-01-05T11:35:05Z");

const bodyProps = {
  now,
  confirming: false,
  busy: false,
  error: "",
  onToggle: () => {},
  onToggleExcluded: () => {},
  onConfirm: () => {},
  onCancel: () => {},
  onModelChange: () => {},
  onResume: () => {},
};

const rowProps = {
  now,
  onOpen: () => {},
};

const modelTrigger = (html: string) =>
  html.match(/<button[^>]*aria-label="Model for hunt-box-1"[^>]*>/)?.[0] ?? "";

const configureButton = (html: string) =>
  html.match(/<button[^>]*aria-label="Configure hunt-box-1"[^>]*>/)?.[0] ?? "";

const resumeButton = (html: string) => {
  const match = html.match(/<button[^>]*>Resume<\/button>/);
  expect(match).not.toBeNull();
  return match![0];
};

const switches = (html: string) =>
  Object.fromEntries(
    [...html.matchAll(/<button([^>]*role="switch"[^>]*)>([\s\S]*?)<\/button>/g)].map((match) => [
      match[1].match(/aria-label="([^"]*)"/)?.[1] ?? "",
      match[0],
    ]),
  );

const switchFor = (html: string, label: string) => (switches(html) as Record<string, string>)[label] ?? "";

describe("MachineRow", () => {
  test("shows every problem badge in the page's words", () => {
    const html = renderToStaticMarkup(createElement(MachineRow, { ...rowProps, machine }));
    expect(html).toContain("not checking in");
    expect(html).toContain("wrong zb version");
    expect(html).toContain("no workspace");
    expect(html).toContain("no model");
    expect(html).toContain("context watch not loaded");
    expect(html).not.toMatch(/lane|expired|lapsed/i);
  });

  test("shows name, check-in, version and assigned work as plain text", () => {
    const html = renderToStaticMarkup(createElement(MachineRow, { ...rowProps, machine }));
    expect(html).toContain("hunt-box-1");
    expect(html).toContain('<time title="2026-01-05T11:30:05Z">5 min ago</time>');
    expect(html).toContain("9.9.9");
    expect(html).toContain("coordinator, foreman");
    expect(html).not.toContain("<a ");
  });

  test("the Configure button names its machine", () => {
    const html = renderToStaticMarkup(createElement(MachineRow, { ...rowProps, machine }));
    expect(configureButton(html)).toContain('aria-label="Configure hunt-box-1"');
    expect(html).toContain(">Configure<");
  });

  test("the card shows warning badges but no model picker, switches, in-use line or Resume", () => {
    const html = renderToStaticMarkup(createElement(MachineRow, { ...rowProps, machine }));
    expect(html).not.toContain('aria-label="Model for hunt-box-1"');
    expect(html).not.toContain('role="switch"');
    expect(html).not.toContain("in use:");
    expect(html).toContain("woken without work");
    expect(html).toContain("gave up");
    expect(html).not.toContain(">Resume<");
  });

  test("the card shows one badge per warning kind and none without warnings", () => {
    const repeated = renderToStaticMarkup(
      createElement(MachineRow, {
        ...rowProps,
        machine: {
          ...machine,
          warnings: [
            { kind: "woken_without_work", session: "ses_a1", at: "2026-01-05T11:00:00Z" },
            { kind: "woken_without_work", session: "ses_a2", at: "2026-01-05T11:05:00Z" },
            { kind: "gave_up", session: "ses_b2", at: "2026-01-05T11:10:00Z" },
          ],
        },
      }),
    );
    expect(repeated.match(/woken without work/g)).toHaveLength(1);
    expect(repeated.match(/gave up/g)).toHaveLength(1);
    const none = renderToStaticMarkup(
      createElement(MachineRow, { ...rowProps, machine: { ...machine, warnings: [] } }),
    );
    expect(none).not.toContain("woken without work");
    expect(none).not.toContain("gave up");
  });

  test("a machine with no subagent cap shows the no subagent cap badge", () => {
    const html = renderToStaticMarkup(
      createElement(MachineRow, {
        ...rowProps,
        machine: { ...machine, healthy: true, problems: [], subagent_cap: null, work_blocked: "no_subagent_cap" },
      }),
    );
    expect(html).toContain("no subagent cap");
    expect(html).toContain("Healthy");
    expect(html).not.toMatch(/lane|expired|lapsed/i);
  });

  test("unhealthy and excluded machines get no extra badge", () => {
    for (const work_blocked of ["unhealthy", "excluded"]) {
      const html = renderToStaticMarkup(
        createElement(MachineRow, { ...rowProps, machine: { ...machine, work_blocked } }),
      );
      expect(html).not.toContain("no subagent cap");
    }
  });

  test("a stopped machine shows only the reason on its card", () => {
    const modelStop = renderToStaticMarkup(
      createElement(MachineRow, {
        ...rowProps,
        machine: {
          ...machine,
          stop: { reason: "model", since: "2026-01-05T11:20:00Z", detail: "switch failed: model unavailable" },
        },
      }),
    );
    expect(modelStop).toContain("model stopped working");
    expect(modelStop).not.toContain("switch failed: model unavailable");
    expect(modelStop).not.toContain(">Resume<");
    expect(modelStop).not.toMatch(/lane|expired|lapsed/i);
    const quotaStop = renderToStaticMarkup(
      createElement(MachineRow, {
        ...rowProps,
        machine: {
          ...machine,
          stop: { reason: "quota", since: "2026-01-05T11:20:00Z", detail: "quota reached" },
        },
      }),
    );
    expect(quotaStop).toContain("provider quota ran out");
    expect(quotaStop).not.toContain("quota reached");
    expect(quotaStop).not.toContain(">Resume<");
    expect(quotaStop).not.toMatch(/lane|expired|lapsed/i);
  });

  test("duplicate problem codes still render one badge each", () => {
    const html = renderToStaticMarkup(
      createElement(MachineRow, { ...rowProps, machine: { ...machine, problems: ["model", "model"] } }),
    );
    expect(html.match(/no model/g)?.length).toBe(2);
  });

  test("the machine name and its labels spell out hidden characters", () => {
    const html = renderToStaticMarkup(
      createElement(MachineRow, { ...rowProps, machine: { ...machine, name: "box\u202e-1" } }),
    );
    expect(html).not.toContain("\u202e");
    expect(html).toContain('aria-label="Configure boxU+202E-1"');
    expect(html).toContain("boxU+202E-1");
  });

  test("the list renders prototype-like machine names", () => {
    const names = ["__proto__", "constructor", "toString"];
    const machines = names.map((name) => ({ ...machine, name }));
    const html = renderToStaticMarkup(
      createElement(MachinesList, {
        machines,
        now,
        onOpen: () => {},
      }),
    );
    for (const name of names) expect(html).toContain(name);
    expect(html).toContain('aria-label="Configure __proto__"');
    expect(html).not.toContain("function");
  });
});

describe("withoutError", () => {
  test("drops only the closed machine's error and keeps the rest", () => {
    const errors = new Map([
      ["hunt-box-1", "Could not change auto accept."],
      ["hunt-box-2", "Could not change excluded."],
    ]);
    const next = withoutError(errors, "hunt-box-1");
    expect(next.has("hunt-box-1")).toBe(false);
    expect(next.get("hunt-box-2")).toBe("Could not change excluded.");
    expect(withoutError(next, "hunt-box-1")).toBe(next);
    expect(withoutError(errors, null)).toBe(errors);
  });
});

describe("MachineDialogBody", () => {
  test("shows the model picker, in-use line, switches and warnings", () => {
    const html = renderToStaticMarkup(
      createElement(MachineDialogBody, {
        ...bodyProps,
        machine: { ...machine, model: modelB, current_model: modelA },
      }),
    );
    expect(modelTrigger(html)).toContain('aria-label="Model for hunt-box-1"');
    expect(html).toContain("in use:");
    expect(html).toContain("example-provider/example-model-a");
    expect(switchFor(html, "Auto accept for hunt-box-1")).not.toBe("");
    expect(switchFor(html, "Excluded for hunt-box-1")).not.toBe("");
    expect(html).toContain("woken without work");
    expect(html).toContain("gave up");
    expect(html).toContain("ses_a1");
    expect(html).toContain("ses_b2");
    expect(html).toContain("35 min ago");
    expect(html).not.toMatch(/lane|expired|lapsed/i);
  });

  test("the auto accept control is a switch with the machine's state", () => {
    const off = renderToStaticMarkup(createElement(MachineDialogBody, { ...bodyProps, machine }));
    const on = renderToStaticMarkup(
      createElement(MachineDialogBody, {
        ...bodyProps,
        machine: { ...machine, auto_accept: true, healthy: true, problems: [] },
      }),
    );
    const autoOff = switchFor(off, "Auto accept for hunt-box-1");
    const autoOn = switchFor(on, "Auto accept for hunt-box-1");
    expect(autoOff).toContain('aria-checked="false"');
    expect(autoOff).toContain("bg-muted");
    expect(autoOff).toContain("translate-x-1");
    expect(autoOff).not.toContain("bg-primary");
    expect(autoOn).toContain('aria-checked="true"');
    expect(autoOn).toContain("bg-primary");
    expect(autoOn).toContain("translate-x-6");
    expect(autoOn).not.toContain("bg-muted");
    expect(switchFor(off, "Excluded for hunt-box-1")).toContain('aria-checked="false"');
    expect(switchFor(on, "Excluded for hunt-box-1")).toContain('aria-checked="false"');
  });

  test("the excluded control is its own switch and sends no confirmation", () => {
    const excluded = renderToStaticMarkup(
      createElement(MachineDialogBody, { ...bodyProps, machine: { ...machine, excluded: true } }),
    );
    const tag = switchFor(excluded, "Excluded for hunt-box-1");
    expect(tag).toContain('aria-checked="true"');
    expect(tag).toContain("bg-primary");
    expect(tag).toContain("translate-x-6");
    expect(switchFor(excluded, "Auto accept for hunt-box-1")).toContain('aria-checked="false"');
    expect(excluded).not.toContain("Allow auto accept for hunt-box-1?");
  });

  test("turning auto accept on shows the inline confirmation", () => {
    const html = renderToStaticMarkup(
      createElement(MachineDialogBody, { ...bodyProps, machine, confirming: true }),
    );
    expect(html).toContain("Allow auto accept for hunt-box-1?");
    expect(html).toContain("Turn on");
    expect(html).toContain("Cancel");
    const on = renderToStaticMarkup(
      createElement(MachineDialogBody, {
        ...bodyProps,
        machine: { ...machine, auto_accept: true },
        confirming: true,
      }),
    );
    expect(on).not.toContain("Allow auto accept for hunt-box-1?");
  });

  test("a busy machine disables both switches, the model picker and Resume and shows its error", () => {
    const stopped = { ...machine, stop: { reason: "model" as const, since: "", detail: "" } };
    const html = renderToStaticMarkup(
      createElement(MachineDialogBody, {
        ...bodyProps,
        machine: stopped,
        busy: true,
        confirming: true,
        error: "Could not change auto accept.",
      }),
    );
    expect(switchFor(html, "Auto accept for hunt-box-1")).toContain(' disabled=""');
    expect(switchFor(html, "Excluded for hunt-box-1")).toContain(' disabled=""');
    expect(modelTrigger(html)).toContain(' disabled=""');
    expect(resumeButton(html)).toContain(' disabled=""');
    expect(html).toContain("Could not change auto accept.");
    const idle = renderToStaticMarkup(createElement(MachineDialogBody, { ...bodyProps, machine: stopped }));
    expect(switchFor(idle, "Auto accept for hunt-box-1")).not.toContain(' disabled=""');
    expect(switchFor(idle, "Excluded for hunt-box-1")).not.toContain(' disabled=""');
    expect(modelTrigger(idle)).not.toContain(' disabled=""');
    expect(resumeButton(idle)).not.toContain(' disabled=""');
  });

  test("the model picker is labelled for the machine and disabled only while saving or with no models and no chosen model", () => {
    const empty = renderToStaticMarkup(
      createElement(MachineDialogBody, { ...bodyProps, machine: { ...machine, model: null, models: [] } }),
    );
    expect(modelTrigger(empty)).toContain('aria-label="Model for hunt-box-1"');
    expect(modelTrigger(empty)).toContain(' disabled=""');
    const chosenOnly = renderToStaticMarkup(
      createElement(MachineDialogBody, { ...bodyProps, machine: { ...machine, models: [] } }),
    );
    expect(modelTrigger(chosenOnly)).not.toContain(' disabled=""');
    const ready = renderToStaticMarkup(createElement(MachineDialogBody, { ...bodyProps, machine }));
    expect(modelTrigger(ready)).not.toContain(' disabled=""');
    const busy = renderToStaticMarkup(
      createElement(MachineDialogBody, { ...bodyProps, machine, busy: true }),
    );
    expect(modelTrigger(busy)).toContain(' disabled=""');
  });

  test("the model in use shows only when it differs from the chosen one", () => {
    const noChosen = renderToStaticMarkup(
      createElement(MachineDialogBody, {
        ...bodyProps,
        machine: { ...machine, model: null, current_model: modelA },
      }),
    );
    expect(noChosen).toContain("in use:");
    expect(noChosen).toContain("example-provider/example-model-a");
    const same = renderToStaticMarkup(
      createElement(MachineDialogBody, {
        ...bodyProps,
        machine: { ...machine, model: modelA, current_model: modelA },
      }),
    );
    expect(same).not.toContain("in use:");
    const differs = renderToStaticMarkup(
      createElement(MachineDialogBody, {
        ...bodyProps,
        machine: { ...machine, model: modelB, current_model: modelA },
      }),
    );
    expect(differs).toContain("in use:");
    expect(differs).toContain("example-provider/example-model-a");
    const none = renderToStaticMarkup(
      createElement(MachineDialogBody, {
        ...bodyProps,
        machine: { ...machine, model: modelA, current_model: null },
      }),
    );
    expect(none).not.toContain("in use:");
  });

  test("a stopped machine shows the reason, full detail and Resume button", () => {
    const modelStop = renderToStaticMarkup(
      createElement(MachineDialogBody, {
        ...bodyProps,
        machine: {
          ...machine,
          stop: { reason: "model", since: "2026-01-05T11:20:00Z", detail: "switch failed: model unavailable" },
        },
      }),
    );
    expect(modelStop).toContain("model stopped working");
    expect(modelStop).toContain("switch failed: model unavailable");
    expect(modelStop).toContain(">Resume<");
    expect(modelStop).not.toContain("line-clamp-2");
    expect(modelStop).not.toMatch(/lane|expired|lapsed/i);
    const quotaStop = renderToStaticMarkup(
      createElement(MachineDialogBody, {
        ...bodyProps,
        machine: {
          ...machine,
          stop: { reason: "quota", since: "2026-01-05T11:20:00Z", detail: "quota reached" },
        },
      }),
    );
    expect(quotaStop).toContain("provider quota ran out");
    expect(quotaStop).toContain("quota reached");
    expect(quotaStop).toContain(">Resume<");
    expect(quotaStop).not.toMatch(/lane|expired|lapsed/i);
  });

  test("a long stop detail is shown in full", () => {
    const detail = "provider error: " + "x".repeat(500);
    const html = renderToStaticMarkup(
      createElement(MachineDialogBody, {
        ...bodyProps,
        machine: { ...machine, stop: { reason: "model", since: "2026-01-05T11:20:00Z", detail } },
      }),
    );
    expect(html).toContain(detail);
    expect(html).not.toContain("line-clamp-2");
  });

  test("model labels spell out hidden characters in the picker, title and in-use line", () => {
    const hostile: ModelRef = { providerID: "example-provider", id: "model\u202e-a\u200b", variant: "hi\u202egh" };
    const label = "example-provider/modelU+202E-aU+200B#hiU+202Egh";
    const textOf = (html: string) => html.replace(/<[^>]*>/g, "");
    const chosen = renderToStaticMarkup(
      createElement(MachineDialogBody, {
        ...bodyProps,
        machine: { ...machine, model: hostile, current_model: hostile, models: [hostile] },
      }),
    );
    expect(chosen).not.toContain("\u202e");
    expect(chosen).not.toContain("\u200b");
    expect(textOf(chosen)).toContain(label);
    expect(modelTrigger(chosen)).toContain('title="' + label + '"');
    const inUse = renderToStaticMarkup(
      createElement(MachineDialogBody, {
        ...bodyProps,
        machine: { ...machine, model: modelA, current_model: hostile, models: [modelA, hostile] },
      }),
    );
    expect(inUse).not.toContain("\u202e");
    expect(inUse).not.toContain("\u200b");
    expect(inUse).toContain("in use:");
    expect(textOf(inUse)).toContain(label);
  });

  test("the machine name and its labels spell out hidden characters", () => {
    const html = renderToStaticMarkup(
      createElement(MachineDialogBody, {
        ...bodyProps,
        machine: { ...machine, name: "box\u202e-1" },
        confirming: true,
      }),
    );
    expect(html).not.toContain("\u202e");
    expect(html).toContain('aria-label="Model for boxU+202E-1"');
    expect(html).toContain('aria-label="Auto accept for boxU+202E-1"');
    expect(html).toContain('aria-label="Excluded for boxU+202E-1"');
    expect(html).toContain("Allow auto accept for boxU+202E-1?");
  });

  test("prototype-like machine names render in the dialog", () => {
    const names = ["__proto__", "constructor", "toString"];
    for (const name of names) {
      const html = renderToStaticMarkup(
        createElement(MachineDialogBody, {
          ...bodyProps,
          machine: {
            ...machine,
            name,
            warnings: [
              { kind: "constructor", session: "__proto__", at: "2026-01-05T11:00:00Z" },
              { kind: "toString", session: "constructor", at: "2026-01-05T11:10:00Z" },
            ],
          },
        }),
      );
      expect(html).toContain('aria-label="Excluded for ' + name + '"');
      expect(html).toContain("constructor");
      expect(html).toContain("toString");
      expect(html).not.toContain("function");
    }
  });
});
