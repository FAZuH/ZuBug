#!/usr/bin/env node
// Headless browser driver for `control-zb web-probe`.
//
// Drives the campaign, budgets, machines and permissions pages through the
// Chrome DevTools Protocol using Node's built-in fetch and WebSocket. No npm
// package (no Playwright) is required. The bash wrapper builds web and server,
// starts `zb serve`, seeds the store and starts the server; this script sets up
// auth/plugin data, drives the desktop and phone browser flows, and writes
// `web-assertions.txt` and `web-detail.log` under <run>/evidence.

import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const PAGE_LIB = `
function __visible(el) {
  if (!el) return false;
  const style = window.getComputedStyle(el);
  if (style.display === "none" || style.visibility === "hidden" || Number(style.opacity) === 0) return false;
  const rect = el.getBoundingClientRect();
  return rect.width > 0 && rect.height > 0;
}
function __text(el) {
  const raw = el.innerText !== undefined ? el.innerText : (el.textContent || "");
  return String(raw).replace(/\\s+/g, " ").trim();
}
function __locate(spec) {
  let root = document;
  if (spec.cardText !== undefined) {
    root = [...document.querySelectorAll("main article")].find((el) => __visible(el) && (__text(el).includes(spec.cardText) || (el.getAttribute("aria-label") || "").includes(spec.cardText))) || null;
    if (!root) return null;
    if (spec.selector === undefined && spec.labelText === undefined && spec.text === undefined) return root;
  }
  if (spec.labelText !== undefined) {
    const labels = [...root.querySelectorAll("label")].filter(__visible);
    const label = labels.find((el) => __text(el) === spec.labelText)
      || labels.find((el) => __text(el).includes(spec.labelText));
    if (!label) return null;
    if (label.htmlFor) {
      const control = document.getElementById(label.htmlFor);
      if (control) return control;
    }
    return label.querySelector("input, textarea, select, button") || label;
  }
  const selector = spec.selector || "*";
  const candidates = [...root.querySelectorAll(selector)];
  if (spec.text === undefined) {
    return candidates.find((el) => __visible(el)) || null;
  }
  return candidates.find((el) => {
    if (!__visible(el)) return false;
    const text = __text(el);
    return spec.exact ? text === spec.text : text.includes(spec.text);
  }) || null;
}
`;

class BrowserUnavailable extends Error {}

class CDP {
  constructor(url) {
    this.ws = null;
    this.nextId = 0;
    this.pending = new Map();
    this.sessionHandlers = new Map();
    this.opened = false;
    this.url = url;
  }

  async connect() {
    this.ws = new WebSocket(this.url);
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error("websocket connect timed out")), 10000);
      this.ws.addEventListener("open", () => {
        clearTimeout(timer);
        this.opened = true;
        resolve();
      });
      this.ws.addEventListener("error", () => {
        if (!this.opened) {
          clearTimeout(timer);
          reject(new Error("websocket connect failed"));
        }
      });
      this.ws.addEventListener("close", () => {
        if (!this.opened) {
          clearTimeout(timer);
          reject(new Error("websocket closed before open"));
        }
        for (const { reject: fail } of this.pending.values()) fail(new Error("CDP connection closed"));
        this.pending.clear();
      });
    });
    this.ws.addEventListener("message", (event) => this.onMessage(event.data));
  }

  onMessage(raw) {
    let msg;
    try {
      msg = JSON.parse(raw);
    } catch {
      return;
    }
    if (msg.id !== undefined && this.pending.has(msg.id)) {
      const pending = this.pending.get(msg.id);
      this.pending.delete(msg.id);
      if (msg.error) pending.reject(new Error(`${pending.method}: ${msg.error.message || JSON.stringify(msg.error)}`));
      else pending.resolve(msg.result || {});
      return;
    }
    if (msg.method && msg.sessionId) {
      const handler = this.sessionHandlers.get(msg.sessionId);
      if (handler) handler(msg);
    }
  }

  send(method, params = {}, sessionId) {
    if (!this.ws) return Promise.reject(new Error("CDP not connected"));
    const id = ++this.nextId;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject, method });
      const message = sessionId ? { id, method, params, sessionId } : { id, method, params };
      try {
        this.ws.send(JSON.stringify(message));
      } catch (e) {
        this.pending.delete(id);
        reject(e);
      }
    });
  }

  onSession(sessionId, handler) {
    this.sessionHandlers.set(sessionId, handler);
  }
}

class Page {
  constructor(cdp, label, errors) {
    this.cdp = cdp;
    this.label = label;
    this.errors = errors;
    this.sessionId = "";
    this.targetId = "";
  }

  async create() {
    const created = await this.cdp.send("Target.createTarget", { url: "about:blank" });
    this.targetId = created.targetId;
    const attached = await this.cdp.send("Target.attachToTarget", { targetId: this.targetId, flatten: true });
    this.sessionId = attached.sessionId;
    this.cdp.onSession(this.sessionId, (msg) => this.onEvent(msg));
    await this.cdp.send("Page.enable", {}, this.sessionId);
    await this.cdp.send("Runtime.enable", {}, this.sessionId);
    await this.cdp.send("Log.enable", {}, this.sessionId);
  }

