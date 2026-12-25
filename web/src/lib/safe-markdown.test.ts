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
