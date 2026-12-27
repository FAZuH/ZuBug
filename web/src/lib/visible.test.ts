import { describe, expect, test } from "bun:test";
import { gen, property } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";

import { pieces, visibleText } from "./visible";

const hidden = (text: string) => ({ kind: "hidden" as const, text });

test.each([
  ["a right-to-left override", "\u202e", "U+202E"],
  ["an isolate", "\u2066", "U+2066"],
  ["a zero width space", "\u200b", "U+200B"],
  ["a byte order mark", "\ufeff", "U+FEFF"],
  ["a no-break space", "\u00a0", "U+00A0"],
  ["an ideographic space", "\u3000", "U+3000"],
  ["a line separator", "\u2028", "U+2028"],
  ["a carriage return", "\r", "U+000D"],
  ["an escape", "\u001b", "U+001B"],
  ["a combining mark", "\u0338", "U+0338"],
  ["a variation selector", "\ufe0f", "U+FE0F"],
  ["a Hangul filler", "\u3164", "U+3164"],
  ["a blank braille pattern", "\u2800", "U+2800"],
  ["a tag character", "\u{e0041}", "U+E0041"],
  ["a lone surrogate", "\ud800", "U+D800"],
  ["a tab", "\t", "U+0009"],
])("in a command %s is spelled out", (_name, char, code) => {
  expect(pieces("a" + char + "b", true)).toEqual([{ kind: "text", text: "a" }, hidden(code), { kind: "text", text: "b" }]);
});

test("spaces and newlines stay as they are, and read-only text keeps its tabs", () => {
  expect(pieces("  printf 'a'\n  done  ", true)).toEqual([{ kind: "text", text: "  printf 'a'\n  done  " }]);
  expect(pieces("a\tb", false)).toEqual([{ kind: "text", text: "a\tb" }]);
});

test("a plain string label spells out what the screen shows", () => {
  expect(visibleText("box\u202e-1")).toBe("boxU+202E-1");
  expect(visibleText("a\tb", true)).toBe("aU+0009b");
});

test("a letter that only looks like an ASCII one is marked in a command", () => {
  expect(pieces("ex\u0430mple.com", true)).toEqual([
    { kind: "text", text: "ex" },
    { kind: "foreign", text: "\u0430" },
    { kind: "text", text: "mple.com" },
  ]);
});

test("read-only text keeps accents and emoji but not reordering characters", () => {
  const prose = "Cafe\u0301 \u26a0\ufe0f \u{1f468}\u200d\u{1f4bb}";
  expect(pieces(prose, false)).toEqual([{ kind: "text", text: prose }]);
  expect(pieces("a\u202eb", false)).toEqual([{ kind: "text", text: "a" }, hidden("U+202E"), { kind: "text", text: "b" }]);
});

const chars = gen.oneOf([
  gen.string({ maxLength: 8 }),
  gen.constantFrom("a", " ", "\n", "\t", "\r", "\u202e", "\u200b", "\u00a0", "\u0301", "\u0430", "\u{e0041}", "\ud800"),
]);
const texts = gen.array(chars, { maxLength: 20 }).map((parts) => parts.join(""));

describe("any command", () => {
  propTest(
    "can be rebuilt from the screen, and its unmarked parts are plain ASCII",
    property(texts, (value) => {
      const shown = pieces(value, true);
      const rebuilt = shown
        .map((p) => (p.kind === "hidden" ? String.fromCodePoint(parseInt(p.text.slice(2), 16)) : p.text))
        .join("");
      expect(rebuilt).toBe(value);
      for (const p of shown) if (p.kind === "text") expect(p.text).toMatch(/^[\x20-\x7e\n]*$/);
    }),
  );
});