  async setViewport(width, height, mobile) {
    await this.cdp.send(
      "Emulation.setDeviceMetricsOverride",
      { width, height, deviceScaleFactor: 1, mobile },
      this.sessionId,
    );
    if (mobile) {
      await this.cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 1 }, this.sessionId);
    }
  }

  onEvent(msg) {
    if (msg.method === "Runtime.exceptionThrown") {
      const details = msg.params.exceptionDetails || {};
      const text = details.exception && details.exception.description ? details.exception.description : details.text || "exception";
      this.errors.push(`${this.label}: JS error: ${text}`);
    } else if (msg.method === "Runtime.consoleAPICalled") {
      if (msg.params.type === "error" || msg.params.type === "assert") {
        const text = (msg.params.args || [])
          .map((arg) => (arg.value !== undefined ? String(arg.value) : arg.description || arg.type || ""))
          .join(" ");
        this.errors.push(`${this.label}: console ${msg.params.type}: ${text}`);
      }
    } else if (msg.method === "Log.entryAdded") {
      const entry = msg.params.entry || {};
      if (entry.level === "error") {
        this.errors.push(`${this.label}: log error: ${entry.text || ""}${entry.url ? " (" + entry.url + ")" : ""}`);
      }
    }
  }

  async eval(fn, ...args) {
    const expression = `(async () => { ${PAGE_LIB}; return await (${fn.toString()}).apply(null, ${JSON.stringify(args)}); })()`;
    const result = await this.cdp.send(
      "Runtime.evaluate",
      { expression, awaitPromise: true, returnByValue: true },
      this.sessionId,
    );
    if (result.exceptionDetails) {
      const details = result.exceptionDetails;
      const text = details.exception && details.exception.description ? details.exception.description : details.text || "page evaluation error";
      throw new Error(text);
    }
    return result.result ? result.result.value : undefined;
  }

  async waitFor(fn, args = [], label = "condition", timeout = 20000) {
    const deadline = Date.now() + timeout;
    let last = "not found";
    for (;;) {
      try {
        const value = await this.eval(fn, ...args);
        if (value) return value;
        last = "false";
      } catch (e) {
        last = e.message;
      }
      if (Date.now() > deadline) {
        let url = "?";
        try {
          url = await this.eval(() => location.href);
        } catch {}
        throw new Error(`timed out waiting for ${label}; url=${url}; last=${last}`);
      }
      await sleep(100);
    }
  }

  async navigate(url) {
    await this.cdp.send("Page.navigate", { url }, this.sessionId);
    await this.waitFor(
      (expected) => document.readyState === "complete" && location.href.startsWith(expected),
      [url],
      "page load " + url,
    );
  }

  async waitHeading(title, timeout = 20000) {
    return this.waitFor(
      (wanted) => {
        const heading = [...document.querySelectorAll("h1")].find(__visible);
        return Boolean(heading && __text(heading) === wanted);
      },
      [title],
      "heading " + title,
      timeout,
    );
  }

  async waitPath(pathname) {
    return this.waitFor(
      (wanted) => location.pathname === wanted,
      [pathname],
      "path " + pathname,
    );
  }

  async isVisible(spec) {
    return this.eval((spec) => Boolean(__locate(spec)), spec);
  }

  async click(spec) {
    const found = await this.eval((spec) => {
      const el = __locate(spec);
      if (!el) return false;
      el.scrollIntoView({ block: "center", inline: "center" });
      return true;
    }, spec);
    if (!found) throw new Error("no element to click: " + JSON.stringify(spec));
    await sleep(60);
    const rect = await this.eval((spec) => {
      const el = __locate(spec);
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2, width: r.width, height: r.height };
    }, spec);
    if (!rect || rect.width <= 0 || rect.height <= 0) {
      throw new Error("element has no clickable box: " + JSON.stringify(spec));
    }
    await this.cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: rect.x, y: rect.y }, this.sessionId);
    await this.cdp.send(
      "Input.dispatchMouseEvent",
      { type: "mousePressed", x: rect.x, y: rect.y, button: "left", clickCount: 1 },
      this.sessionId,
    );
    await this.cdp.send(
      "Input.dispatchMouseEvent",
      { type: "mouseReleased", x: rect.x, y: rect.y, button: "left", clickCount: 1 },
      this.sessionId,
    );
    await sleep(80);
  }

  async key(key, code, windowsVirtualKeyCode) {
    await this.cdp.send(
      "Input.dispatchKeyEvent",
      { type: "keyDown", key, code, windowsVirtualKeyCode },
      this.sessionId,
    );
    await this.cdp.send(
      "Input.dispatchKeyEvent",
      { type: "keyUp", key, code, windowsVirtualKeyCode },
      this.sessionId,
    );
    await sleep(80);
  }

  async fill(spec, value) {
    const filled = await this.eval((spec, value) => {
      const el = __locate(spec);
      if (!el) return false;
      el.focus();
      const proto = el.tagName === "TEXTAREA" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
      const setter = Object.getOwnPropertyDescriptor(proto, "value").set;
      setter.call(el, value);
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
      return true;
    }, spec, value);
    if (!filled) throw new Error("no field to fill: " + JSON.stringify(spec));
    await sleep(60);
  }

  async valueOf(spec) {
    return this.eval((spec) => {
      const el = __locate(spec);
      return el ? el.value : null;
    }, spec);
  }

  async attrOf(spec, name) {
    return this.eval((spec, name) => {
      const el = __locate(spec);
      return el ? el.getAttribute(name) : null;
    }, spec, name);
  }

  async textOf(spec) {
    return this.eval((spec) => {
      const el = __locate(spec);
      return el ? __text(el) : null;
    }, spec);
  }

  async bodyText() {
    return this.eval(() => document.body.innerText);
  }

  async layout() {
    return this.eval(() => ({
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth,
    }));
  }

  async waitCardText(cardText, text, timeout = 15000) {
    return this.waitFor(
      (cardText, text) => {
        const card = __locate({ cardText });
        return Boolean(card && __text(card).includes(text));
      },
      [cardText, text],
      `card ${cardText} showing ${text}`,
      timeout,
    );
  }

  async waitCardClosed(cardText, outcome, timeout = 15000) {
    return this.waitFor(
      (cardText, outcome) => {
        const card = __locate({ cardText });
        if (!card) return false;
        const status = [...card.querySelectorAll('p[aria-live="polite"]')].find(
          (el) => __visible(el) && __text(el) === outcome,
        );
        if (!status) return false;
        const buttons = [...card.querySelectorAll("button")];
        return buttons.length > 0 && buttons.every((el) => el.disabled);
      },
      [cardText, outcome],
      `card ${cardText} closed as ${outcome}`,
      timeout,
    );
  }

  async waitStatus(status, timeout = 20000) {
    return this.waitFor(
      (wanted) => {
        const heading = [...document.querySelectorAll("h1")].find(__visible);
        if (!heading) return false;
        let node = heading.parentElement;
        for (let depth = 0; node && depth < 4; depth++, node = node.parentElement) {
          const badge = [...node.querySelectorAll("*")].find(
            (el) => __visible(el) && el.children.length === 0 && __text(el) === wanted,
          );
          if (badge) return true;
        }
        return false;
      },
      [status],
      "status " + status,
      timeout,
    );
  }
}

function killGroup(child, signal) {
  if (!child || !child.pid) return;
  try {
    process.kill(-child.pid, signal);
  } catch {
    try {
      child.kill(signal);
    } catch {}
  }
}

async function stopChrome(browser) {
  if (!browser) return;
  try {
    browser.cdp.ws.close();
  } catch {}
  killGroup(browser.child, "SIGTERM");
  await sleep(300);
  killGroup(browser.child, "SIGKILL");
}

async function launchChrome(executable, profileDir) {
  fs.mkdirSync(profileDir, { recursive: true });
  const child = spawn(
    executable,
    [
      "--headless=new",
      "--no-sandbox",
      "--disable-gpu",
      "--disable-dev-shm-usage",
      "--disable-extensions",
      "--no-first-run",
      "--no-default-browser-check",
      "--mute-audio",
      "--remote-allow-origins=*",
      "--remote-debugging-port=0",
      "--user-data-dir=" + profileDir,
      "about:blank",
    ],
    { stdio: ["ignore", "pipe", "pipe"], detached: true },
  );
  let stderr = "";
  child.stderr.on("data", (chunk) => {
    stderr = (stderr + chunk.toString()).slice(-2000);
  });
  const portFile = path.join(profileDir, "DevToolsActivePort");
  const deadline = Date.now() + 15000;
  let port = 0;
  let browserPath = "";
  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      killGroup(child, "SIGKILL");
      throw new BrowserUnavailable(`chromium exited ${child.exitCode}: ${stderr.trim().slice(-500)}`);
    }
    try {
      const lines = fs.readFileSync(portFile, "utf8").trim().split(/\r?\n/);
      port = Number(lines[0]);
      browserPath = lines[1] || "";
      if (port > 0 && browserPath) break;
    } catch {}
    await sleep(100);
  }
  if (!port || !browserPath) {
    killGroup(child, "SIGKILL");
    throw new BrowserUnavailable(`chromium exposed no DevToolsActivePort: ${stderr.trim().slice(-500)}`);
  }
  const cdp = new CDP(`ws://127.0.0.1:${port}${browserPath}`);
  try {
    await cdp.connect();
  } catch (e) {
    killGroup(child, "SIGKILL");
    throw new BrowserUnavailable(`could not connect to chromium DevTools: ${e.message}`);
  }
  return { child, cdp, profileDir };
}

async function checkBrowser(executable, profileDir) {
  if (typeof WebSocket !== "function" || typeof fetch !== "function") {
    throw new BrowserUnavailable("node lacks global WebSocket/fetch");
  }
  const browser = await launchChrome(executable, profileDir);
  try {
    const target = await browser.cdp.send("Target.createTarget", { url: "about:blank" });
    await browser.cdp.send("Target.closeTarget", { targetId: target.targetId });
  } finally {
    await stopChrome(browser);
  }
}

// ---------------- probe ----------------

const CLAIMS = {
  adminPassword: "verify-web-admin-pass-123",
  reviewerName: "verify-rev",
  reviewerPassword: "verify-web-review-pass-123",
};

function normalizeError(err) {
  return String((err && err.message) || err).replace(/\s+/g, " ").slice(0, 800);
}

