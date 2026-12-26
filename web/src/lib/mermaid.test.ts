// Diagram config and rendered-SVG safety for hostile mermaid input.
import { expect, test } from "bun:test";

import {
  MAX_MERMAID_SOURCE,
  MERMAID_CONFIG,
  SYSTEM_FONT_STACK,
  hasMermaidImageShape,
  mermaidDataUrl,
  mermaidSourceAllowed,
  mermaidSvgSize,
  sanitizeMermaidSvg,
} from "./mermaid";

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

test("a safe diagram SVG keeps its shapes, local references and size", () => {
  const svg =
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 80"><g><path d="M0 0L10 10"/><rect width="120" height="80" fill="url(#grad)"/></g></svg>';
  const clean = sanitizeMermaidSvg(svg);
  expect(clean).toContain("<path");
  expect(clean).toContain('fill="url(#grad)"');
  expect(mermaidSvgSize(clean ?? "")).toEqual({ width: 120, height: 80 });
});

test.each([
  ['flowchart LR\n  A@{ img: "http://example.invalid/pixel.png", w: 60, h: 60 } --> B', true],
  ['flowchart LR\n  A@{ shape: image, img: "//example.invalid/pixel.png" } --> B', true],
  ['flowchart LR\n  A["image: http://example.invalid/"] --> B', false],
  ["flowchart LR\n  A --> B\n  click A \"http://example.invalid/\"", false],
])("an image shape is recognised before mermaid fetches it for %j", (source, unsafe) => {
  expect(hasMermaidImageShape(source)).toBe(unsafe);
});

test("mermaid source allows the size limit and refuses one character over it", () => {
  expect(mermaidSourceAllowed("flowchart LR\n  A --> B")).toBe(true);
  expect(mermaidSourceAllowed("x".repeat(MAX_MERMAID_SOURCE))).toBe(true);
  expect(mermaidSourceAllowed("x".repeat(MAX_MERMAID_SOURCE + 1))).toBe(false);
  expect(mermaidSourceAllowed('flowchart LR\n  A@{ img: "http://example.invalid/pixel.png" } --> B')).toBe(false);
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
])("hostile SVG is stripped of %#", (svg, forbidden) => {
  const clean = sanitizeMermaidSvg(svg);
  expect(clean).not.toBeNull();
  expect(clean ?? "").not.toMatch(forbidden);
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
