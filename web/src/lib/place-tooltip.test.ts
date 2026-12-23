import { describe, expect, test } from "bun:test";
import { gen, property } from "@anomaly/tear/pbt";
import { propTest } from "@anomaly/tear/pbt/bun";

import { placeTooltip } from "./place-tooltip";

const view = { width: 1000, height: 600 };
const tip = { width: 200, height: 40 };

describe("placeTooltip", () => {
  test.each([
    ["above and centred", { left: 500, top: 300, width: 20, height: 20 }, { left: 410, top: 254 }],
    ["below when there is no room above", { left: 500, top: 30, width: 20, height: 20 }, { left: 410, top: 56 }],
    ["8 px from the left edge", { left: 0, top: 300, width: 20, height: 20 }, { left: 8, top: 254 }],
    ["8 px from the right edge", { left: 990, top: 300, width: 10, height: 20 }, { left: 792, top: 254 }],
    ["on whole pixels", { left: 500.4, top: 300.7, width: 21, height: 20 }, { left: 411, top: 254 }],
  ])("%s", (_name, anchor, at) => {
    expect(placeTooltip(anchor, tip, view)).toEqual(at);
  });

  test("with room on neither side it takes the larger one and stays in the window", () => {
    expect(placeTooltip({ left: 500, top: 60, width: 20, height: 20 }, { width: 200, height: 90 }, { width: 1000, height: 160 })).toEqual({
      left: 410,
      top: 62,
    });
  });

  const length = gen.float64({ min: 0, max: 1200 });
  propTest(
    "a tooltip that fits the window is inside its margins, on whole pixels",
    property(
      gen.tuple(length, length, gen.int({ min: 10, max: 300 }), gen.int({ min: 10, max: 200 }), gen.int({ min: 320, max: 1200 }), gen.int({ min: 240, max: 900 })),
      ([x, y, width, height, vw, vh]) => {
        const at = placeTooltip({ left: x, top: y, width: 12, height: 12 }, { width, height }, { width: vw, height: vh });
        expect([Number.isInteger(at.left), Number.isInteger(at.top)], "whole").toEqual([true, true]);
        expect(at.left >= 8 && at.left + width <= vw - 8, "inside-x").toBe(true);
        expect(at.top >= 8 && at.top + height <= vh - 8, "inside-y").toBe(true);
      },
    ),
  );
});