async function probe({ base, tokenFile, runDir, browserPath }) {
  const evidence = path.join(runDir, "evidence");
  const assertionsPath = path.join(evidence, "web-assertions.txt");
  const detailPath = path.join(evidence, "web-detail.log");
  fs.mkdirSync(evidence, { recursive: true });
  const errors = [];
  const browsers = [];
  const pages = [];
  const details = [];

  function detail(line) {
    details.push(line);
    fs.appendFileSync(detailPath, line + "\n");
  }

  function assertion(name, ok, info = "") {
    fs.appendFileSync(assertionsPath, `${name}=${ok ? "ok" : "fail"}\n`);
    if (!ok) detail(`${name}: FAIL ${info}`);
    return ok;
  }

  class StepError extends Error {
    constructor(name, cause) {
      super(`${name}: ${normalizeError(cause)}`);
      this.name = "StepError";
    }
  }

  async function step(name, fn) {
    try {
      const info = await fn();
      assertion(name, true);
      detail(`${name}: ok${info ? " (" + info + ")" : ""}`);
      return info;
    } catch (e) {
      assertion(name, false, normalizeError(e));
      detail(`${name}: ${e && e.stack ? e.stack : normalizeError(e)}`);
      throw new StepError(name, e);
    }
  }

  const token = fs.readFileSync(tokenFile, "utf8").trim();
  let adminCookie = "";

  async function api(pathname, opts = {}) {
    const headers = { ...(opts.headers || {}) };
    if (opts.cookie !== null) headers.Cookie = opts.cookie !== undefined ? opts.cookie : adminCookie;
    if (opts.origin !== false) headers.Origin = base;
    let body;
    if (opts.body !== undefined) {
      headers["Content-Type"] = "application/json";
      body = JSON.stringify(opts.body);
    }
    const res = await fetch(base + pathname, { method: opts.method || "GET", headers, body });
    const text = await res.text();
    let data = null;
    try {
      data = text ? JSON.parse(text) : null;
    } catch {
      data = text;
    }
    return { status: res.status, data, headers: res.headers };
  }

  async function plugin(pathname, method, body) {
    const res = await fetch(base + pathname, {
      method,
      headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const text = await res.text();
    let data = null;
    try {
      data = text ? JSON.parse(text) : null;
    } catch {
      data = text;
    }
    return { status: res.status, data };
  }

  function expect(cond, message) {
    if (!cond) throw new Error(message);
  }

  async function waitUntil(fn, label, timeout = 15000) {
    const deadline = Date.now() + timeout;
    let last;
    for (;;) {
      try {
        const value = await fn();
        if (value) return value;
        last = "false";
      } catch (e) {
        last = normalizeError(e);
      }
      if (Date.now() > deadline) throw new Error(`timed out waiting for ${label} (${last})`);
      await sleep(120);
    }
  }

  async function apiRequest(id, status) {
    const result = await api(`/api/requests?status=${encodeURIComponent(status)}&limit=100`);
    expect(result.status === 200 && Array.isArray(result.data && result.data.requests), `GET requests status=${status} failed: ${result.status}`);
    return result.data.requests.find((request) => request.id === id) || null;
  }

  async function waitDecision(id, outcome) {
    return waitUntil(async () => {
      const record = await apiRequest(id, "decided");
      return record && record.outcome === outcome ? record : null;
    }, `${id} decided as ${outcome}`);
  }

  async function startBrowser(profileName) {
    const browser = await launchChrome(browserPath, path.join(runDir, "instance", profileName));
    browsers.push(browser);
    return browser;
  }

  async function addPage(browser, label, viewport) {
    const page = new Page(browser.cdp, label, errors);
    await page.create();
    await page.setViewport(viewport.width, viewport.height, Boolean(viewport.mobile));
    pages.push(page);
    return page;
  }

  async function loginAdmin(page) {
    await page.navigate(base + "/");
    await page.waitFor(
      () => Boolean(document.querySelector("#login-password") || document.querySelector("h1")),
      [],
      "login or app shell",
    );
    if (await page.isVisible({ selector: "#login-password" })) {
      await page.fill({ selector: "#login-password" }, CLAIMS.adminPassword);
      await page.click({ selector: "button", text: "Log in", exact: true });
    }
    await page.waitFor(
      () => Boolean(document.querySelector("[data-nav-link]")),
      [],
      "admin navigation",
    );
  }

  async function ensureAdminPage(page, route, heading) {
    await page.navigate(base + route);
    await page.waitFor(
      (heading) => {
        const h = [...document.querySelectorAll("h1")].find(__visible);
        return Boolean((h && __text(h) === heading) || document.querySelector("#login-password"));
      },
      [heading],
      "page or login for " + route,
    );
    if (await page.isVisible({ selector: "#login-password" })) {
      await page.fill({ selector: "#login-password" }, CLAIMS.adminPassword);
      await page.click({ selector: "button", text: "Log in", exact: true });
    }
    await page.waitHeading(heading);
  }

  async function assertNoSideScroll(page, label) {
    const layout = await page.layout();
    expect(
      layout.scrollWidth <= layout.innerWidth + 1,
      `${label} scrolls sideways: ${JSON.stringify(layout)}`,
    );
    return `${label} ${layout.innerWidth}px scrollWidth=${layout.scrollWidth}`;
  }

  async function createCampaignViaForm(page, { instruction, targets, expectId }) {
    await page.waitFor(
      () => {
        const label = [...document.querySelectorAll("label")].find((el) => __visible(el) && __text(el).includes("Verify Program"));
        return Boolean(label);
      },
      [],
      "program option Verify Program",
    );
    await page.click({ selector: "label", text: "Verify Program" });
    await page.fill({ labelText: "Instruction" }, instruction);
    await page.fill({ labelText: "Targets" }, targets);
    await page.click({ selector: "button", text: "Create campaign", exact: true });
    await page.waitPath("/campaigns/" + expectId);
    await page.waitHeading("Campaign " + expectId);
  }

  async function run() {
    // ----- server + API seed -----
    await step("server_ready", async () => {
      await waitUntil(async () => {
        const res = await api("/api/health", { cookie: null });
        return res.status === 200 && res.data && res.data.ok === true;
      }, "health endpoint");
      return "health ok";
    });

    await step("admin_setup", async () => {
      const res = await api("/api/auth/setup", { method: "POST", body: { password: CLAIMS.adminPassword }, cookie: null });
      expect(res.status === 200, `POST /api/auth/setup status=${res.status} body=${JSON.stringify(res.data)}`);
      const setCookies = res.headers.getSetCookie ? res.headers.getSetCookie() : [res.headers.get("set-cookie") || ""];
      const cookie = setCookies.map((v) => v.split(";")[0]).find((v) => v.startsWith("zb_session="));
      expect(cookie, "setup response did not set zb_session");
      adminCookie = cookie;
      return "zb_session set";
    });

    await step("reviewer_account", async () => {
      const res = await api("/api/accounts", {
        method: "POST",
        body: { name: CLAIMS.reviewerName, password: CLAIMS.reviewerPassword },
      });
      expect(res.status === 201, `POST /api/accounts status=${res.status} body=${JSON.stringify(res.data)}`);
      const account = res.data && res.data.account;
      expect(
        account && account.name === CLAIMS.reviewerName && account.role === "reviewer",
        `unexpected account: ${JSON.stringify(res.data)}`,
      );
      return account.name + " reviewer";
    });

    let apiVersion = "";
    await step("machines_seed", async () => {
      const version = await api("/api/version", { cookie: null });
      expect(version.status === 200 && version.data && typeof version.data.api_version === "string", "GET /api/version failed");
      apiVersion = version.data.api_version;
      const modelA = { providerID: "example-provider", id: "example-model-a" };
      const modelB = { providerID: "example-provider", id: "example-model-b", variant: "high" };
      const models = {
        "hunt-box-1": [modelA, modelB],
        "hunt-box-2": [modelA],
        "hunt-box-3": [modelA],
      };
      const current = {
        "hunt-box-1": modelA,
        "hunt-box-2": modelA,
        "hunt-box-3": modelA,
      };
      const modelError = {
        "hunt-box-1": null,
        "hunt-box-2": null,
        "hunt-box-3": { id: "err-hunt-box-3", reason: "model", detail: "switch failed: model unavailable" },
      };
      for (const name of ["hunt-box-1", "hunt-box-2", "hunt-box-3"]) {
        const res = await plugin("/plugin/check-in", "POST", {
          api: 1,
          machine: name,
          boot_id: "boot-" + name,
          zb_version: apiVersion,
          ready: { workspace: true, model: true, context_watch: true },
          models: models[name],
          current_model: current[name],
          model_error: modelError[name],
          campaign: null,
          sessions: [],
          slots: [],
          findings: [],
          quota_wait_until: null,
          warnings: [],
          applied: [],
        });
        expect(res.status === 200 && res.data && res.data.campaign === null, `check-in ${name} status=${res.status} body=${JSON.stringify(res.data)}`);
      }
      const budgets = await api("/api/budgets", {
        method: "POST",
        body: {
          fleet: {},
          machines: {
            "hunt-box-1": { subagents: { limit: 2 } },
          },
        },
      });
      expect(
        budgets.status === 200 &&
          budgets.data &&
          budgets.data.machines &&
          budgets.data.machines["hunt-box-1"] &&
          budgets.data.machines["hunt-box-1"].subagents &&
          budgets.data.machines["hunt-box-1"].subagents.limit === 2,
        `POST budgets status=${budgets.status} body=${JSON.stringify(budgets.data)}`,
      );
      return "3 healthy machines, hunt-box-1 subagent cap 2, api " + apiVersion;
    });

    // ----- desktop admin browser -----
    let adminBrowser;
    let adminPage;
    await step("admin_login", async () => {
      adminBrowser = await startBrowser("chrome-admin");
      adminPage = await addPage(adminBrowser, "admin", { width: 1280, height: 800 });
      await loginAdmin(adminPage);
      const heading = await adminPage.eval(() => {
        const h = [...document.querySelectorAll("h1")].find(__visible);
        return h ? __text(h) : "";
      });
      expect(heading === "Overview", `expected Overview, got ${heading}`);
      return "Overview at 1280x800";
    });

    await step("campaigns_page", async () => {
      await adminPage.navigate(base + "/campaigns");
      await adminPage.waitHeading("Campaigns");
      await adminPage.waitFor(
        () => document.body.innerText.includes("No campaigns."),
        [],
        "empty campaigns list",
      );
      expect(await adminPage.isVisible({ selector: "a", text: "New campaign", exact: true }), "New campaign link missing");
      expect(await adminPage.isVisible({ selector: "a", text: "Budgets", exact: true }), "Budgets link missing");
      return "empty list with New campaign and Budgets links";
    });

    await step("campaign_create", async () => {
      await adminPage.click({ selector: "a", text: "New campaign", exact: true });
      await adminPage.waitPath("/campaigns/new");
      await adminPage.waitHeading("New campaign");
      await createCampaignViaForm(adminPage, {
        instruction: "Verify the campaign web flow.",
        targets: "app.verify.example\napi.verify.example",
        expectId: "c-1",
      });
      const detail = await api("/api/campaigns/c-1");
      expect(detail.status === 200, `GET campaign status=${detail.status}`);
      const campaign = detail.data && detail.data.campaign;
      expect(
        campaign &&
          campaign.status === "prepared" &&
          Array.isArray(campaign.programs) &&
          campaign.programs.includes("verify-platform/verify-program") &&
          campaign.instruction === "Verify the campaign web flow." &&
          Array.isArray(campaign.targets) &&
          campaign.targets.join(",") === "app.verify.example,api.verify.example" &&
          campaign.coordinator_machine === null &&
          campaign.permission_timeout_minutes === 30,
        `unexpected campaign: ${JSON.stringify(campaign)}`,
      );
      return "c-1 prepared from the form";
    });

    await step("campaign_edit", async () => {
      await adminPage.fill({ labelText: "Instruction" }, "Verify the edited campaign flow.");
      await adminPage.click({ selector: "button", text: "Save", exact: true });
      await adminPage.waitFor(
        () => {
          const status = [...document.querySelectorAll('p[role="status"]')].find(__visible);
          return Boolean(status && __text(status) === "Saved.");
        },
        [],
        "campaign save status",
      );
      await waitUntil(async () => {
        const detail = await api("/api/campaigns/c-1");
        const campaign = detail.data && detail.data.campaign;
        return campaign && campaign.status === "prepared" && campaign.instruction === "Verify the edited campaign flow.";
      }, "campaign instruction saved");
      return "instruction saved while prepared";
    });

    await step("campaign_start", async () => {
      await adminPage.click({ selector: "button", text: "Start", exact: true });
      await adminPage.waitStatus("Running");
      await waitUntil(async () => {
        const detail = await api("/api/campaigns/c-1");
        const campaign = detail.data && detail.data.campaign;
        return campaign && campaign.status === "running" && typeof campaign.coordinator_machine === "string" && campaign.coordinator_machine.length > 0;
      }, "campaign running");
      const detail = await api("/api/campaigns/c-1");
      return "running with coordinator " + detail.data.campaign.coordinator_machine;
    });

    await step("campaign_stop", async () => {
      await adminPage.click({ selector: "button", text: "Stop", exact: true });
      await adminPage.waitFor(
        () => document.body.innerText.includes("Stop this campaign now?"),
        [],
        "stop confirmation",
      );
      await adminPage.click({ selector: "button", text: "Stop now", exact: true });
      await adminPage.waitStatus("Stopped");
      await waitUntil(async () => {
        const detail = await api("/api/campaigns/c-1");
        return detail.data && detail.data.campaign && detail.data.campaign.status === "stopped";
      }, "campaign stopped");
      return "stopped with confirm";
    });

    await step("campaign_resume", async () => {
      await adminPage.click({ selector: "button", text: "Resume", exact: true });
      await adminPage.waitStatus("Running");
      await waitUntil(async () => {
        const detail = await api("/api/campaigns/c-1");
        return detail.data && detail.data.campaign && detail.data.campaign.status === "running";
      }, "campaign resumed");
      return "running again";
    });

    await step("campaign_discard", async () => {
      await adminPage.navigate(base + "/campaigns");
      await adminPage.waitHeading("Campaigns");
      await adminPage.waitCardText("Campaign c-1", "Running");
      await adminPage.click({ selector: "a", text: "New campaign", exact: true });
      await adminPage.waitPath("/campaigns/new");
      await adminPage.waitHeading("New campaign");
      await createCampaignViaForm(adminPage, {
        instruction: "Temporary campaign to discard.",
        targets: "temp.verify.example",
        expectId: "c-2",
      });
      await adminPage.click({ selector: "button", text: "Discard", exact: true });
      await adminPage.waitFor(
        () => document.body.innerText.includes("Discard this prepared campaign?"),
        [],
        "discard confirmation",
      );
      await adminPage.click({ selector: "button", text: "Discard", exact: true });
      await adminPage.waitPath("/campaigns");
      await adminPage.waitHeading("Campaigns");
      await waitUntil(async () => {
        const list = await api("/api/campaigns");
        const items = list.data && Array.isArray(list.data.campaigns) ? list.data.campaigns : [];
        const gone = await api("/api/campaigns/c-2");
        return list.data && list.data.total === 1 && gone.status === 404 && items.length === 1 && items[0].id === "c-1";
      }, "c-2 discarded");
      return "c-2 created and discarded";
    });

    await step("campaigns_list", async () => {
      await adminPage.waitCardText("Campaign c-1", "Running");
      await adminPage.waitCardText("Campaign c-1", "hunt-box-3: model stopped working");
      const card = await adminPage.textOf({ cardText: "Campaign c-1" });
      expect(card && card.includes("verify-platform/verify-program"), `card missing program: ${card}`);
      expect(card && card.includes("hunt-box-3: model stopped working"), `card missing machine stop: ${card}`);
      expect(await adminPage.isVisible({ selector: "a", text: "Budgets", exact: true }), "Budgets link missing");
      expect(await adminPage.isVisible({ selector: "a", text: "New campaign", exact: true }), "New campaign link missing");
      expect(!(await adminPage.isVisible({ cardText: "Campaign c-2" })), "discarded c-2 still shown");
      return "c-1 Running with machine stop, c-2 gone";
    });

    await step("budgets_page", async () => {
      await adminPage.click({ selector: "a", text: "Budgets", exact: true });
      await adminPage.waitPath("/campaigns/budgets");
      await adminPage.waitHeading("Budgets");
      await adminPage.waitFor(
        () => Boolean(document.getElementById("fleet-tokens")),
        [],
        "fleet tokens field",
      );
      const initial = await adminPage.valueOf({ selector: "#fleet-tokens" });
      expect(initial === "", `expected empty initial fleet tokens, got ${JSON.stringify(initial)}`);
      expect(!(await adminPage.isVisible({ selector: "#fleet-subagents" })), "fleet subagents field shown");
      return "Budgets page loaded at 1280x800";
    });

    await step("budgets_save", async () => {
      await adminPage.fill({ selector: "#fleet-tokens" }, "2");
      await adminPage.click({ selector: 'button[aria-label="Machine to add"]' });
      await adminPage.click({ selector: '[role="option"]', text: "hunt-box-2", exact: true });
      await adminPage.waitFor(
        () => !document.querySelector('[role="option"]'),
        [],
        "machine option list closed",
      );
      await adminPage.click({ selector: "button", text: "Add machine", exact: true });
      await adminPage.waitFor(
        () => Boolean(document.getElementById("machines.hunt-box-2-subagents")),
        [],
        "machine subagents field",
      );
      await adminPage.click({ selector: "button", text: "Save budgets", exact: true });
      await adminPage.waitFor(
        () => {
          const status = [...document.querySelectorAll('p[role="status"]')].find((el) => __text(el) === "Saved.");
          return Boolean(status);
        },
        [],
        "budgets save status",
      );
      await waitUntil(async () => {
        const res = await api("/api/budgets");
        const fleet = res.data && res.data.fleet;
        const machines = (res.data && res.data.machines) || {};
        const capped = machines["hunt-box-1"];
        const capless = machines["hunt-box-2"];
        return (
          fleet &&
          fleet.tokens &&
          fleet.tokens.limit === 2000000 &&
          fleet.tokens.mode === "warn" &&
          !("subagents" in fleet) &&
          capped &&
          capped.subagents &&
          capped.subagents.limit === 2 &&
          capless &&
          !("subagents" in capless)
        );
      }, "stored fleet tokens and machine subagents budgets");
      await adminPage.navigate(base + "/campaigns/budgets");
      await adminPage.waitHeading("Budgets");
      await adminPage.waitFor(
        () =>
          Boolean(
            document.getElementById("fleet-tokens") &&
              document.getElementById("machines.hunt-box-1-subagents") &&
              document.getElementById("machines.hunt-box-2-subagents"),
          ),
        [],
        "budget fields after reload",
      );
      const reloaded = await adminPage.valueOf({ selector: "#fleet-tokens" });
      expect(reloaded === "2", `expected fleet tokens 2 after reload, got ${JSON.stringify(reloaded)}`);
      const reloadedSubagents = await adminPage.valueOf({ selector: '[id="machines.hunt-box-1-subagents"]' });
      expect(
        reloadedSubagents === "2",
        `expected machine subagents 2 after reload, got ${JSON.stringify(reloadedSubagents)}`,
      );
      const reloadedCapless = await adminPage.valueOf({ selector: '[id="machines.hunt-box-2-subagents"]' });
      expect(
        reloadedCapless === "",
        `expected hunt-box-2 subagents empty after reload, got ${JSON.stringify(reloadedCapless)}`,
      );
      return "fleet tokens 2M, hunt-box-1 subagents 2 and hunt-box-2 no subagents saved and reloaded";
    });

    await step("machines_page", async () => {
      await adminPage.navigate(base + "/machines");
      await adminPage.waitHeading("Machines");
      for (const name of ["hunt-box-1", "hunt-box-2", "hunt-box-3"]) {
        await adminPage.waitFor(
          (name) => {
            const article = [...document.querySelectorAll("article")].find((el) => el.getAttribute("aria-label") === name);
            return Boolean(article && __visible(article) && __text(article).includes("Healthy"));
          },
          [name],
          "healthy machine " + name,
        );
        expect(
          await adminPage.isVisible({ selector: 'button[aria-label="Configure ' + name + '"]' }),
          "configure button missing for " + name,
        );
        const cardOnly = await adminPage.eval((name) => {
          const article = [...document.querySelectorAll("article")].find((el) => el.getAttribute("aria-label") === name);
          if (!article) return false;
          return ![...article.querySelectorAll("button")].some((el) => {
            const label = el.getAttribute("aria-label") || "";
            return (
              label.startsWith("Auto accept for ") ||
              label.startsWith("Excluded for ") ||
              label.startsWith("Model for ") ||
              __text(el) === "Resume"
            );
          });
        }, name);
        expect(cardOnly, "card for " + name + " still shows controls");
      }
      const cardText = await adminPage.eval(() => {
        const article = [...document.querySelectorAll("article")].find((el) => el.getAttribute("aria-label") === "hunt-box-1");
        return article ? __text(article) : "";
      });
      expect(
        cardText.includes("checked in") && cardText.includes("zb ") && cardText.includes("coordinator, foreman"),
        `hunt-box-1 card text=${cardText}`,
      );
      const noCap = await adminPage.eval(() => {
        const article = [...document.querySelectorAll("article")].find((el) => el.getAttribute("aria-label") === "hunt-box-2");
        return Boolean(article && __text(article).includes("no subagent cap"));
      });
      expect(noCap, "hunt-box-2 missing no subagent cap badge");
      const capped = await adminPage.eval(() => {
        const article = [...document.querySelectorAll("article")].find((el) => el.getAttribute("aria-label") === "hunt-box-1");
        return Boolean(article && __text(article).includes("no subagent cap"));
      });
      expect(!capped, "hunt-box-1 has a cap but shows no subagent cap");
      const stoppedCard = await adminPage.eval(() => {
        const article = [...document.querySelectorAll("article")].find((el) => el.getAttribute("aria-label") === "hunt-box-3");
        return article ? __text(article) : "";
      });
      expect(stoppedCard.includes("model stopped working"), "hunt-box-3 card missing stop reason");
      expect(!stoppedCard.includes("switch failed: model unavailable"), "hunt-box-3 card shows stop detail");
      expect(!stoppedCard.includes("Resume"), "hunt-box-3 card shows Resume");

      await adminPage.click({ selector: 'button[aria-label="Configure hunt-box-1"]' });
      await adminPage.waitFor(
        () => {
          const dialog = document.querySelector('[role="dialog"]');
          const title = dialog && dialog.querySelector('[data-slot="dialog-title"]');
          return Boolean(dialog && __visible(dialog) && title && __text(title) === "hunt-box-1");
        },
        [],
        "machine dialog hunt-box-1",
      );
      expect(
        await adminPage.isVisible({ selector: '[role="dialog"] button[aria-label="Model for hunt-box-1"]' }),
        "dialog model picker missing for hunt-box-1",
      );
      expect(
        await adminPage.isVisible({ selector: '[role="dialog"] button[aria-label="Auto accept for hunt-box-1"]' }),
        "dialog auto accept switch missing for hunt-box-1",
      );
      expect(
        await adminPage.isVisible({ selector: '[role="dialog"] button[aria-label="Excluded for hunt-box-1"]' }),
        "dialog excluded switch missing for hunt-box-1",
      );
      const inUse = await adminPage.eval(() => {
        const dialog = document.querySelector('[role="dialog"]');
        return Boolean(dialog && __text(dialog).includes("in use: example-provider/example-model-a"));
      });
      expect(inUse, "dialog missing model in use");
      const noResume = await adminPage.eval(() => {
        const dialog = document.querySelector('[role="dialog"]');
        return Boolean(dialog && ![...dialog.querySelectorAll("button")].some((el) => __text(el) === "Resume"));
      });
      expect(noResume, "healthy machine dialog shows Resume");
      await adminPage.click({ selector: '[role="dialog"] button[aria-label="Model for hunt-box-1"]' });
      await adminPage.waitFor(
        () => {
          const options = [...document.querySelectorAll('[role="option"]')].filter(__visible).map(__text);
          return (
            options.includes("Machine default") &&
            options.includes("example-provider/example-model-a") &&
            options.includes("example-provider/example-model-b#high")
          );
        },
        [],
        "model picker options",
      );
      await adminPage.click({ selector: '[role="option"]', text: "example-provider/example-model-b#high", exact: true });
      await adminPage.waitFor(
        () => !document.querySelector('[role="listbox"]'),
        [],
        "model dropdown closed after pick",
      );
      await waitUntil(async () => {
        const res = await api("/api/machines");
        const machine = res.data.machines.find((item) => item.name === "hunt-box-1");
        return (
          machine &&
          machine.model &&
          machine.model.providerID === "example-provider" &&
          machine.model.id === "example-model-b" &&
          machine.model.variant === "high"
        );
      }, "hunt-box-1 model saved");
      await adminPage.waitFor(
        () => {
          const dialog = document.querySelector('[role="dialog"]');
          const trigger = dialog && dialog.querySelector('button[aria-label="Model for hunt-box-1"]');
          return Boolean(
            dialog &&
              trigger &&
              __text(trigger).includes("example-provider/example-model-b#high") &&
              __text(dialog).includes("in use: example-provider/example-model-a"),
          );
        },
        [],
        "hunt-box-1 model picker and in use after save",
      );
      await adminPage.key("Escape", "Escape", 27);
      await adminPage.waitFor(() => !document.querySelector('[role="dialog"]'), [], "dialog closed with Esc");
      await adminPage.waitFor(
        () => document.activeElement?.getAttribute("aria-label") === "Configure hunt-box-1",
        [],
        "focus returned to Configure hunt-box-1",
      );
      return "3 machine cards with Configure, dialog model picker and in use, model saved, Esc closes and returns focus";
    });

    await step("machines_auto_accept", async () => {
      await adminPage.click({ selector: 'button[aria-label="Configure hunt-box-1"]' });
      await adminPage.waitFor(
        () => {
          const dialog = document.querySelector('[role="dialog"]');
          const title = dialog && dialog.querySelector('[data-slot="dialog-title"]');
          return Boolean(dialog && __visible(dialog) && title && __text(title) === "hunt-box-1");
        },
        [],
        "machine dialog hunt-box-1",
      );
      const toggle = { selector: '[role="dialog"] button[aria-label="Auto accept for hunt-box-1"]' };
      await adminPage.click(toggle);
      await adminPage.waitFor(
        () => document.body.innerText.includes("Allow auto accept for hunt-box-1?"),
        [],
        "auto accept confirmation",
      );
      await adminPage.click({ selector: "button", text: "Turn on", exact: true });
      await adminPage.waitFor(
        () => document.querySelector('[role="dialog"] button[aria-label="Auto accept for hunt-box-1"]')?.getAttribute("aria-checked") === "true",
        [],
        "auto accept on",
      );
      await waitUntil(async () => {
        const res = await api("/api/machines");
        const machine = res.data.machines.find((item) => item.name === "hunt-box-1");
        return machine && machine.auto_accept === true;
      }, "auto_accept true on server");
      await adminPage.click(toggle);
      await adminPage.waitFor(
        () => document.querySelector('[role="dialog"] button[aria-label="Auto accept for hunt-box-1"]')?.getAttribute("aria-checked") === "false",
        [],
        "auto accept off",
      );
      await waitUntil(async () => {
        const res = await api("/api/machines");
        const machine = res.data.machines.find((item) => item.name === "hunt-box-1");
        return machine && machine.auto_accept === false;
      }, "auto_accept false on server");
      await adminPage.click({ selector: '[data-slot="dialog-close"]' });
      await adminPage.waitFor(() => !document.querySelector('[role="dialog"]'), [], "dialog closed with close button");
      await adminPage.waitFor(
        () => document.activeElement?.getAttribute("aria-label") === "Configure hunt-box-1",
        [],
        "focus returned to Configure hunt-box-1",
      );
      return "auto accept on (confirm) then off in dialog, close button returns focus";
    });

    await step("machines_excluded", async () => {
      await adminPage.click({ selector: 'button[aria-label="Configure hunt-box-3"]' });
      await adminPage.waitFor(
        () => {
          const dialog = document.querySelector('[role="dialog"]');
          return Boolean(
            dialog &&
              __visible(dialog) &&
              __text(dialog).includes("model stopped working") &&
              __text(dialog).includes("switch failed: model unavailable") &&
              [...dialog.querySelectorAll("button")].some((el) => __text(el) === "Resume"),
          );
        },
        [],
        "machine dialog hunt-box-3 stop",
      );
      const toggle = { selector: '[role="dialog"] button[aria-label="Excluded for hunt-box-3"]' };
      await adminPage.click(toggle);
      await adminPage.waitFor(
        () => document.querySelector('[role="dialog"] button[aria-label="Excluded for hunt-box-3"]')?.getAttribute("aria-checked") === "true",
        [],
        "excluded on",
      );
      await waitUntil(async () => {
        const res = await api("/api/machines");
        const machine = res.data.machines.find((item) => item.name === "hunt-box-3");
        return machine && machine.excluded === true;
      }, "excluded true on server");
      await adminPage.click(toggle);
      await adminPage.waitFor(
        () => document.querySelector('[role="dialog"] button[aria-label="Excluded for hunt-box-3"]')?.getAttribute("aria-checked") === "false",
        [],
        "excluded off",
      );
      await waitUntil(async () => {
        const res = await api("/api/machines");
        const machine = res.data.machines.find((item) => item.name === "hunt-box-3");
        return machine && machine.excluded === false;
      }, "excluded false on server");
      await adminPage.key("Escape", "Escape", 27);
      await adminPage.waitFor(() => !document.querySelector('[role="dialog"]'), [], "dialog closed");
      await adminPage.waitFor(
        () => document.activeElement?.getAttribute("aria-label") === "Configure hunt-box-3",
        [],
        "focus returned to Configure hunt-box-3",
      );
      return "excluded on then off in stopped machine dialog, stop detail and Resume shown";
    });

    const requests = {
      once: "r-hunt-box-1-verify_once",
      campaign: "r-hunt-box-1-verify_campaign",
      cascadeA: "r-hunt-box-1-verify_cascade_a",
      cascadeB: "r-hunt-box-1-verify_cascade_b",
      otherSession: "r-hunt-box-1-verify_other_session",
      question: "r-hunt-box-1-verify_question",
      done: "r-hunt-box-1-verify_done",
      dismiss: "r-hunt-box-1-verify_dismiss",
    };

    await step("requests_seed", async () => {
      const permission = (id, session, target, detail) => ({
        id,
        body: {
          campaign: "c-1",
          machine: "hunt-box-1",
          boot_id: "boot-hunt-box-1",
          session,
          kind: "permission",
          tool: "shell",
          target,
          detail: detail || "",
        },
      });
      const puts = [
        permission(requests.once, "ses_once", "echo once", "Run once."),
        permission(requests.campaign, "ses_campaign", "echo campaign", "Run for the campaign."),
        permission(requests.cascadeA, "ses_group", "echo cascade-a", "First group permission."),
        permission(requests.cascadeB, "ses_group", "echo cascade-b", "Second group permission."),
        permission(requests.otherSession, "ses_other", "echo other-session", "Another session."),
        {
          id: requests.question,
          body: {
            campaign: "c-1",
            machine: "hunt-box-1",
            boot_id: "boot-hunt-box-1",
            session: "ses_question",
            kind: "question",
            questions: [
              {
                header: "Verify question",
                question: "Which choice should be used?",
                options: [
                  { label: "Alpha choice", description: "" },
                  { label: "Beta choice", description: "" },
                ],
                multiple: false,
                custom: false,
              },
            ],
          },
        },
        {
          id: requests.done,
          body: {
            campaign: "c-1",
            machine: "hunt-box-1",
            boot_id: "boot-hunt-box-1",
            session: "ses_done",
            kind: "needs_you",
            detail: "Finish the verification note.",
            task: "verify-task-1",
          },
        },
        {
          id: requests.dismiss,
          body: {
            campaign: "c-1",
            machine: "hunt-box-1",
            boot_id: "boot-hunt-box-1",
            session: "ses_dismiss",
            kind: "needs_you",
            detail: "Dismiss the verification note.",
            task: "verify-task-2",
          },
        },
      ];
      for (const entry of puts) {
        const res = await plugin("/plugin/requests/" + encodeURIComponent(entry.id), "PUT", entry.body);
        expect(res.status === 200 && res.data && res.data.status === "pending", `PUT ${entry.id} status=${res.status} body=${JSON.stringify(res.data)}`);
      }
      const pending = await api("/api/requests?status=pending&limit=1");
      expect(pending.status === 200 && pending.data && pending.data.total === 8, `pending total=${pending.data && pending.data.total}`);
      return "8 pending requests";
    });

    async function navWaitingLinkText() {
      return adminPage.eval(() => {
        const link = [...document.querySelectorAll("[data-nav-link]")].find((el) => __visible(el) && el.getAttribute("href") === "/permissions");
        return link ? __text(link) : "";
      });
    }

    await step("waiting_count_initial", async () => {
      await adminPage.navigate(base + "/");
      await adminPage.waitHeading("Overview");
      const strip = await adminPage.waitFor(
        () => {
          const link = [...document.querySelectorAll("a")].find((el) => __visible(el) && el.getAttribute("href") === "/permissions" && __text(el).includes("requests waiting for you"));
          if (!link) return null;
          const text = __text(link);
          const match = /^8\s+requests waiting for you$/.test(text);
          return match ? text : null;
        },
        [],
        "Overview 8 requests waiting link",
      );
      const nav = await navWaitingLinkText();
      expect(/\b8\b/.test(nav), `nav Permissions count not 8: ${JSON.stringify(nav)}`);
      return `strip="${strip}", nav="${nav}"`;
    });

    await step("permissions_page", async () => {
      await adminPage.navigate(base + "/permissions");
      await adminPage.waitHeading("Permissions");
      await adminPage.waitFor(
        () => [...document.querySelectorAll("main article")].filter(__visible).length === 8,
        [],
        "8 permission cards",
      );
      for (const marker of [
        "echo once",
        "echo campaign",
        "echo cascade-a",
        "echo cascade-b",
        "echo other-session",
        "Which choice should be used?",
        "Finish the verification note.",
        "Dismiss the verification note.",
      ]) {
        expect(await adminPage.isVisible({ cardText: marker }), "missing card for " + marker);
      }
      expect(
        await adminPage.isVisible({ cardText: "echo cascade-a", selector: "button", text: "Refuse +1 other", exact: true }),
        "cascade card missing Refuse +1 other",
      );
      return "8 cards, cascade count shown";
    });

    await step("decision_approve_once", async () => {
      await adminPage.click({ selector: "button", cardText: "echo once", text: "Approve once", exact: true });
      await adminPage.waitCardText("echo once", "Approved once");
      await waitDecision(requests.once, "approved_once");
      return "approved_once";
    });

    let grant = null;
    await step("decision_approve_campaign", async () => {
      await adminPage.click({
        selector: "button",
        cardText: "echo campaign",
        text: "Allow this command for the campaign",
        exact: true,
      });
      await adminPage.waitCardText("echo campaign", "Allowed for the campaign");
      await waitDecision(requests.campaign, "approved_campaign");
      grant = await waitUntil(async () => {
        const detail = await api("/api/campaigns/c-1");
        const grants = detail.data && Array.isArray(detail.data.grants) ? detail.data.grants : [];
        return grants.find((item) => item.target === "echo campaign" && item.tool === "shell") || null;
      }, "grant created");
      return "approved_campaign, grant " + grant.id;
    });

    await step("decision_refuse_cascade", async () => {
      await adminPage.fill(
        { cardText: "echo cascade-a", selector: 'input[aria-label="Message to the agent"]' },
        "Closed with the group refusal.",
      );
      await adminPage.click({ selector: "button", cardText: "echo cascade-a", text: "Refuse +1 other", exact: true });
      await adminPage.waitCardText("echo cascade-a", "Refused");
      await adminPage.waitCardText("echo cascade-b", "Closed");
      await waitDecision(requests.cascadeA, "refused");
      const other = await waitDecision(requests.cascadeB, "refused_with_other");
      expect(other.status === "decided", `cascade other status=${other.status}`);
      const pendingB = await apiRequest(requests.otherSession, "pending");
      expect(pendingB, "permission from another session did not stay pending");
      return "refused cascade closes only the same session";
    });

    await step("decision_answer", async () => {
      await adminPage.click({ cardText: "Which choice should be used?", selector: "label", text: "Beta choice", exact: true });
      await adminPage.waitFor(
        () => {
          const card = __locate({ cardText: "Which choice should be used?" });
          if (!card) return false;
          const button = [...card.querySelectorAll("button")].find((el) => __text(el) === "Answer");
          return Boolean(button && !button.disabled);
        },
        [],
        "Answer enabled",
      );
      await adminPage.click({
        selector: "button",
        cardText: "Which choice should be used?",
        text: "Answer",
        exact: true,
      });
      await adminPage.waitCardText("Which choice should be used?", "Answered");
      await waitDecision(requests.question, "answered");
      return "answered with Beta choice";
    });

    await step("decision_done", async () => {
      await adminPage.fill(
        { cardText: "Finish the verification note.", selector: 'input[aria-label="Message to the agent"]' },
        "Verification note recorded.",
      );
      await adminPage.click({
        selector: "button",
        cardText: "Finish the verification note.",
        text: "Done",
        exact: true,
      });
      await adminPage.waitCardClosed("Finish the verification note.", "Done");
      await waitDecision(requests.done, "done");
      return "done";
    });

    await step("decision_dismiss", async () => {
      await adminPage.click({
        selector: "button",
        cardText: "Dismiss the verification note.",
        text: "Dismiss",
        exact: true,
      });
      await adminPage.waitCardText("Dismiss the verification note.", "Dismissed");
      await waitDecision(requests.dismiss, "refused");
      return "dismissed";
    });

    await step("waiting_count_after", async () => {
      await adminPage.navigate(base + "/");
      await adminPage.waitHeading("Overview");
      const strip = await adminPage.waitFor(
        () => {
          const link = [...document.querySelectorAll("a")].find((el) => __visible(el) && el.getAttribute("href") === "/permissions" && __text(el).includes("request waiting for you"));
          if (!link) return null;
          const text = __text(link);
          return /^1\s+request waiting for you$/.test(text) ? text : null;
        },
        [],
        "Overview 1 request waiting link",
      );
      const nav = await navWaitingLinkText();
      expect(/\b1\b/.test(nav), `nav Permissions count not 1: ${JSON.stringify(nav)}`);
      const pending = await api("/api/requests?status=pending&limit=1");
      expect(pending.data && pending.data.total === 1, `pending total=${pending.data && pending.data.total}`);
      return `strip="${strip}", nav="${nav}"`;
    });

    await step("grant_revoke", async () => {
      await adminPage.navigate(base + "/campaigns/c-1");
      await adminPage.waitHeading("Campaign c-1");
      await adminPage.waitFor(
        () => {
          const section = document.querySelector('section[aria-label="Grants"]');
          return Boolean(section && __text(section).includes("echo campaign"));
        },
        [],
        "grant listed on campaign",
      );
      await adminPage.click({
        selector: 'section[aria-label="Grants"] button',
        text: "Revoke",
        exact: true,
      });
      await waitUntil(async () => {
        const detail = await api("/api/campaigns/c-1");
        return detail.data && Array.isArray(detail.data.grants) && detail.data.grants.length === 0;
      }, "grant revoked");
      await adminPage.waitFor(
        () => !document.querySelector('section[aria-label="Grants"]'),
        [],
        "Grants section removed",
      );
      return "grant " + (grant ? grant.id : "") + " revoked";
    });

    // ----- phone width (same admin profile) -----
    let phonePage;
    await step("phone_campaigns", async () => {
      phonePage = await addPage(adminBrowser, "phone", { width: 390, height: 844, mobile: true });
      await ensureAdminPage(phonePage, "/campaigns", "Campaigns");
      await phonePage.waitCardText("Campaign c-1", "Running");
      const listLayout = await assertNoSideScroll(phonePage, "phone campaigns");
      await phonePage.navigate(base + "/campaigns/c-1");
      await phonePage.waitHeading("Campaign c-1");
      await phonePage.waitFor(
        () => document.body.innerText.includes("Running"),
        [],
        "campaign detail status",
      );
      await phonePage.waitFor(
        () => document.body.innerText.includes("hunt-box-3: model stopped working"),
        [],
        "campaign detail machine stop",
      );
      const detail = await api("/api/campaigns/c-1");
      const limits = detail.data && Array.isArray(detail.data.limits) ? detail.data.limits : [];
      expect(
        !limits.some((item) => item.scope === "fleet" && item.budget === "subagents"),
        "fleet subagents limit present",
      );
      const fleetSubagents = await phonePage.eval(() => {
        const list = document.querySelector('ul[aria-label="Limits"], ul[aria-label="Limits and usage"]');
        if (!list) return false;
        const fleet = [...list.children].find((li) => __text(li).startsWith("Fleet"));
        return Boolean(fleet && __text(fleet).includes("subagents"));
      });
      expect(!fleetSubagents, "fleet subagents meter shown");
      const detailLayout = await assertNoSideScroll(phonePage, "phone campaign detail");
      return listLayout + ", " + detailLayout;
    });

    await step("phone_budgets", async () => {
      await phonePage.navigate(base + "/campaigns/budgets");
      await phonePage.waitHeading("Budgets");
      await phonePage.waitFor(
        () => Boolean(document.getElementById("fleet-tokens") && document.getElementById("machines.hunt-box-1-subagents")),
        [],
        "phone budget fields",
      );
      const value = await phonePage.valueOf({ selector: "#fleet-tokens" });
      expect(value === "2", `phone fleet tokens=${JSON.stringify(value)}`);
      expect(!(await phonePage.isVisible({ selector: "#fleet-subagents" })), "phone fleet subagents field shown");
      const subagents = await phonePage.valueOf({ selector: '[id="machines.hunt-box-1-subagents"]' });
      expect(subagents === "2", `phone machine subagents=${JSON.stringify(subagents)}`);
      const layout = await assertNoSideScroll(phonePage, "phone budgets");
      return layout;
    });

    await step("phone_machines", async () => {
      await phonePage.navigate(base + "/machines");
      await phonePage.waitHeading("Machines");
      for (const name of ["hunt-box-1", "hunt-box-2", "hunt-box-3"]) {
        await phonePage.waitFor(
          (name) => {
            const article = [...document.querySelectorAll("article")].find((el) => el.getAttribute("aria-label") === name);
            return Boolean(article && __visible(article));
          },
          [name],
          "phone machine " + name,
        );
      }
      const noCap = await phonePage.eval(() => {
        const article = [...document.querySelectorAll("article")].find((el) => el.getAttribute("aria-label") === "hunt-box-2");
        return Boolean(article && __text(article).includes("no subagent cap"));
      });
      expect(noCap, "phone hunt-box-2 missing no subagent cap badge");
      expect(
        await phonePage.isVisible({ selector: 'button[aria-label="Configure hunt-box-1"]' }),
        "phone configure button missing for hunt-box-1",
      );
      const cardOnly = await phonePage.eval(() => {
        const article = [...document.querySelectorAll("article")].find((el) => el.getAttribute("aria-label") === "hunt-box-1");
        if (!article) return false;
        return ![...article.querySelectorAll("button")].some((el) => {
          const label = el.getAttribute("aria-label") || "";
          return (
            label.startsWith("Auto accept for ") ||
            label.startsWith("Excluded for ") ||
            label.startsWith("Model for ") ||
            __text(el) === "Resume"
          );
        });
      });
      expect(cardOnly, "phone card still shows controls");

      await phonePage.click({ selector: 'button[aria-label="Configure hunt-box-1"]' });
      await phonePage.waitFor(
        () => {
          const dialog = document.querySelector('[role="dialog"]');
          const title = dialog && dialog.querySelector('[data-slot="dialog-title"]');
          return Boolean(dialog && __visible(dialog) && title && __text(title) === "hunt-box-1");
        },
        [],
        "phone machine dialog hunt-box-1",
      );
      expect(
        await phonePage.isVisible({ selector: '[role="dialog"] button[aria-label="Model for hunt-box-1"]' }),
        "phone dialog model picker missing for hunt-box-1",
      );
      expect(
        await phonePage.isVisible({ selector: '[role="dialog"] button[aria-label="Auto accept for hunt-box-1"]' }),
        "phone dialog auto accept switch missing for hunt-box-1",
      );
      expect(
        await phonePage.isVisible({ selector: '[role="dialog"] button[aria-label="Excluded for hunt-box-1"]' }),
        "phone dialog excluded switch missing for hunt-box-1",
      );
      await phonePage.click({ selector: '[role="dialog"] button[aria-label="Model for hunt-box-1"]' });
      await phonePage.waitFor(
        () => {
          const options = [...document.querySelectorAll('[role="option"]')].filter(__visible);
          return (
            options.length >= 3 &&
            options.every((el) => {
              const rect = el.getBoundingClientRect();
              return rect.left >= 0 && rect.right <= window.innerWidth + 1;
            })
          );
        },
        [],
        "phone model options inside dialog",
      );
      await phonePage.key("Escape", "Escape", 27);
      await phonePage.waitFor(
        () => [...document.querySelectorAll('[role="option"]')].filter(__visible).length === 0,
        [],
        "phone model dropdown closed",
      );
      await phonePage.waitFor(
        () => Boolean(document.querySelector('[role="dialog"]')),
        [],
        "phone dialog still open after dropdown Escape",
      );
      const dialogLayout = await assertNoSideScroll(phonePage, "phone machines dialog");
      await phonePage.click({ selector: '[data-slot="dialog-close"]' });
      await phonePage.waitFor(() => !document.querySelector('[role="dialog"]'), [], "phone dialog closed");
      await phonePage.waitFor(
        () => document.activeElement?.getAttribute("aria-label") === "Configure hunt-box-1",
        [],
        "phone focus returned to Configure hunt-box-1",
      );

      await phonePage.click({ selector: 'button[aria-label="Configure hunt-box-3"]' });
      await phonePage.waitFor(
        () => {
          const dialog = document.querySelector('[role="dialog"]');
          return Boolean(
            dialog &&
              __visible(dialog) &&
              __text(dialog).includes("model stopped working") &&
              __text(dialog).includes("switch failed: model unavailable") &&
              [...dialog.querySelectorAll("button")].some((el) => __text(el) === "Resume"),
          );
        },
        [],
        "phone machine dialog hunt-box-3 stop",
      );
      await phonePage.click({ selector: '[role="dialog"] button', text: "Resume", exact: true });
      await waitUntil(async () => {
        const res = await api("/api/machines");
        const machine = res.data.machines.find((item) => item.name === "hunt-box-3");
        return machine && machine.stop === null;
      }, "hunt-box-3 resumed");
      await phonePage.waitFor(
        () => {
          const dialog = document.querySelector('[role="dialog"]');
          return Boolean(dialog && !__text(dialog).includes("model stopped working"));
        },
        [],
        "phone hunt-box-3 stop cleared in dialog",
      );
      await phonePage.click({ selector: '[data-slot="dialog-close"]' });
      await phonePage.waitFor(() => !document.querySelector('[role="dialog"]'), [], "phone dialog closed after resume");
      await phonePage.waitFor(
        () => {
          const article = [...document.querySelectorAll("article")].find((el) => el.getAttribute("aria-label") === "hunt-box-3");
          return Boolean(article && !__text(article).includes("model stopped working"));
        },
        [],
        "phone hunt-box-3 stop cleared on card",
      );
      const layout = await assertNoSideScroll(phonePage, "phone machines");
      return `${dialogLayout}; ${layout}`;
    });

    await step("phone_permissions", async () => {
      await phonePage.navigate(base + "/permissions");
      await phonePage.waitHeading("Permissions");
      await phonePage.waitFor(
        () => [...document.querySelectorAll("main article")].filter(__visible).length === 1,
        [],
        "phone one pending card",
      );
      expect(await phonePage.isVisible({ cardText: "echo other-session" }), "phone missing other-session card");
      const before = await assertNoSideScroll(phonePage, "phone permissions");
      await phonePage.click({ selector: "button", cardText: "echo other-session", text: "Approve once", exact: true });
      await phonePage.waitCardText("echo other-session", "Approved once");
      await waitDecision(requests.otherSession, "approved_once");
      const pending = await api("/api/requests?status=pending&limit=1");
      expect(pending.data && pending.data.total === 0, `pending total after phone=${pending.data && pending.data.total}`);
      const after = await assertNoSideScroll(phonePage, "phone permissions decided");
      return before + ", " + after;
    });

    // ----- reviewer (separate profile) -----
    let reviewerBrowser;
    let reviewerPage;
    await step("reviewer_login", async () => {
      reviewerBrowser = await startBrowser("chrome-reviewer");
      reviewerPage = await addPage(reviewerBrowser, "reviewer", { width: 1280, height: 800 });
      await reviewerPage.navigate(base + "/");
      await reviewerPage.waitFor(
        () => Boolean(document.querySelector("#login-name") && document.querySelector("#login-password")),
        [],
        "reviewer login form",
      );
      await reviewerPage.fill({ labelText: "Name" }, CLAIMS.reviewerName);
      await reviewerPage.fill({ labelText: "Password" }, CLAIMS.reviewerPassword);
      await reviewerPage.click({ selector: "button", text: "Log in", exact: true });
      await reviewerPage.waitPath("/findings");
      await reviewerPage.waitHeading("My findings");
      return "My findings";
    });

    await step("reviewer_nav", async () => {
      const links = await reviewerPage.eval(() => [...document.querySelectorAll("[data-nav-link]")].filter(__visible).map((el) => __text(el)));
      const expected = ["My findings", "Settings"];
      expect(JSON.stringify(links) === JSON.stringify(expected), `reviewer nav=${JSON.stringify(links)}`);
      for (const label of links) {
        expect(!/campaigns|machines|permissions/i.test(label), `reviewer nav has admin link: ${label}`);
      }
      return JSON.stringify(links);
    });

    await step("reviewer_redirect", async () => {
      const reached = [];
      for (const route of ["/campaigns", "/campaigns/new", "/campaigns/budgets", "/machines", "/permissions"]) {
        await reviewerPage.navigate(base + route);
        await reviewerPage.waitPath("/findings");
        await reviewerPage.waitHeading("My findings");
        const adminHeading = await reviewerPage.eval(() => {
          const text = [...document.querySelectorAll("h1")].filter(__visible).map((el) => __text(el)).join(" ");
          const cards = document.querySelectorAll("main article").length;
          return { text, cards };
        });
        expect(!/Campaigns|Machines|Permissions/i.test(adminHeading.text), `admin heading for ${route}: ${adminHeading.text}`);
        expect(adminHeading.cards === 0, `admin cards shown for ${route}`);
        reached.push(route + " -> /findings");
      }
      return reached.join(", ");
    });

    await step("no_page_errors", async () => {
      expect(errors.length === 0, `page errors: ${JSON.stringify(errors)}`);
      return "no JS or console errors";
    });
  }

  try {
    await run();
  } catch (e) {
    if (!(e instanceof StepError)) {
      assertion("probe", false, normalizeError(e));
      detail(e && e.stack ? e.stack : String(e));
    }
    throw e;
  } finally {
    for (const page of pages) {
      try {
        await page.cdp.send("Target.closeTarget", { targetId: page.targetId });
      } catch {}
    }
    for (const browser of browsers) {
      await stopChrome(browser);
    }
  }
}

async function main() {
  const args = process.argv.slice(2);
  const mode = args[0];
  if (mode === "--check-browser") {
    const [browser, profile] = args.slice(1);
    if (!browser || !profile) {
      console.error("usage: web-probe.mjs --check-browser <browser> <profile-dir>");
      process.exit(2);
    }
    checkBrowser(browser, profile).then(
      () => process.exit(0),
      (error) => {
        console.error(normalizeError(error));
        process.exit(42);
      },
    );
    return;
  }
  if (mode === "--probe") {
    const [base, tokenFile, runDir, browser] = args.slice(1);
    if (!base || !tokenFile || !runDir || !browser) {
      console.error("usage: web-probe.mjs --probe <base> <token-file> <run-dir> <browser>");
      process.exit(2);
    }
    probe({ base, tokenFile, runDir, browserPath: browser }).then(
      () => process.exit(0),
      (error) => {
        console.error(error && error.stack ? error.stack : normalizeError(error));
        process.exit(1);
      },
    );
    return;
  }
  console.error("usage: web-probe.mjs --check-browser <browser> <profile-dir> | --probe <base> <token-file> <run-dir> <browser>");
  process.exit(2);
}

main();
