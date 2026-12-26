// Documents hold text written by the attack target.
import { expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import SafeMarkdown from "../components/safe-markdown";

const render = (text: string) => renderToStaticMarkup(createElement(SafeMarkdown, { text }));

/** Element names and attributes that reach the DOM, without the text between them. */
const tags = (html: string) => (html.match(/<[^>]*>/g) ?? []).join("");

test.each([
  "<script>alert(1)</script>",
  '<img src="https://evil.example.net/p.png" onerror="alert(1)">',
  '<iframe src="https://evil.example.net"></iframe>',
  '<svg onload="alert(1)"></svg>',
  '<a href="javascript:alert(1)">x</a>',
  '<style>body{background:url(https://evil.example.net/b)}</style>',
  '<link rel="stylesheet" href="https://evil.example.net/s.css">',
  'text <b onmouseover="alert(1)">inline</b>',
  "![pixel](https://evil.example.net/p.png)",
  "![pixel][r]\n\n[r]: https://evil.example.net/p.png",
  "![](data:image/svg+xml,<svg/>)",
  "[x](javascript:alert(1))",
  "[x](JAVASCRIPT&#58;alert(1))",
  "<javascript:alert(1)>",
  "[x](data:text/html;base64,PHNjcmlwdD4=)",
  "[x](/api/auth/logout)",
  '```js" onload="alert(1)\ncode\n```',
  "| a |\n|---|\n| <img src=x onerror=alert(1)> |",
  "note[^1]\n\n[^1]: <img src=//evil.example.net/f>",
])("nothing runs or loads for %j", (text) => {
  const markup = tags(render(text));
  expect(markup).not.toMatch(/<(script|img|iframe|svg|style|link|video|audio|object|embed|form|base|meta)\b/i);
  expect(markup).not.toMatch(/\s(on\w+|src|srcset|action|style)=/i);
  expect(markup).not.toMatch(/href="(?!https?:|mailto:)/i);
});

test("raw HTML is shown as text", () => {
  expect(render("<script>alert(1)</script>")).toContain("&lt;script&gt;");
});

test("a link says where it goes and gives nothing to the other side", () => {
  const html = render("[your bank](https://evil.example.net/login)");
  expect(html).toContain('href="https://evil.example.net/login"');
  expect(html).toContain('rel="noopener noreferrer"');
  expect(html).toContain("(https://evil.example.net/login)");
});

test("a refused link keeps its words and shows the address", () => {
  const html = render("[open](javascript:alert)");
  expect(html).toContain("open");
  expect(html).toContain("(javascript:alert)");
  expect(tags(html)).not.toContain("<a");
});

test("an image is named, not loaded", () => {
  const html = render("![shot](https://evil.example.net/p.png)");
  expect(html).toContain("image not loaded");
  expect(html).toContain("https://evil.example.net/p.png");
});

test("tables and code are rendered", () => {
  const markup = tags(render("| a |\n|---|\n| 1 |\n\n```bash\ncurl https://app.example.com\n```"));
  expect(markup).toContain("<table");
  expect(markup).toContain("<pre");
});

test("code highlighting adds classes, not attributes", () => {
  const markup = tags(render('```bash\nif true; then echo "hi"; fi\n```'));
  expect(markup).toContain('class="hljs language-bash"');
  expect(markup).toMatch(/class="hljs-keyword"/);
});

test.each([
  '```" ><img src=x onerror=alert(1)>\ncode\n```',
  "```js onload=alert(1)\ncode\n```",
  "```<svg/onload=alert(1)>\ncode\n```",
  "```js\n<script>alert(1)</script>\n```",
  '```mermaid" onclick="alert(1)\nflowchart TD\nA-->B\n```',
  '~~~js"><iframe src=//evil.example.net></iframe>\ncode\n~~~',
])("a hostile code fence language stays inert for %j", (text) => {
  const markup = tags(render(text));
  expect(markup).not.toMatch(/<(script|img|iframe|svg|style|link|video|audio|object|embed|form|base|meta)\b/i);
  expect(markup).not.toMatch(/\s(on\w+|src|srcset|action|style)=/i);
  expect(markup).not.toMatch(/href="(?!https?:|mailto:)/i);
});

test("mermaid shows its source until a diagram renders", () => {
  const html = render("```mermaid\nflowchart TD\n  A --> B\n```");
  expect(tags(html)).toContain("<pre");
  expect(tags(html)).toContain("<code");
  expect(tags(html)).not.toContain("<img");
  expect(html).toContain("flowchart TD");
});

test.each([
  "```mermaid\nflowchart TD\n  A --> B\n  click A \"https://example.invalid/\"\n```",
  '```mermaid\nflowchart TD\n  A@{ img: "http://example.invalid/pixel.png", w: 100, h: 100 }\n```',
  '```mermaid\n%%{init: {"securityLevel":"loose","htmlLabels":true,"themeCSS":"*{background:url(http://example.invalid/x)}"}}%%\nflowchart TD\n  A --> B\n```',
  "```mermaid\n---\nconfig:\n  securityLevel: loose\n  htmlLabels: true\n---\nflowchart TD\n  A --> B\n```",
  "```mermaid\nflowchart TD\n" + "  A --> B\n".repeat(6000) + "```",
])("a hostile mermaid fence stays inert source for %#", (text) => {
  const markup = tags(render(text));
  expect(markup).not.toMatch(/<(script|img|iframe|svg|style|link|video|audio|object|embed|form|base|meta)\b/i);
  expect(markup).not.toMatch(/\s(on\w+|src|srcset|action|style)=/i);
  expect(markup).not.toMatch(/href="(?!https?:|mailto:)/i);
  expect(markup).toContain("<pre");
});

test("heading and footnote ids are unique and prefixed", () => {
  const html = render("# Root\n# Same\n# Same\n# fn-1\n\nnote[^1]\n\n[^1]: def");
  const ids = [...html.matchAll(/\sid="([^"]+)"/g)].map((match) => match[1]);
  expect(ids.length).toBeGreaterThan(0);
  expect(html).not.toMatch(/\sid="(?!md-)/);
  expect(new Set(ids).size).toBe(ids.length);
  expect(html).toContain('id="md-h-same"');
  expect(html).toContain('id="md-h-same-1"');
  expect(html).toContain('id="md-h-fn-1"');
  expect(html).toContain('id="md-fn-1"');
  expect(html).toContain('id="md-footnote-label"');
  expect(html).not.toContain('id="root"');
});

test("a heading link stays inside the document", () => {
  const html = render("[jump](#second)\n\n# Second");
  expect(html).toContain('data-md-target="md-h-second"');
  expect(tags(html)).not.toContain("<a");
  expect(tags(html)).not.toContain('href="#');
});

test("footnote links stay inside the document", () => {
  const html = render("note[^1]\n\n[^1]: def");
  expect(html).toContain('data-md-target="md-fn-1"');
  expect(html).toContain('data-md-target="md-fnref-1"');
  expect(html).toContain('id="md-fnref-1"');
  expect(tags(html)).not.toContain("href=");
});

test("GitHub callouts render with hostile body as text", () => {
  const html = render("> [!WARNING]\n> <script>alert(1)</script> [x](https://example.test/)");
  expect(html).toContain("markdown-alert-warning");
  expect(html).toContain("WARNING");
  expect(html).toContain("&lt;script&gt;");
  expect(tags(html)).not.toContain("<script");
  expect(tags(html)).not.toMatch(/\son\w+=/i);
  expect(tags(html)).not.toMatch(/href="(?!https?:|mailto:)/i);
});
