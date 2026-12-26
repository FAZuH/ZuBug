// Diagram config and rendered-SVG safety for hostile mermaid input.
import { expect, test } from "bun:test";
import mermaid from "mermaid";

import {
  MAX_MERMAID_SOURCE,
  MERMAID_CONFIG,
  SYSTEM_FONT_STACK,
  mermaidDataUrl,
  mermaidSvgSize,
  sanitizeMermaidSvg,
} from "./mermaid";
import { MERMAID_FRAME_CSP, mermaidFrameDocument } from "./mermaid-frame-doc";

mermaid.initialize(MERMAID_CONFIG);

test("mermaid fixes security-sensitive keys and denies directives from changing them", () => {
  expect(MERMAID_CONFIG.securityLevel).toBe("strict");
  expect(MERMAID_CONFIG.startOnLoad).toBe(false);
  expect(MERMAID_CONFIG.htmlLabels).toBe(false);
  expect(MERMAID_CONFIG.suppressErrorRendering).toBe(true);
  expect(MERMAID_CONFIG.fontFamily).toBe(SYSTEM_FONT_STACK);
  expect(MERMAID_CONFIG.maxTextSize).toBe(MAX_MERMAID_SOURCE);
  expect(MERMAID_CONFIG.secure).toEqual(
    expect.arrayContaining([
      "secure",
      "securityLevel",
      "startOnLoad",
      "htmlLabels",
      "fontFamily",
      "suppressErrorRendering",
      "themeCSS",
      "maxTextSize",
      "maxEdges",
    ]),
  );
});

test("the hidden mermaid frame gets a stricter document policy before its script", () => {
  expect(MERMAID_FRAME_CSP).toContain("default-src 'none'");
  expect(MERMAID_FRAME_CSP).toContain("script-src 'self'");
  expect(MERMAID_FRAME_CSP).toContain("img-src data:");
  const doc = mermaidFrameDocument("@font-face{font-family:X;src:url(/a.woff2)}", '/assets/frame.js?a="b"');
  const meta = doc.indexOf('http-equiv="Content-Security-Policy"');
  const script = doc.indexOf("<script");
  expect(meta).toBeGreaterThan(-1);
  expect(script).toBeGreaterThan(meta);
  expect(doc).toContain("&quot;b&quot;");
});

