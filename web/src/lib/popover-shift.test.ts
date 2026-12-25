import { describe, expect, test } from "bun:test";

import { popoverShift } from "./popover-shift";

describe("popoverShift", () => {
  test.each([
    ["stays when it fits", { left: 16, width: 256, view: 390 }, 0],
    ["stays when it ends on the margin", { left: 126, width: 256, view: 390 }, 0],
    ["moves left by what would stick out", { left: 176, width: 256, view: 390 }, -50],
    ["stops at the left margin when it cannot fit", { left: 100, width: 400, view: 360 }, -92],
  ])("%s", (_name, { left, width, view }, shift) => {
    expect(popoverShift(left, width, view)).toBe(shift);
  });
});
