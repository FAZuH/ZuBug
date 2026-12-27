import { expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import { ErrorAlert, ErrorText } from "./shared";

const long = "a".repeat(300);

test("long unbroken error text wraps in shared error renders", () => {
  const text = renderToStaticMarkup(createElement(ErrorText, null, long));
  expect(text).toContain('role="alert"');
  expect(text).toContain("[overflow-wrap:anywhere]");
  expect(text).toContain(long);

  const alert = renderToStaticMarkup(createElement(ErrorAlert, { title: "Couldn't load.", onRetry: () => {} }, long));
  expect(alert).toContain("[overflow-wrap:anywhere]");
  expect(alert).toContain(long);
});