test("a safe diagram SVG keeps its shapes, local references and size", () => {
  const svg =
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 80"><g><path d="M0 0L10 10"/><rect width="120" height="80" fill="url(#grad)"/></g></svg>';
  const clean = sanitizeMermaidSvg(svg);
  expect(clean).toContain("<path");
  expect(clean).toContain('fill="url(#grad)"');
  expect(mermaidSvgSize(clean ?? "")).toEqual({ width: 120, height: 80 });
});

test("a linked node keeps its layout attributes when the link is removed", () => {
  const svg =
    '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 200 160"><g class="nodes"><a xlink:href="https://example.invalid/clicked" href="javascript:alert(1)" target="_blank" rel="noopener" data-look="classic" transform="translate(20 30)" class="clickable" style="cursor:pointer"><g class="node" id="source-node"><rect width="80" height="40"/><text>Source node</text></g></a></g></svg>';
  const clean = sanitizeMermaidSvg(svg);
  expect(clean).not.toBeNull();
  expect(clean).toContain('transform="translate(20 30)"');
  expect(clean).toContain('class="clickable"');
  expect(clean).toContain('data-look="classic"');
  expect(clean).toContain('id="source-node"');
  expect(clean).not.toMatch(/<a\b|xlink:href|href=|target=|rel=/i);
});

test("a foreignObject label keeps safe text and attributes", () => {
  const svg =
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 60"><switch><foreignObject x="10" y="10" width="80" height="30"><div xmlns="http://www.w3.org/1999/xhtml" class="label" style="text-align: center">Start</div></foreignObject><text x="50" y="25">Start</text></switch></svg>';
  const clean = sanitizeMermaidSvg(svg);
  expect(clean).toContain("<foreignObject");
  expect(clean).toContain('x="10"');
  expect(clean).toContain('class="label"');
  expect(clean).toContain("Start");
  expect(clean).not.toMatch(/<script|<img|\son\w+=|href=/i);
});

test.each([
  [
    '<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script><rect width="1"/></svg>',
    /script|alert/i,
  ],
  [
    '<svg xmlns="http://www.w3.org/2000/svg"><g onclick="alert(1)" onload="x"><path d="M0 0"/></g></svg>',
    /on(click|load)\s*=/i,
  ],
  [
    '<svg xmlns="http://www.w3.org/2000/svg"><a href="https://example.invalid/"><text>link</text></a></svg>',
    /<a\b|href=/i,
  ],
  [
    '<svg xmlns="http://www.w3.org/2000/svg"><image href="http://example.invalid/pixel.png" width="10" height="10"/><rect/></svg>',
    /image|example\.invalid/i,
  ],
  [
    '<svg xmlns="http://www.w3.org/2000/svg"><foreignObject><body xmlns="http://www.w3.org/1999/xhtml"><img src="http://example.invalid/x"></body></foreignObject></svg>',
    /foreignobject|img|example\.invalid/i,
  ],
  [
    '<svg xmlns="http://www.w3.org/2000/svg"><style>.a{background:url(http://example.invalid/x.png)}@import "https://example.invalid/s.css";</style><rect/></svg>',
    /example\.invalid|@import/i,
  ],
  [
    '<svg xmlns="http://www.w3.org/2000/svg"><rect style="background:url(http://example.invalid/x)" width="1"/></svg>',
    /example\.invalid/i,
  ],
  [
    '<svg xmlns="http://www.w3.org/2000/svg"><rect style="background:&#117;rl(http://example.invalid/x)" width="1"/></svg>',
    /example\.invalid/i,
  ],
  [
    '<svg xmlns="http://www.w3.org/2000/svg"><rect style="background:\\75 rl(http://example.invalid/x)" width="1"/></svg>',
    /example\.invalid/i,
  ],
  [
    '<svg xmlns="http://www.w3.org/2000/svg"><style>.a{background:&#117;rl(http://example.invalid/x.png)}@import "https://example.invalid/s.css";</style><rect/></svg>',
    /example\.invalid|@import/i,
  ],
  [
    '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><rect xlink:onload="alert(1)" foo:onclick="alert(1)" width="1"/></svg>',
    /xlink:on|onclick|onload/i,
  ],
])("hostile SVG is stripped of %#", (svg, forbidden) => {
  const clean = sanitizeMermaidSvg(svg);
  expect(clean).not.toBeNull();
  expect(clean ?? "").not.toMatch(forbidden);
});

test("obfuscated style and namespaced event attributes are rejected", () => {
  const clean = sanitizeMermaidSvg(
    '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><rect style="background:&#117;rl(http://example.invalid/x)" xlink:onload="alert(1)" width="1"/></svg>',
  );
  expect(clean).not.toBeNull();
  expect(clean).not.toMatch(/example\.invalid|xlink:on|onload|style=/i);
});

test("a mermaid data URL only carries a sanitized SVG image", () => {
  const url = mermaidDataUrl(
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><script>alert(1)</script><rect/></svg>',
  );
  expect(url).toMatch(/^data:image\/svg\+xml/);
  expect(decodeURIComponent(url?.split(",")[1] ?? "")).not.toMatch(/<script/i);
});

test("a non-SVG, oversized or malformed diagram is refused", () => {
  expect(sanitizeMermaidSvg("<div>not svg</div>")).toBeNull();
  expect(sanitizeMermaidSvg(`<svg>${"x".repeat(4_000_001)}</svg>`)).toBeNull();
  expect(sanitizeMermaidSvg('<svg xmlns="http://www.w3.org/2000/svg"><g></svg>')).toBeNull();
});
