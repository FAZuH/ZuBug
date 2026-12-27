import { afterAll, afterEach, beforeAll, expect, test } from "bun:test";

import {
  campaignUrl,
  createCampaign,
  discardCampaign,
  loadBudgets,
  loadCampaignDetail,
  loadCampaigns,
  loadMachines,
  loadProgramOptions,
  machineUrl,
  resumeCampaign,
  revokeGrant,
  resumeMachine,
  saveBudgets,
  setAutoAccept,
  setExcluded,
  setMachineModel,
  startCampaign,
  stopCampaign,
  updateCampaign,
} from "./campaigns-api";
import type { CampaignFullInput } from "./campaigns";

const realFetch = globalThis.fetch;
const realWindow = globalThis.window;
beforeAll(() => {
  globalThis.window = new EventTarget() as Window & typeof globalThis;
});
afterEach(() => {
  globalThis.fetch = realFetch;
});
afterAll(() => {
  globalThis.window = realWindow;
});

const calls: { url: string; init: RequestInit }[] = [];
function answer(body: unknown, status = 200, reset = true) {
  if (reset) calls.length = 0;
  globalThis.fetch = (async (url: string, init: RequestInit) => {
    calls.push({ url, init });
    return new Response(typeof body === "string" ? body : JSON.stringify(body), {
      status,
      headers: { "content-type": "application/json" },
    });
  }) as unknown as typeof fetch;
}

const input: CampaignFullInput = {
  programs: ["example-platform/example-program"],
  instruction: "Look at the export features.",
  targets: ["app.example.com"],
  coordinator_machine: null,
  permission_timeout_minutes: 30,
};

test("the path helpers encode ids, names and grants", () => {
  expect(campaignUrl("c 3")).toBe("/api/campaigns/c%203");
  expect(machineUrl("hunt box")).toBe("/api/machines/hunt%20box");
});

test("loading campaigns reads the list", async () => {
  answer({ campaigns: [{ id: "c-3", status: "running", programs: [], targets: [] }] });
  expect((await loadCampaigns())?.map((c) => c.id)).toEqual(["c-3"]);
  expect(calls[0].url).toBe("/api/campaigns?limit=500&offset=0");
});

