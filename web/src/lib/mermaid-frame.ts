// One hidden iframe document, reused for every diagram on the page. Mermaid is
// loaded inside that realm; only the SVG string crosses back to the app.
import { mermaidFrameDocument } from "./mermaid-frame-doc";
import { MAX_MERMAID_SOURCE, MERMAID_CONFIG } from "./mermaid";

export const MERMAID_FRAME_READY_TIMEOUT_MS = 10_000;
export const MERMAID_RENDER_TIMEOUT_MS = 10_000;
const FRAME_RETRY_DELAY_MS = 5_000;

interface PendingRender {
  resolve: (svg: string) => void;
  reject: (error: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}

let frame: HTMLIFrameElement | null = null;
let frameCreation: Promise<void> | null = null;
let frameScriptUrl: Promise<string> | null = null;
let readyPromise: Promise<void> | null = null;
let resolveReady: (() => void) | null = null;
let readyTimer: ReturnType<typeof setTimeout> | null = null;
let listenerInstalled = false;
let nextRenderId = 1;
let renderQueue: Promise<unknown> = Promise.resolve();
let frameFailure: { at: number; error: Error } | null = null;
const pendingRenders = new Map<number, PendingRender>();

function clearReadyTimer(): void {
  if (readyTimer !== null) {
    clearTimeout(readyTimer);
    readyTimer = null;
  }
}

function resetFrame(error = new Error("mermaid frame reset")): void {
  clearReadyTimer();
  for (const entry of pendingRenders.values()) {
    clearTimeout(entry.timer);
    entry.reject(error);
  }
  pendingRenders.clear();
  resolveReady?.();
  resolveReady = null;
  frame?.remove();
  frame = null;
  readyPromise = null;
}

// Only a frame that cannot start holds off the next one; a slow diagram fails alone.
function failFrameStart(error: Error): void {
  frameFailure = { at: Date.now(), error };
  resetFrame(error);
}

function onMessage(event: MessageEvent): void {
  if (!frame || event.source !== frame.contentWindow) return;
  if (window.location.origin !== "null" && event.origin !== window.location.origin) return;
  const data = event.data as
    | { type?: string; id?: number; svg?: string; message?: string }
    | null
    | undefined;
  if (!data || typeof data !== "object") return;
  if (data.type === "ready") {
    clearReadyTimer();
    frameFailure = null;
    resolveReady?.();
    resolveReady = null;
    return;
  }
  if (typeof data.id !== "number") return;
  const entry = pendingRenders.get(data.id);
  if (!entry) return;
  pendingRenders.delete(data.id);
  clearTimeout(entry.timer);
  if (data.type === "rendered" && typeof data.svg === "string") {
    entry.resolve(data.svg);
  } else {
    entry.reject(new Error(typeof data.message === "string" ? data.message : "mermaid render failed"));
  }
}

function installListener(): void {
  if (listenerInstalled) return;
  listenerInstalled = true;
  window.addEventListener("message", onMessage);
}

function fontCss(): string {
  const rules: string[] = [];
  for (const sheet of Array.from(document.styleSheets)) {
    let list: CSSRuleList | null = null;
    try {
      list = sheet.cssRules;
    } catch {
      continue;
    }
    if (!list) continue;
    for (const rule of Array.from(list)) {
      if (!rule.cssText.startsWith("@font-face")) continue;
      rules.push(
        rule.cssText.replace(/url\(([^)]+)\)/g, (match, raw: string) => {
          const url = raw.trim().replace(/^["']|["']$/g, "");
          try {
            return `url("${new URL(url, document.baseURI).href}")`;
          } catch {
            return match;
          }
        }),
      );
    }
  }
  return rules.join("\n");
}

function loadFrameScriptUrl(): Promise<string> {
  if (frameScriptUrl === null) {
    frameScriptUrl = import("./mermaid-frame-url").then(
      (module) => module.default,
      (error: unknown) => {
        frameScriptUrl = null;
        throw error;
      },
    );
  }
  return frameScriptUrl;
}

function createFrame(): Promise<void> {
  const iframe = document.createElement("iframe");
  iframe.setAttribute("aria-hidden", "true");
  iframe.tabIndex = -1;
  iframe.style.cssText =
    "position:fixed;left:-100000px;top:0;width:1280px;height:800px;border:0;opacity:0;pointer-events:none;z-index:-1";
  frame = iframe;
  readyPromise = new Promise<void>((resolve) => {
    resolveReady = resolve;
  });
  readyTimer = setTimeout(() => {
    if (frame === iframe) failFrameStart(new Error("mermaid frame did not become ready"));
  }, MERMAID_FRAME_READY_TIMEOUT_MS);
  return loadFrameScriptUrl().then(
    (scriptUrl) => {
      if (frame !== iframe) return;
      iframe.srcdoc = mermaidFrameDocument(fontCss(), scriptUrl);
      document.body.append(iframe);
    },
    (error: unknown) => {
      if (frame === iframe) failFrameStart(new Error("mermaid frame script did not load"));
      throw error;
    },
  );
}

async function ensureFrame(): Promise<HTMLIFrameElement> {
  if (frameFailure) {
    if (Date.now() - frameFailure.at < FRAME_RETRY_DELAY_MS) throw frameFailure.error;
    frameFailure = null;
  }
  installListener();
  if (!frame) {
    if (frameCreation === null) {
      frameCreation = createFrame().finally(() => {
        frameCreation = null;
      });
    }
    await frameCreation;
  }
  const current = frame;
  if (!current || !readyPromise) throw new Error("mermaid frame unavailable");
  await readyPromise;
  if (frame !== current) throw new Error("mermaid frame unavailable");
  return current;
}

async function renderOnce(source: string): Promise<string> {
  if (typeof window === "undefined" || typeof document === "undefined") {
    throw new Error("mermaid frame needs a browser");
  }
  const targetFrame = await ensureFrame();
  const id = nextRenderId++;
  return new Promise<string>((resolve, reject) => {
    const timer = setTimeout(() => {
      const entry = pendingRenders.get(id);
      if (!entry) return;
      pendingRenders.delete(id);
      clearTimeout(entry.timer);
      resetFrame(new Error("mermaid render timed out"));
      entry.reject(new Error("mermaid render timed out"));
    }, MERMAID_RENDER_TIMEOUT_MS);
    pendingRenders.set(id, { resolve, reject, timer });
    const target = targetFrame.contentWindow;
    if (!target) {
      clearTimeout(timer);
      pendingRenders.delete(id);
      reject(new Error("mermaid frame window unavailable"));
      return;
    }
    const origin = window.location.origin === "null" ? "*" : window.location.origin;
    try {
      target.postMessage({ type: "render", id, source, config: MERMAID_CONFIG }, origin);
    } catch (error) {
      clearTimeout(timer);
      pendingRenders.delete(id);
      reject(error instanceof Error ? error : new Error(String(error)));
    }
  });
}

export function renderMermaidInFrame(source: string): Promise<string> {
  if (source.length > MAX_MERMAID_SOURCE) return Promise.reject(new Error("mermaid source too long"));
  const run = () => renderOnce(source);
  const result = renderQueue.then(run, run);
  renderQueue = result.then(
    () => undefined,
    () => undefined,
  );
  return result;
}
