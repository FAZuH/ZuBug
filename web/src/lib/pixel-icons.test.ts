import { expect, test } from "bun:test";

import { ICON_ROWS, iconPath, type IconName } from "./pixel-icons";

const names = Object.keys(ICON_ROWS) as IconName[];

test.each(names)("%s is drawn on a 9 x 9 grid", (name) => {
  expect(ICON_ROWS[name].join("\n")).toMatch(/^([.#]{9}\n){8}[.#]{9}$/);
});

test("no two icons look the same", () => {
  expect(new Set(names.map(iconPath)).size).toBe(names.length);
});

test("a path covers each run of lit cells once", () => {
  expect(iconPath("pause").startsWith("M1 1h2v1h-2zM6 1h2v1h-2z")).toBe(true);
});
