import { describe, expect, test } from "bun:test";
import { gen, property } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";

import { SPRITE_COLUMNS, SPRITE_ROWS, bugSprite, spritePaths } from "./bug-sprite";

const names = gen.oneOf([gen.string({ maxLength: 60 }), gen.constantFrom("", "x", "hunter-3f2a", "調査エージェント-७", "🐞-bug-hunter")]);

propTest(
  "a name always gives the same bug",
  property(names, (name) => {
    expect(bugSprite(name), "same-name-same-bug").toEqual(bugSprite(name));
    expect(spritePaths(name), "paths-are-cached").toBe(spritePaths(name));
  }),
);

propTest(
  "the body is mirrored and everything stays inside 11 x 10",
  property(names, (name) => {
    const { body, frames } = bugSprite(name);
    expect(body.map((row) => [...row].reverse()), "mirrored").toEqual(body);
    expect([body.length, ...new Set(body.map((row) => row.length))], "body-size").toEqual([SPRITE_ROWS, SPRITE_COLUMNS]);
    const outside = frames.flat().filter(([x, y]) => x < 0 || x >= SPRITE_COLUMNS || y < 0 || y >= SPRITE_ROWS);
    expect(outside, "legs-inside").toEqual([]);
  }),
);

describe("spritePaths", () => {
  test("200 names give many different bugs", () => {
    const shapes = new Set(Array.from({ length: 200 }, (_, i) => JSON.stringify(spritePaths("hunter-" + i.toString(16)))));
    expect(shapes.size).toBeGreaterThan(120);
  });

  test("the two leg frames differ", () => {
    const { legs } = spritePaths("hunter-3f2a");
    expect(legs[0]).not.toBe(legs[1]);
  });

  test("the ghost's rim and inside together are exactly the body", () => {
    const paths = spritePaths("hunter-3f2a");
    const pixels = (d: string) => d.split("z").filter(Boolean).sort();
    expect(pixels(paths.outline + paths.inner)).toEqual(pixels(paths.antennae + paths.solid + paths.shade));
  });
});
