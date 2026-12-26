
import path from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

const __dirname = path.dirname(fileURLToPath(import.meta.url));

// Dev only: proxy API calls to a running zb serve (loopback by default)
// instead of baking a backend origin into the bundle. changeOrigin stays
// off so the proxied Host matches the browser Origin (zb serve checks it).
const serveTarget = process.env.ZUBUG_SERVE_PROXY_TARGET ?? "http://127.0.0.1:7700";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "./src"),
    },
  },
  build: {
    // Embedded into the zb binary (crates/cli/web-dist) by rust-embed.
    outDir: path.resolve(__dirname, "../crates/cli/web-dist"),
    emptyOutDir: true,
  },
  worker: {
    // The hidden mermaid frame loads its worker entry as an ES module.
    format: "es",
  },
  server: {
    proxy: {
      "/api": { target: serveTarget },
      "/board": { target: serveTarget },
    },
  },
});
