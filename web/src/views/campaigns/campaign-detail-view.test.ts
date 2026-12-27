import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import type { Campaign, CampaignFormDraft } from "@/lib/campaigns";

import { CampaignFields } from "./campaign-form";
import { editsAfterSave, editorDraft, editorSaveInput } from "./campaign-detail-view";

const campaign = (over: Partial<Campaign> = {}): Campaign => ({
  id: "c-3",
  status: "running",
  programs: ["example-platform/example-program"],
  instruction: "Server instruction.",
  targets: ["old.example.com"],
  coordinator_machine: "hunt-box-1",
  permission_timeout_minutes: 30,
  created_at: "2026-01-05T09:50:00Z",
  started_at: "2026-01-05T10:00:00Z",
  ended_at: null,
  ...over,
});

const emptyOptions = { programs: null, machines: [], error: null };

describe("CampaignEditor", () => {
  test("a refresh keeps typed fields and takes the rest from the server", () => {
    const edits: Partial<CampaignFormDraft> = { instruction: "Typed instruction." };
    const refreshed = campaign({
      instruction: "Server instruction.",
      targets: ["new.example.com"],
      permission_timeout_minutes: 45,
      coordinator_machine: "hunt-box-2",
    });
    const draft = editorDraft(refreshed, edits);
    expect(draft).toEqual({
      programs: ["example-platform/example-program"],
      instruction: "Typed instruction.",
      targets: "new.example.com",
      coordinator: "hunt-box-2",
      permissionTimeout: "45",
    });

    const html = renderToStaticMarkup(
      createElement(CampaignFields, {
        draft,
        onChange: () => {},
        errors: {},
        busy: false,
        canChangeFields: true,
        canChangeAssignment: false,
        options: emptyOptions,
      }),
    );
    expect(html).toContain("Typed instruction.");
    expect(html).toContain("new.example.com");
    expect(html).toContain('value="45"');
    expect(html).toContain("hunt-box-2");
  });

  test("a running campaign keeps its server programs and coordinator", () => {
    const refreshed = campaign({
      programs: ["server/program"],
      coordinator_machine: "server-box",
    });
    const draft = editorDraft(refreshed, {
      programs: ["typed/program"],
      coordinator: "typed-box",
      targets: "typed.example.com",
    });
    expect(draft.programs).toEqual(["server/program"]);
    expect(draft.coordinator).toBe("server-box");
    expect(draft.targets).toBe("typed.example.com");
  });

  test("a prepared campaign keeps edited programs and coordinator", () => {
    const prepared = campaign({
      status: "prepared",
      programs: ["server/program"],
      coordinator_machine: "server-box",
    });
    const draft = editorDraft(prepared, { programs: ["typed/program"], coordinator: "typed-box" });
    expect(draft.programs).toEqual(["typed/program"]);
    expect(draft.coordinator).toBe("typed-box");
  });

  test("save sends the fields the state allows", () => {
    const draft: CampaignFormDraft = {
      programs: ["example-platform/other"],
      instruction: "Typed instruction.",
      targets: "new.example.com\napi.example.com",
      coordinator: "hunt-box-2",
      permissionTimeout: "45",
    };
    expect(editorSaveInput(campaign(), draft)).toEqual({
      value: {
        instruction: "Typed instruction.",
        targets: ["new.example.com", "api.example.com"],
        permission_timeout_minutes: 45,
      },
      errors: {},
    });
    expect(editorSaveInput(campaign({ status: "prepared" }), draft)).toEqual({
      value: {
        programs: ["example-platform/other"],
        coordinator_machine: "hunt-box-2",
        instruction: "Typed instruction.",
        targets: ["new.example.com", "api.example.com"],
        permission_timeout_minutes: 45,
      },
      errors: {},
    });
    expect(editorSaveInput(campaign(), { ...draft, permissionTimeout: "0" }).value).toBeNull();
  });

  test("edits survive a failed save or failed refresh and clear after a clean save", () => {
    const edits = { instruction: "Typed instruction." };
    expect(editsAfterSave(edits, { kind: "failed", message: "store is busy" }, "")).toEqual(edits);
    expect(editsAfterSave(edits, { kind: "ok" }, "Could not load the campaign.")).toEqual(edits);
    expect(editsAfterSave(edits, { kind: "ok" }, "")).toEqual({});
  });
});
