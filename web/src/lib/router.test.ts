import { afterAll, beforeAll, expect, test } from "bun:test";
import {
  dismissHistoryMarker,
  hasHistoryMarker,
  navigate,
  parseRoute,
  pushHistoryMarker,
  setLeaveGuard,
} from "./router";

const realWindow = globalThis.window;
const visited: string[] = [];
let entries: { url: string; state: unknown }[] = [];
let index = 0;

function reset(url: string, before = 0) {
  entries = [
    ...Array.from({ length: before }, (_, i) => ({ url: "http://zb.invalid/page-" + i, state: null })),
    { url, state: null },
  ];
  index = entries.length - 1;
  visited.length = 0;
}

const here = () => entries[index];

beforeAll(() => {
  globalThis.window = {
    scrollY: 0,
    get location() {
      const url = new URL(here().url);
      return { href: url.href, pathname: url.pathname, search: url.search };
    },
    history: {
      get state() {
        return here().state;
      },
      get length() {
        return entries.length;
      },
      replaceState: (state: unknown, _title: string, url: string) => {
        const next = new URL(url, "http://zb.invalid");
        here().url = next.href;
        here().state = state;
      },
      pushState: (state: unknown, _title: string, url: string) => {
        const next = new URL(url, "http://zb.invalid");
        entries.splice(index + 1);
        entries.push({ url: next.href, state });
        index = entries.length - 1;
        visited.push(next.pathname + next.search);
      },
      back: () => {
        if (index > 0) index--;
      },
    },
  } as unknown as Window & typeof globalThis;
});
afterAll(() => {
  globalThis.window = realWindow;
});

test("a leave guard that says no stops navigation until it is removed", () => {
  reset("http://zb.invalid/a");
  const remove = setLeaveGuard(() => false);
  navigate("/refused");
  remove();
  navigate("/allowed");
  expect(visited).toEqual(["/allowed"]);
});

test("Back closes the drawer on the first history entry and keeps the page filters", () => {
  reset("http://zb.invalid/findings?severity=high");
  pushHistoryMarker();
  expect([hasHistoryMarker(), entries.length]).toEqual([true, 2]);
  window.history.back();
  expect([hasHistoryMarker(), window.location.pathname + window.location.search]).toEqual([
    false,
    "/findings?severity=high",
  ]);
});

test("opening and closing several times leaves Back pointing at the previous page", () => {
  reset("http://zb.invalid/findings?severity=high", 1);
  pushHistoryMarker();
  dismissHistoryMarker();
  pushHistoryMarker();
  dismissHistoryMarker();
  pushHistoryMarker();
  dismissHistoryMarker();
  pushHistoryMarker();
  window.history.back();
  expect([hasHistoryMarker(), window.location.pathname + window.location.search]).toEqual([
    false,
    "/findings?severity=high",
  ]);
  window.history.back();
  expect(window.location.pathname).toBe("/page-0");
});

test("a link tapped in the drawer replaces the marker, so Back goes to the previous page", () => {
  reset("http://zb.invalid/findings?severity=high", 1);
  pushHistoryMarker();
  navigate("/hunts");
  expect(entries.map((e) => new URL(e.url).pathname)).toEqual(["/page-0", "/findings", "/hunts"]);
  expect(hasHistoryMarker()).toBe(false);
  window.history.back();
  expect(window.location.pathname + window.location.search).toBe("/findings?severity=high");
});

test.each([
  ["/campaigns", { name: "campaigns" }],
  ["/campaigns/new", { name: "campaignNew" }],
  ["/campaigns/budgets", { name: "campaignBudgets" }],
  ["/campaigns/c-3", { name: "campaignDetail", id: "c-3" }],
  ["/campaigns/c%203", { name: "campaignDetail", id: "c 3" }],
  ["/machines", { name: "machines" }],
  ["/permissions", { name: "permissions" }],
] as const)("parseRoute reads %s", (path, expected) => {
  expect(parseRoute(path)).toEqual(expected as never);
});
