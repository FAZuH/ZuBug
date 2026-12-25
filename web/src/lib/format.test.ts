import { describe, expect, test } from "bun:test";

import { ago, clock, plural, reopensIn, timeLeft, updatedLabel } from "./format";

const S = 1000;
const MIN = 60 * S;
const H = 60 * MIN;

describe("ago", () => {
  test.each([
    [-5 * S, "0 s"],
    [0, "0 s"],
    [999, "0 s"],
    [59 * S, "59 s"],
    [60 * S, "1 min"],
    [59 * MIN, "59 min"],
    [H, "1 h"],
    [24 * H - 1, "23 h"],
    [24 * H, "1 d"],
    [Number.NaN, "0 s"],
  ])("%p ms -> %s", (ms, text) => {
    expect(ago(ms)).toBe(text);
  });
});

describe("reopensIn", () => {
  test.each([
    [-MIN, "reopens soon"],
    [0, "reopens soon"],
    [59 * S, "reopens in under 1 min"],
    [45 * MIN, "reopens in 45 min"],
    [5 * H + 20 * MIN, "reopens in 5 h 20 min"],
    [24 * H - MIN, "reopens in 23 h 59 min"],
    [24 * H, "reopens in 1 d"],
    [25 * H, "reopens in 1 d"],
    // A block of 3 days, a minute after it was made.
    [72 * H - MIN, "reopens in 3 d"],
  ])("%p ms -> %s", (ms, text) => {
    expect(reopensIn(ms)).toBe(text);
  });
});

describe("timeLeft", () => {
  test.each([
    [-MIN, "under 1 min"],
    [0, "under 1 min"],
    [59 * S, "under 1 min"],
    [60 * S, "1 min"],
    [59 * MIN, "59 min"],
    [H, "1 h"],
    [80 * MIN, "1 h 20 min"],
    [24 * H, "24 h"],
  ])("%p ms -> %s", (ms, text) => {
    expect(timeLeft(ms)).toBe(text);
  });
});

test("clock is the local time of day with two digits each", () => {
  expect([clock(new Date(2026, 11, 23, 6, 5).getTime()), clock(new Date(2026, 11, 23, 16, 20).getTime())]).toEqual(["06:05", "16:20"]);
});

test.each([
  [0, "0 agents"],
  [1, "1 agent"],
  [2, "2 agents"],
])("plural of %i", (n, text) => {
  expect(plural(n, "agent", "agents")).toBe(text);
});

test.each([
  [-5 * S, "Updated just now"],
  [0, "Updated just now"],
  [15 * S - 1, "Updated just now"],
  [15 * S, "Updated 15 s ago"],
  [2 * MIN, "Updated 2 min ago"],
])("updatedLabel(%p)", (ms, text) => {
  expect(updatedLabel(ms)).toBe(text);
});
