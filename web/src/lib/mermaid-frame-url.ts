// Vite emits the hidden frame runtime as its own ES module and exposes its URL.
import frameScriptUrl from "./mermaid-frame-runtime.ts?worker&url";

export default frameScriptUrl;
