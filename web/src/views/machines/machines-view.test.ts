import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import type { Machine } from "@/lib/machines";

import { MachineRow } from "./machines-view";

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
    expect(on).toContain('aria-checked="true"');
    expect(on).toContain("Healthy");
  });

  test("turning auto accept on shows the inline confirmation", () => {
    const html = renderToStaticMarkup(createElement(MachineRow, { ...props, machine, confirming: true }));
    expect(html).toContain("Allow auto accept for hunt-box-1?");
    expect(html).toContain("Turn on");
    expect(html).toContain("Cancel");
  });

  test("a busy machine disables the switch and shows its error", () => {
    const html = renderToStaticMarkup(
      createElement(MachineRow, { ...props, machine, busy: true, confirming: true, error: "Could not change auto accept." }),
    );
    expect(html).toContain("disabled");
    expect(html).toContain("Could not change auto accept.");
  });
});
