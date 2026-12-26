import { expect, test } from "bun:test";

import { reviewerMayRequest, reviewerPageRequests, type PlannedRequest } from "./access";

const finding = { platform: "example", handle: "acme", slug: "export-idor" };

const ALLOWED: [string, string][] = [
  ["GET", "/api/auth/me"],
  ["GET", "/api/health"],
  ["GET", "/api/version"],
  ["POST", "/api/auth/logout"],
  ["POST", "/api/auth/password"],
  ["GET", "/api/findings"],
  ["GET", "/api/findings?state=reportable&sort=severity&dir=desc&limit=50&offset=0"],
  ["GET", "/api/findings/example/acme/export-idor"],
  ["GET", "/api/findings/example/acme/export-idor/review"],
  ["GET", "/api/files/finding/example/acme/export-idor"],
  ["GET", "/api/files/finding/example/acme/export-idor?path=FORM.md"],
  ["GET", "/api/files/finding/example/acme/export-idor?path=evidence/a%20b.txt"],
  ["PUT", "/api/files/finding/example/acme/export-idor?path=FORM.md"],
  ["PUT", "/api/files/finding/example/acme/export-idor?path=NOTES.md"],
];

const REFUSED: [string, string][] = [
  ["GET", "/api/auth/check"],
  ["POST", "/api/settings/mcp-token"],
  ["GET", "/api/stats"],
  ["GET", "/api/overview"],
  ["GET", "/api/events"],
  ["GET", "/api/values?field=programs&limit=50"],
  ["GET", "/api/programs"],
  ["GET", "/api/programs/example/acme"],
  ["GET", "/api/hunts"],
  ["GET", "/api/agents"],
  ["POST", "/api/agents/a/control"],
  ["GET", "/api/ledger"],
  ["GET", "/board/api/tasks?channel=hunts/"],
  ["GET", "/board/api/zubug/settings"],
  ["GET", "/api/accounts"],
  ["POST", "/api/accounts"],
  ["GET", "/api/campaigns"],
  ["POST", "/api/campaigns"],
  ["GET", "/api/campaigns/c-3"],
  ["POST", "/api/campaigns/c-3/start"],
  ["GET", "/api/budgets"],
  ["POST", "/api/budgets"],
  ["GET", "/api/machines"],
  ["POST", "/api/machines/hunt-box-1"],
  ["GET", "/api/requests?status=pending"],
  ["POST", "/api/requests/r-hunt-box-1-per_1/decision"],
  ["POST", "/api/accounts/dana"],
  ["GET", "/api/findings/by-id/42"],
  ["GET", "/api/findings/by-id/42/review"],
  ["GET", "/api/findings/example"],
  ["GET", "/api/findings/example/acme"],
  ["GET", "/api/findings/example/acme/export-idor/assignments"],
  ["POST", "/api/findings/example/acme/export-idor/evidence-zip"],
  ["PUT", "/api/files/finding/example/acme/export-idor?path=.scratch/video/feedback/01.md"],
  ["PUT", "/api/files/finding/example/acme/export-idor?path=run.sh"],
  ["GET", "/api/files/finding/example/acme"],
  ["DT", "/api/findings"],
];

test.each(ALLOWED)("reviewer may call %s %s", (method, url) => {
  expect(reviewerMayRequest(method, url)).toBe(true);
});

test.each(REFUSED)("reviewer is refused %s %s", (method, url) => {
  expect(reviewerMayRequest(method, url)).toBe(false);
});

const pages: PlannedRequest[][] = [
  reviewerPageRequests({ route: "findings", filters: { state: "reportable" } }),
  reviewerPageRequests({ route: "findingDetail", finding }),
  reviewerPageRequests({ route: "findingReview", finding }),
  reviewerPageRequests({ route: "settings" }),
];

const requests = pages.flat();

test.each(requests)("reviewer page request $method $url is on the allowed list", (request) => {
  expect(reviewerMayRequest(request.method, request.url)).toBe(true);
});

test("the reviewer review page asks for no board, agents, values or evidence zip", () => {
  const urls = reviewerPageRequests({ route: "findingReview", finding }).map((r) => r.url);
  const refusedWords = ["/board/", "/api/agents", "/api/values", "/evidence-zip", "/api/programs", "/api/hunts", "/by-id/"];
  expect(urls.filter((url) => refusedWords.some((word) => url.includes(word)))).toEqual([]);
});
