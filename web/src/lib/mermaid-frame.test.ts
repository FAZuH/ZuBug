// What one failed diagram does to the ones after it. The browser is faked and
// clocks move only when a test says so.
import { afterEach, beforeEach, expect, jest, mock, test } from "bun:test";

import type * as MermaidFrame from "./mermaid-frame";

mock.module("./mermaid-frame-url", () => ({ default: "/assets/mermaid-frame-runtime.js" }));

const ORIGIN = "http://zb.test";

interface RenderRequest {
  id: number;
  source: string;
}

interface FakeFrame {
  style: { cssText: string };
  requests: RenderRequest[];
  contentWindow: { postMessage: (request: RenderRequest) => void };
  setAttribute: () => void;
  remove: () => void;
}

function fakeBrowser() {
  const frames: FakeFrame[] = [];
  let onMessage: (event: unknown) => void = () => undefined;
  const send = (frame: FakeFrame, data: object) => onMessage({ source: frame.contentWindow, origin: ORIGIN, data });
  const window = {
    location: { origin: ORIGIN },
    addEventListener: (_type: string, listener: (event: unknown) => void) => {
      onMessage = listener;
    },
  };
  const document = {
    styleSheets: [],
    body: { append: (frame: FakeFrame) => frames.push(frame) },
    createElement: (): FakeFrame => {
      const requests: RenderRequest[] = [];
      return {
        style: { cssText: "" },
        requests,
        contentWindow: { postMessage: (request) => requests.push(request) },
        setAttribute: () => undefined,
        remove: () => undefined,
      };
    },
  };
  return {
    window,
    document,
    frames,
    ready: (frame: FakeFrame) => send(frame, { type: "ready" }),
    answer: (frame: FakeFrame, svg: string) => send(frame, { type: "rendered", id: frame.requests[frame.requests.length - 1]?.id, svg }),
  };
}

/** Let the frame script import and the render queue run. */
async function settle(): Promise<void> {
  for (let turn = 0; turn < 20; turn++) await new Promise((resolve) => process.nextTick(resolve));
}

async function advance(ms: number): Promise<void> {
  jest.advanceTimersByTime(ms);
  await settle();
}

const outcome = (render: Promise<string>) =>
  render.then(
    (svg) => svg,
    (error: Error) => `failed: ${error.message}`,
  );

const realWindow = globalThis.window;
const realDocument = globalThis.document;
let browser: ReturnType<typeof fakeBrowser>;
let mermaidFrame: typeof MermaidFrame;
let instance = 0;

beforeEach(async () => {
  jest.useFakeTimers();
  browser = fakeBrowser();
  Object.assign(globalThis, { window: browser.window, document: browser.document });
  // The module keeps one frame per page, so each test loads its own copy.
  mermaidFrame = await import(`./mermaid-frame?page=${instance++}`);
});

afterEach(() => {
  jest.useRealTimers();
  Object.assign(globalThis, { window: realWindow, document: realDocument });
});

test("the diagram queued behind a timed out one renders in a fresh frame", async () => {
  const slow = outcome(mermaidFrame.renderMermaidInFrame("flowchart LR\n  slow --> slower"));
  const next = outcome(mermaidFrame.renderMermaidInFrame("flowchart LR\n  recon --> report"));
  await settle();
  browser.ready(browser.frames[0]);
  await settle();

  await advance(mermaidFrame.MERMAID_RENDER_TIMEOUT_MS);
  expect(await slow).toBe("failed: mermaid render timed out");
  expect(browser.frames).toHaveLength(2);
  browser.ready(browser.frames[1]);
  await settle();
  browser.answer(browser.frames[1], "<svg>report</svg>");

  expect(await next).toBe("<svg>report</svg>");
});

test("queued diagrams fail at once, without new frames, when the frame never becomes ready", async () => {
  const renders = ["a --> b", "b --> c", "c --> d"].map((edge) =>
    outcome(mermaidFrame.renderMermaidInFrame(`flowchart LR\n  ${edge}`)),
  );
  await settle();

  await advance(mermaidFrame.MERMAID_FRAME_READY_TIMEOUT_MS);

  expect(await Promise.all(renders)).toEqual(Array(3).fill(expect.stringMatching(/^failed: mermaid frame /)));
  expect(browser.frames).toHaveLength(1);
});

test("a diagram mounted a while after a failed start gets a new frame", async () => {
  const first = outcome(mermaidFrame.renderMermaidInFrame("flowchart LR\n  a --> b"));
  await settle();
  await advance(mermaidFrame.MERMAID_FRAME_READY_TIMEOUT_MS);
  await first;

  await advance(5_000);
  const later = outcome(mermaidFrame.renderMermaidInFrame("flowchart LR\n  b --> c"));
  await settle();
  browser.ready(browser.frames[1]);
  await settle();
  browser.answer(browser.frames[1], "<svg>later</svg>");

  expect(await later).toBe("<svg>later</svg>");
});
