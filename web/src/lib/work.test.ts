import { describe, expect, test } from "bun:test";

import { claimedWork } from "./test-work";
import { expireWork } from "./work";

const FETCHED = Date.parse("2026-12-23T12:00:00Z");

describe("expireWork", () => {
  const held = [claimedWork("#4", "hunter-3f2a", FETCHED + 60_000)];

  test("keeps the same array while every lease holds", () => {
    expect(expireWork(held, FETCHED + 59_000)).toBe(held);
  });

  test("turns an ended lease back into ready work", () => {
    const [item] = expireWork(held, FETCHED + 60_000);
    expect([item.state, item.reason, item.holder]).toEqual(["ready", "lease ended", null]);
    expect(item.lapsed).toEqual({ agent: "hunter-3f2a", at: FETCHED + 60_000 });
  });
});