test("loading campaigns pages until total is covered", async () => {
  const pages = [
    { count: 2, total: 5, campaigns: [{ id: "c-5", status: "ended" }, { id: "c-4", status: "ended" }] },
    { count: 2, total: 5, campaigns: [{ id: "c-3", status: "running" }, { id: "c-2", status: "ended" }] },
    { count: 1, total: 5, campaigns: [{ id: "c-1", status: "ended" }] },
  ];
  const urls: string[] = [];
  globalThis.fetch = (async (url: string) => {
    urls.push(String(url));
    return new Response(JSON.stringify(pages[urls.length - 1]), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  }) as unknown as typeof fetch;

  expect((await loadCampaigns()).map((c) => c.id)).toEqual(["c-5", "c-4", "c-3", "c-2", "c-1"]);
  expect(urls).toEqual([
    "/api/campaigns?limit=500&offset=0",
    "/api/campaigns?limit=500&offset=2",
    "/api/campaigns?limit=500&offset=4",
  ]);
});

test("a list page that advances nothing stops instead of looping", async () => {
  const urls: string[] = [];
  globalThis.fetch = (async (url: string) => {
    urls.push(String(url));
    return new Response(
      JSON.stringify({ count: 1, total: 3, campaigns: [{ id: "c-1", status: "ended" }] }),
      { status: 200, headers: { "content-type": "application/json" } },
    );
  }) as unknown as typeof fetch;
  expect((await loadCampaigns()).map((c) => c.id)).toEqual(["c-1"]);
  expect(urls).toHaveLength(2);
});

test("an empty page before total still stops", async () => {
  const urls: string[] = [];
  globalThis.fetch = (async (url: string) => {
    urls.push(String(url));
    return new Response(JSON.stringify({ count: 0, total: 3, campaigns: [] }), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  }) as unknown as typeof fetch;
  expect(await loadCampaigns()).toEqual([]);
  expect(urls).toHaveLength(1);
});

test("a load failure keeps the server's error", async () => {
  answer({ error: "store is busy" }, 500);
  await expect(loadBudgets()).rejects.toThrow("store is busy");
});

test("an answer that is not the model is a load error", async () => {
  answer({ nope: true });
  await expect(loadCampaigns()).rejects.toThrow("The server's answer was not understood.");
});

test("loading a campaign detail, budgets, machines and program choices read their paths", async () => {
  answer({ campaign: { id: "c-3", status: "running" } });
  await loadCampaignDetail("c-3");
  answer({ fleet: {}, machines: {} }, 200, false);
  await loadBudgets();
  answer({ machines: [{ name: "hunt-box-1", healthy: true }] }, 200, false);
  await loadMachines();
  answer({ programs: [{ platform: "example-platform", handle: "example-program" }] }, 200, false);
  await loadProgramOptions();
  expect(calls.map((call) => call.url)).toEqual([
    "/api/campaigns/c-3",
    "/api/budgets",
    "/api/machines",
    "/api/programs",
  ]);
});

test("creating a campaign posts all inputs and returns its id", async () => {
  answer({ id: "c-4", status: "prepared", programs: [], targets: [] }, 201);
  const result = await createCampaign(input);
  expect(result).toEqual({ kind: "ok", id: "c-4" });
  expect([calls[0].url, calls[0].init.method, calls[0].init.body]).toEqual([
    "/api/campaigns",
    "POST",
    JSON.stringify(input),
  ]);
});

test("a create answer without a campaign id confirms nothing", async () => {
  answer({ ok: true }, 201);
  expect(await createCampaign(input)).toEqual({ kind: "failed", message: "The server's answer was not understood." });
});

test("a 409 on create shows the server's error", async () => {
  answer({ error: "a prepared campaign already exists" }, 409);
  expect(await createCampaign(input)).toEqual({ kind: "failed", message: "a prepared campaign already exists" });
});

test("updating a campaign posts its id and change body", async () => {
  answer({ id: "c-3", status: "running", programs: [], targets: [] });
  const result = await updateCampaign("c-3", {
    instruction: "Changed.",
    targets: ["app.example.com"],
    permission_timeout_minutes: 15,
  });
  expect(result.kind === "ok" && result.campaign?.status).toBe("running");
  expect(calls[0].url).toBe("/api/campaigns/c-3");
  expect(JSON.parse(String(calls[0].init.body))).toEqual({
    instruction: "Changed.",
    targets: ["app.example.com"],
    permission_timeout_minutes: 15,
  });
});

test("lifecycle actions call their routes and methods", async () => {
  answer({});
  await startCampaign("c-3");
  await stopCampaign("c-3");
  await resumeCampaign("c-3");
  await discardCampaign("c-3");
  expect(calls[0]).toMatchObject({ url: "/api/campaigns/c-3/start", init: { method: "POST" } });
  expect(calls[1].url).toBe("/api/campaigns/c-3/stop");
  expect(calls[1].init.body).toBe(JSON.stringify({ mode: "force" }));
  expect(calls[2]).toMatchObject({ url: "/api/campaigns/c-3/resume", init: { method: "POST" } });
  expect(calls[3]).toMatchObject({ url: "/api/campaigns/c-3", init: { method: "DELETE" } });
});

test("resume and revoke refusals keep the server's error", async () => {
  answer({ error: "tokens budget still stops it" }, 409);
  expect(await resumeCampaign("c-3")).toEqual({ kind: "failed", message: "tokens budget still stops it" });
  answer({ error: "grant is gone" }, 409);
  expect(await revokeGrant("c-3", "g 1")).toEqual({ kind: "failed", message: "grant is gone" });
  expect(calls[0].url).toBe("/api/campaigns/c-3/grants/g%201/revoke");
});

test("a network failure is a plain failure", async () => {
  globalThis.fetch = (async () => {
    throw new TypeError("fetch failed");
  }) as unknown as typeof fetch;
  expect(await stopCampaign("c-3")).toEqual({ kind: "failed", message: "Could not reach the server." });
});

test("saving budgets posts the whole object and reads the answer back", async () => {
  const settings = {
    fleet: { tokens: { limit: 5000000, mode: "warn" as const } },
    machines: {},
    warn_grace: { percent: 120, seconds: 300 },
  };
  answer(settings);
  expect(await saveBudgets(settings)).toEqual({ kind: "ok", settings });
  expect([calls[0].url, calls[0].init.method, calls[0].init.body]).toEqual([
    "/api/budgets",
    "POST",
    JSON.stringify(settings),
  ]);
});

test("saving budgets with an unreadable answer confirms nothing", async () => {
  answer({});
  expect(await saveBudgets({ fleet: {}, machines: {} })).toEqual({
    kind: "failed",
    message: "The server's answer was not understood.",
  });
});

test("auto accept posts the new value and a refusal keeps the server's error", async () => {
  answer({ error: "machine is unknown" }, 404);
  expect(await setAutoAccept("hunt-box-1", true)).toEqual({
    kind: "failed",
    message: "machine is unknown",
  });
  expect([calls[0].url, calls[0].init.body]).toEqual(["/api/machines/hunt-box-1", JSON.stringify({ auto_accept: true })]);
});

test("excluded posts only its own field and keeps the server's error", async () => {
  answer({ name: "hunt-box-1", excluded: true });
  expect(await setExcluded("hunt-box-1", true)).toEqual({
    kind: "ok",
    data: { name: "hunt-box-1", excluded: true },
  });
  expect([calls[0].url, calls[0].init.body]).toEqual(["/api/machines/hunt-box-1", JSON.stringify({ excluded: true })]);

  answer({ error: "machine is unknown" }, 404);
  expect(await setExcluded("hunt-box-1", false)).toEqual({
    kind: "failed",
    message: "machine is unknown",
  });
  expect(calls[0].init.body).toBe(JSON.stringify({ excluded: false }));
});

test("setting a machine model posts the model or null and keeps the server's error", async () => {
  const model = { providerID: "example-provider", id: "example-model-b", variant: "high" };
  answer({ name: "hunt-box-1", model });
  expect(await setMachineModel("hunt-box-1", model)).toEqual({
    kind: "ok",
    data: { name: "hunt-box-1", model },
  });
  expect([calls[0].url, calls[0].init.method, calls[0].init.body]).toEqual([
    "/api/machines/hunt-box-1",
    "POST",
    JSON.stringify({ model }),
  ]);

  answer({ name: "hunt-box-1", model: null });
  await setMachineModel("hunt-box-1", null);
  expect(calls[0].init.body).toBe(JSON.stringify({ model: null }));

  answer({ error: "model was not reported by the machine" }, 400);
  expect(await setMachineModel("hunt-box-1", model)).toEqual({
    kind: "failed",
    message: "model was not reported by the machine",
  });
});

test("resuming a machine posts resume true and keeps the server's error", async () => {
  answer({ name: "hunt-box-1", stop: null });
  expect(await resumeMachine("hunt-box-1")).toEqual({
    kind: "ok",
    data: { name: "hunt-box-1", stop: null },
  });
  expect([calls[0].url, calls[0].init.method, calls[0].init.body]).toEqual([
    "/api/machines/hunt-box-1",
    "POST",
    JSON.stringify({ resume: true }),
  ]);

  answer({ error: "machine is unknown" }, 404);
  expect(await resumeMachine("hunt-box-1")).toEqual({
    kind: "failed",
    message: "machine is unknown",
  });
});

test("a non-JSON refusal of a machine switch says the change failed", async () => {
  globalThis.fetch = (async () =>
    new Response("<html>bad gateway</html>", {
      status: 502,
      headers: { "content-type": "text/html" },
    })) as unknown as typeof fetch;
  expect(await setExcluded("hunt-box-1", true)).toEqual({
    kind: "failed",
    message: "Could not change excluded.",
  });
  expect(await setAutoAccept("hunt-box-1", true)).toEqual({
    kind: "failed",
    message: "Could not change auto accept.",
  });
});
