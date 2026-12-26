// Runs inside the hidden mermaid frame. Mermaid and its DOM live in this realm,
// where the frame CSP refuses every image, font and network request except local
// data images and the bundled fonts.
import type { MermaidConfig } from "mermaid";

interface RenderRequest {
  type: "render";
  id: number;
  source: string;
  config: MermaidConfig;
}

let mermaidPromise: Promise<typeof import("mermaid").default> | null = null;
let fontsPromise: Promise<void> | null = null;

function waitForFonts(): Promise<void> {
  if (fontsPromise === null) {
    fontsPromise = (async () => {
      try {
        if (typeof document !== "undefined" && document.fonts) {
          const faces = Array.from(document.fonts);
          await Promise.all(faces.map((face) => face.load().catch(() => undefined)));
          await document.fonts.ready;
        }
      } catch {
        // Font loading failure leaves the system stack; it must not stop a diagram.
      }
    })();
  }
  return fontsPromise;
}

function loadMermaid(config: MermaidConfig) {
  if (mermaidPromise === null) {
    mermaidPromise = import("mermaid").then(({ default: mermaid }) => {
      mermaid.initialize(config);
      return mermaid;
    });
  }
  return mermaidPromise;
}

function reply(target: Window | null, origin: string, payload: unknown): void {
  try {
    target?.postMessage(payload, origin === "" || origin === "null" ? "*" : origin);
  } catch {
    // The frame may have been removed while rendering.
  }
}

let queue: Promise<void> = Promise.resolve();
const parent = (self as unknown as Window).parent;

self.addEventListener("message", (event: MessageEvent) => {
  const data = event.data as RenderRequest | null;
  if (!data || data.type !== "render" || typeof data.id !== "number" || typeof data.source !== "string") return;
  if (event.source !== parent) return;
  const target = event.source as Window | null;
  const origin = event.origin;
  const { id, source, config } = data;
  queue = queue.then(async () => {
    try {
      await waitForFonts();
      const mermaid = await loadMermaid(config);
      const { svg } = await mermaid.render(`md-mermaid-${id}`, source);
      reply(target, origin, { type: "rendered", id, svg });
    } catch (error) {
      reply(target, origin, { type: "error", id, message: error instanceof Error ? error.message : String(error) });
    }
  });
});

if (parent && parent !== (self as unknown as Window)) parent.postMessage({ type: "ready" }, "*");
