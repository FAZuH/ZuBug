import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import type { Machine } from "@/lib/machines";

import { MachineRow, MachinesList } from "./machines-view";

const machine: Machine = {
  name: "hunt-box-1",
  healthy: false,
  problems: ["no_check_in", "version", "workspace", "model", "context_watch"],
  last_check_in: "2026-01-05T11:30:05Z",
  zb_version: "0.7.0",
  auto_accept: false,
  assignment: { coordinator: true, orchestrator: true },
  warnings: [
    { kind: "woken_without_work", session: "ses_a1", at: "2026-01-05T11:00:00Z" },
    { kind: "gave_up", session: "ses_b2", at: "2026-01-05T11:10:00Z" },
  ],
};

const props = { now: Date.parse("2026-01-05T11:35:05Z"), confirming: false, busy: false, error: "", onToggle: () => {}, onConfirm: () => {}, onCancel: () => {} };

const switchTag = (html: string) => html.match(/<button[^>]*role="switch"[^>]*>/)?.[0] ?? "";

describe("MachineRow", () => {
  test("shows every problem and warning in the page's words", () => {
    const html = renderToStaticMarkup(createElement(MachineRow, { ...props, machine }));
    expect(html).toContain("not checking in");
    expect(html).toContain("wrong zb version");
    expect(html).toContain("no workspace");
    expect(html).toContain("no model");
    expect(html).toContain("context watch not loaded");
    expect(html).toContain("woken without work");
    expect(html).toContain("gave up");
    expect(html).not.toMatch(/lane|expired|lapsed/i);
  });

  test("shows name, check-in, version and assigned work as plain text", () => {
    const html = renderToStaticMarkup(createElement(MachineRow, { ...props, machine }));
    expect(html).toContain("hunt-box-1");
    expect(html).toContain('<time title="2026-01-05T11:30:05Z">5 min ago</time>');
    expect(html).toContain("0.7.0");
    expect(html).toContain("coordinator, orchestrator");
    expect(html).not.toContain("<a ");
  });

  test("the auto accept control is a switch with the machine's state", () => {
    const off = renderToStaticMarkup(createElement(MachineRow, { ...props, machine }));
    const on = renderToStaticMarkup(
      createElement(MachineRow, { ...props, machine: { ...machine, auto_accept: true, healthy: true, problems: [] } }),
    );
    expect(off).toContain('role="switch"');
    expect(off).toContain('aria-checked="false"');
    expect(off).toContain('aria-label="Auto accept for hunt-box-1"');
    expect(off).toContain("bg-muted");
    expect(off).toContain("translate-x-1");
    expect(off).not.toContain("bg-primary");
    expect(on).toContain('aria-checked="true"');
    expect(on).toContain("bg-primary");
    expect(on).toContain("translate-x-6");
    expect(on).not.toContain("bg-muted");
    expect(on).toContain("Healthy");
  });

  test("turning auto accept on shows the inline confirmation", () => {
    const html = renderToStaticMarkup(createElement(MachineRow, { ...props, machine, confirming: true }));
    expect(html).toContain("Allow auto accept for hunt-box-1?");
    expect(html).toContain("Turn on");
    expect(html).toContain("Cancel");
    const on = renderToStaticMarkup(
      createElement(MachineRow, { ...props, machine: { ...machine, auto_accept: true }, confirming: true }),
    );
    expect(on).not.toContain("Allow auto accept for hunt-box-1?");
  });

  test("a busy machine disables the switch and shows its error", () => {
    const html = renderToStaticMarkup(
      createElement(MachineRow, { ...props, machine, busy: true, confirming: true, error: "Could not change auto accept." }),
    );
    expect(switchTag(html)).toContain(' disabled=""');
    expect(html).toContain("Could not change auto accept.");
    expect(switchTag(renderToStaticMarkup(createElement(MachineRow, { ...props, machine })))).not.toContain(' disabled=""');
  });

  test("the machine name and its labels spell out hidden characters", () => {
    const html = renderToStaticMarkup(
      createElement(MachineRow, { ...props, machine: { ...machine, name: "box\u202e-1" }, confirming: true }),
    );
    expect(html).not.toContain("\u202e");
    expect(html).toContain('aria-label="boxU+202E-1"');
    expect(html).toContain('aria-label="Auto accept for boxU+202E-1"');
    expect(html).toContain("Allow auto accept for boxU+202E-1?");
    expect(html).toContain("boxU+202E-1");
  });

  test("the list renders prototype-like machine names and problem codes", () => {
    const names = ["__proto__", "constructor", "toString"];
    const machines = names.map((name) => ({
      ...machine,
      name,
      problems: ["constructor", "__proto__"],
      warnings: [{ kind: "toString", session: "__proto__", at: "2026-01-05T11:00:00Z" }],
    }));
    const html = renderToStaticMarkup(
      createElement(MachinesList, {
        machines,
        now: props.now,
        confirming: "__proto__",
        busy: new Set(["constructor"]),
        errors: new Map([["toString", "Could not change auto accept."]]),
        onToggle: () => {},
        onConfirm: () => {},
        onCancel: () => {},
      }),
    );
    for (const name of names) expect(html).toContain(name);
    expect(html).toContain("Allow auto accept for __proto__?");
    expect(html).toContain("Could not change auto accept.");
    expect(html).toContain("constructor");
    expect(html).toContain("toString");
    expect(html).not.toContain("function");
  });
});
