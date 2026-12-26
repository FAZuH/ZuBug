// The hidden mermaid frame document is inert except for its own script module,
// inline styles, data images and bundled fonts. It sits on top of the app policy.
export const MERMAID_FRAME_CSP =
  "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; img-src data:; font-src data: 'self'; connect-src 'none'; media-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

function escapeAttr(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/"/g, "&quot;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");
}

export function mermaidFrameDocument(fontCss: string, scriptUrl: string): string {
  const fonts = fontCss.trim() ? `<style>${fontCss.replace(/<\/style/gi, "")}</style>` : "";
  return [
    "<!doctype html><html><head>",
    '<meta charset="utf-8">',
    `<meta http-equiv="Content-Security-Policy" content="${escapeAttr(MERMAID_FRAME_CSP)}">`,
    "<style>html,body{margin:0;padding:0;background:transparent}</style>",
    fonts,
    "</head><body>",
    `<script type="module" src="${escapeAttr(scriptUrl)}"></script>`,
    "</body></html>",
  ].join("");
}
