import { afterAll, beforeAll, expect, test } from "bun:test";
import { navigate, setLeaveGuard } from "./router";

const realWindow = globalThis.window;
const visited: string[] = [];
beforeAll(() => {
  globalThis.window = {
    scrollY: 0,
    location: { href: "http://zb.invalid/a", pathname: "/a", search: "" },
    history: { state: null, replaceState: () => {}, pushState: (_s: unknown, _t: string, url: string) => visited.push(url) },
  } as unknown as Window & typeof globalThis;
});
afterAll(() => {
  globalThis.window = realWindow;
});

test("a leave guard that says no stops navigation until it is removed", () => {
  const remove = setLeaveGuard(() => false);
  navigate("/refused");
  remove();
  navigate("/allowed");
  expect(visited).toEqual(["/allowed"]);
});
