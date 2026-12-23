import { describe, expect, test } from "bun:test";
import { gen, property } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";

import { pixelBox, snap } from "./device-pixels";

describe("snap", () => {
  test.each([
    [2, 1, 2],
    [2, 1.25, 1.6],
    [2, 1.5, 2],
    [3, 1.25, 3.2],
    [4, 1.25, 4],
    [6, 1.25, 5.6],
    [1, 1.25, 0.8],
    [1, 2, 1],
    [0.1, 1, 1],
  ])("%p px at %p is %p", (px, dpr, css) => {
    expect(snap(px, dpr)).toBeCloseTo(css, 10);
  });

  test("a ratio that is not a positive number counts as 1", () => {
    expect([snap(3, 0), snap(3, Number.NaN)]).toEqual([3, 3]);
  });

  propTest(
    "the result is a whole number of device pixels, at least one, within half a pixel of the wish",
    property(gen.tuple(gen.float64({ min: 0.01, max: 64 }), gen.constantFrom(1, 1.1, 1.25, 1.5, 1.75, 2, 2.625, 3)), ([px, dpr]) => {
      const device = snap(px, dpr) * dpr;
      expect(Math.abs(device - Math.round(device)) < 1e-9, "whole").toBe(true);
      expect(device >= 1 - 1e-9, "at-least-one").toBe(true);
      expect(Math.abs(device - Math.max(1, px * dpr)) <= 0.5 + 1e-9, "nearest").toBe(true);
    }),
  );
});

describe("pixelBox", () => {
  propTest(
    "drawing plus margins is the layout box at any ratio",
    property(gen.tuple(gen.int({ min: 1, max: 8 }), gen.constantFrom(1, 1.25, 1.5, 2, 3)), ([scale, dpr]) => {
      const box = pixelBox(11, 10, scale, dpr);
      expect(box.width + 2 * box.marginX, "width").toBeCloseTo(11 * scale, 9);
      expect(box.height + 2 * box.marginY, "height").toBeCloseTo(10 * scale, 9);
      expect(box.width / 11, "square-cells").toBeCloseTo(box.height / 10, 9);
    }),
  );
});
