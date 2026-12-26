// Diagram config and rendered-SVG safety for hostile mermaid input.
import { expect, test } from "bun:test";
import mermaid from "mermaid";

import {
  MAX_MERMAID_SOURCE,
  MERMAID_CONFIG,
  SYSTEM_FONT_STACK,
  mermaidDataUrl,
  mermaidModelLoadsResource,
  mermaidSourceAllowed,
  mermaidSourceLoadsResource,
  mermaidSvgSize,
  mermaidTextLoadsResource,
  sanitizeMermaidSvg,
} from "./mermaid";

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

const IMAGE_MODEL_CASES: [string, string][] = [
  ["quoted key", 'flowchart LR\n  A@{"img": "http://example.invalid/pixel.png", "w": 20, "h": 20} --> B'],
  ["brace in label", 'flowchart LR\n  A@{ label: "x } y", img: "http://example.invalid/pixel.png", w: 20, h: 20 } --> B'],
  ["hex escape key", 'flowchart LR\n  A@{"\\x69mg": "http://example.invalid/pixel.png", "w": 20, "h": 20} --> B'],
  ["unicode escape key", 'flowchart LR\n  A@{"im\\u0067": "http://example.invalid/pixel.png", "w": 20, "h": 20} --> B'],
  ["yaml anchor", 'flowchart LR\n  A@{ img: &pix "http://example.invalid/pixel.png", w: 20, h: 20 } --> B'],
  ["multiline metadata", 'flowchart LR\n  A@{\nimg: "http://example.invalid/pixel.png"\nw: 20\nh: 20\n} --> B'],
  ["yaml tag", 'flowchart LR\n  A@{ img: !!str "http://example.invalid/pixel.png" } --> B'],
];

test.each(IMAGE_MODEL_CASES)("mermaid parsed model refuses image source for %s", async (_name, source) => {
  const diagram = await mermaid.mermaidAPI.getDiagramFromText(source);
  expect(mermaidModelLoadsResource(diagram.db)).toBe(true);
});

test.each([
  [
    "click link",
    'flowchart LR\n  A --> B\n  click A "http://example.invalid/clicked"',
  ],
  ["plain graph", "flowchart LR\n  A --> B"],
])("mermaid parsed model allows diagram without images for %s", async (_name, source) => {
  const diagram = await mermaid.mermaidAPI.getDiagramFromText(source);
  expect(mermaidModelLoadsResource(diagram.db)).toBe(false);
});

test("model guard allows label text that names an image", () => {
  const db = { vertices: new Map([["A", { text: "image: http://example.invalid/" }]]) };
  expect(mermaidModelLoadsResource(db)).toBe(false);
});

test("model guard refuses remote sequence participant icons but allows embedded ones", () => {
  const actor = (icon: string) => ({ state: { records: { actors: new Map([["A", { properties: { icon } }]]) } } });
  expect(mermaidModelLoadsResource(actor("http://example.invalid/seq.png"))).toBe(true);
  expect(mermaidModelLoadsResource(actor("//example.invalid/seq.png"))).toBe(true);
  expect(mermaidModelLoadsResource(actor("@local"))).toBe(false);
});

test.each([
  ["architecture icon text", { nodes: new Map([["db", { iconText: "<img src='http://example.invalid/arch.png'>" }]]) }, true],
  [
    "class math label",
    { classes: { A: { label: "$$x$$ <img src='http://example.invalid/class.png'>" } } },
    true,
  ],
  ["entity obfuscated icon text", { nodes: new Map([["db", { iconText: "&#60;img src='http://example.invalid/arch.png'&#62;" }]]) }, true],
  [
    "style url label",
    { nodes: new Map([["db", { iconText: "<span style='background:url(http://example.invalid/style.png)'>x</span>" }]]) },
    true,
  ],
  ["local gradient label", { nodes: new Map([["db", { iconText: "<span style='fill:url(#grad)'>x</span>" }]]) }, false],
])("model guard checks dangerous label HTML for %s", (_name, db, unsafe) => {
  expect(mermaidModelLoadsResource(db)).toBe(unsafe);
});

test("eventmodeling source with loading HTML or CSS is refused", () => {
  expect(mermaidSourceLoadsResource('eventmodeling\ndata Foo {\n<img src="http://example.invalid/em.png">\n}\n')).toBe(true);
  expect(mermaidSourceLoadsResource('eventmodeling\ndata Foo {\n<span style="background:url(http://example.invalid/em.png)">x</span>\n}\n')).toBe(true);
  expect(mermaidSourceLoadsResource("eventmodeling\n  tf 01 evt Start")).toBe(false);
});

test("mermaid source allows the size limit and refuses one character over it", () => {
  expect(mermaidSourceAllowed("flowchart LR\n  A --> B")).toBe(true);
  expect(mermaidSourceAllowed("x".repeat(MAX_MERMAID_SOURCE))).toBe(true);
  expect(mermaidSourceAllowed("x".repeat(MAX_MERMAID_SOURCE + 1))).toBe(false);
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

test("model text check ignores local CSS url references", () => {
  expect(mermaidTextLoadsResource('<span style="fill:url(#grad)">x</span>')).toBe(false);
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
