import { gen, property } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";
import { describe, expect, test } from "bun:test";
import { applyEdit, splitBom, toLf } from "./line-endings";

const lineGen = gen.constantFrom("", " ", "a", "b", "## Summary", "x\ry", "trailing \r", "é🐞\u2028z", "\ttab");
const endGen = gen.constantFrom("\n", "\r\n");
const fileGen = gen
  .tuple(gen.array(gen.tuple(lineGen, endGen), { minLength: 0, maxLength: 12 }), lineGen)
  .map(([lines, last]) => lines.map(([text, end]) => text + end).join("") + last);

propTest(
  "an unchanged document keeps every byte",
  property(fileGen, (file) => {
    expect(applyEdit(file, toLf(file))).toBe(file);
  }),
);

// What an editor can hold: no line ends in a carriage return.
const editedGen = gen.array(gen.constantFrom("", "a", "b", "x\ry", "new line"), { maxLength: 12 }).map((l) => l.join("\n"));

propTest(
  "the result reads back as the edited text",
  property(gen.tuple(fileGen, editedGen), ([file, edited]) => {
    expect(toLf(applyEdit(file, edited))).toBe(toLf(edited));
  }),
);

propTest(
  "appending a line leaves every earlier byte alone",
  property(fileGen, (file) => {
    expect(applyEdit(file, toLf(file) + "\nadded").startsWith(file)).toBe(true);
  }),
);

describe("mixed line endings", () => {
  const mixed = "one\r\ntwo\nthree\r\nfour\nfive";

  test.each([
    ["changing one line", "one\ntwo\nTHREE\nfour\nfive", "one\r\ntwo\nTHREE\r\nfour\nfive"],
    ["changing two separate lines", "ONE\ntwo\nthree\nFOUR\nfive", "ONE\r\ntwo\nthree\r\nFOUR\nfive"],
    ["removing a line", "one\nthree\nfour\nfive", "one\r\nthree\r\nfour\nfive"],
    ["changing nothing but the last line", "one\ntwo\nthree\nfour\nfive!", "one\r\ntwo\nthree\r\nfour\nfive!"],
  ])("%s keeps the endings of the other lines", (_name, edited, expected) => {
    expect(applyEdit(mixed, edited)).toBe(expected);
  });

  test("separate edits in a large file keep the endings between them", () => {
    const file = Array.from({ length: 6000 }, (_, i) => `line ${i}` + (i % 2 ? "\n" : "\r\n")).join("");
    const edited = toLf(file).replace("line 1\n", "first\n").replace("line 5998\n", "last\n");
    expect(applyEdit(file, edited)).toBe(file.replace("line 1\n", "first\n").replace("line 5998\r\n", "last\r\n"));
  });
});

test("a new line in a CRLF file ends in CRLF", () => {
  expect(applyEdit("a\r\nb\r\n", "a\nnew\nb\n")).toBe("a\r\nnew\r\nb\r\n");
});

test("removing the final newline is kept", () => {
  expect(applyEdit("a\r\nb\r\n", "a\nb")).toBe("a\r\nb");
});

test.each([
  ["\uFEFFa\r\n", "\uFEFF", "a\r\n"],
  ["a", "", "a"],
  ["", "", ""],
])("splits the byte-order mark off %j", (raw, bom, body) => {
  expect(splitBom(raw)).toEqual({ bom, body });
});
