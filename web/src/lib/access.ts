// The routes a reviewer's browser may call, from api.md "What a reviewer gets".
// Everything else is refused by the server with 403, so the web must not ask.

const PUBLIC_GET = new Set(["/api/auth/me", "/api/health", "/api/version"]);

function findingParts(path: string): string[] | null {
  const prefix = "/api/findings/";
  if (!path.startsWith(prefix)) return null;
  const rest = path.slice(prefix.length).split("/");
  if (rest.length !== 3 || rest.some((part) => !part)) return null;
  if (rest[0] === "by-id") return null;
  return rest;
}

function isFinding(path: string): boolean {
  return findingParts(path) !== null;
}

function isReview(path: string): boolean {
  const prefix = "/api/findings/";
  if (!path.startsWith(prefix)) return false;
  const rest = path.slice(prefix.length).split("/");
  return rest.length === 4 && rest[3] === "review" && rest.slice(0, 3).every(Boolean) && rest[0] !== "by-id";
}

function isFiles(path: string): boolean {
  const prefix = "/api/files/finding/";
  if (!path.startsWith(prefix)) return false;
  const rest = path.slice(prefix.length).split("/");
  return rest.length === 3 && rest.every(Boolean);
}

export function reviewerMayRequest(method: string, url: string): boolean {
  let parsed: URL;
  try {
    parsed = new URL(url, "http://zb.invalid");
  } catch {
    return false;
  }
  const path = parsed.pathname;
  switch (method.toUpperCase()) {
    case "GET":
      return PUBLIC_GET.has(path) || path === "/api/findings" || isFinding(path) || isReview(path) || isFiles(path);
    case "POST":
      return path === "/api/auth/logout" || path === "/api/auth/password";
    case "PUT": {
      if (!isFiles(path)) return false;
      const file = parsed.searchParams.get("path");
      return file === "FORM.md" || file === "NOTES.md";
    }
    default:
      return false;
  }
}

export interface PlannedRequest {
  method: string;
  url: string;
}

/** The requests a reviewer's pages make for one route, using the app's own builders. */
export function reviewerPageRequests(input: {
  route: "findings" | "findingDetail" | "findingReview" | "settings";
  finding?: { platform: string; handle: string; slug: string };
  search?: string;
}): PlannedRequest[] {
  const finding = input.finding ?? { platform: "example", handle: "acme", slug: "export-idor" };
  const enc = encodeURIComponent;
  const findingPart = `${enc(finding.platform)}/${enc(finding.handle)}/${enc(finding.slug)}`;
  const out: PlannedRequest[] = [];
  if (input.route === "findings") {
    out.push({ method: "GET", url: "/api/findings?state=reportable&sort=severity&dir=desc&limit=1" });
    out.push({
      method: "GET",
      url: "/api/findings?limit=50&offset=0" + (input.search ? "&" + input.search : ""),
    });
  }
  if (input.route === "findingDetail") {
    out.push({ method: "GET", url: "/api/findings/" + findingPart });
  }
  if (input.route === "findingReview") {
    out.push({ method: "GET", url: "/api/findings/" + findingPart });
    out.push({ method: "GET", url: "/api/findings/" + findingPart + "/review" });
    out.push({ method: "GET", url: "/api/files/finding/" + findingPart });
    out.push({ method: "GET", url: "/api/files/finding/" + findingPart + "?path=FORM.md" });
    out.push({ method: "GET", url: "/api/files/finding/" + findingPart + "?path=NOTES.md" });
    out.push({ method: "GET", url: "/api/findings?state=reportable&sort=severity&dir=desc&limit=5000&offset=0" });
  }
  return out;
}
