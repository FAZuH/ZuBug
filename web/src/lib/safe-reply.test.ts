import { expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import SafeMarkdown from "../components/safe-markdown";

const render = (text: string) =>
  renderToStaticMarkup(createElement(SafeMarkdown, { text, plainLinks: true }));

const tags = (html: string) => (html.match(/<[^>]*>/g) ?? []).join("");

const HOSTILE = [
  "<script>alert(1)</script>",
  '<img src="https://evil.example.net/p.png" onerror="alert(1)">',
  '<iframe src="https://evil.example.net"></iframe>',
  '<svg onload="alert(1)"></svg>',
  '<a href="https://evil.example.net/login">your bank</a>',
  '[open here](https://evil.example.net/login)',
  "https://evil.example.net/bare",
  "[run](javascript:alert(1))",
  "![pixel](https://evil.example.net/p.png)",
].join("\n\n");

test("a reply shows no raw HTML, images or live links", () => {
  const html = render(HOSTILE);
  const markup = tags(html);

  expect(markup).not.toMatch(/<(a|script|img|iframe|svg|style|link|video|audio|object|embed|form|base|meta)\b/i);
  expect(markup).not.toMatch(/\s(on\w+|src|srcset|action|style)=/i);
  expect(html).toContain("&lt;script&gt;");
  expect(html).toContain("image not loaded");
  expect(html).toContain("open here");
  expect(html).toContain("https://evil.example.net/login");
  expect(html).toContain("your bank");
});

test("a reply keeps its words and shows link addresses as plain text", () => {
  const html = render("[see the receipt](https://example.test/receipt)\n\n```js\nconsole.log(1)\n```");

  expect(tags(html)).not.toContain("<a");
  expect(html).toContain("see the receipt");
  expect(html).toContain("https://example.test/receipt");
  expect(tags(html)).toContain("<pre");
});

test("the default SafeMarkdown still allows https links", () => {
  const html = renderToStaticMarkup(createElement(SafeMarkdown, { text: "[x](https://example.test/)" }));

  expect(tags(html)).toContain('href="https://example.test/"');
});
