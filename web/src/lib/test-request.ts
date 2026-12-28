// A pending request for tests, with invented data.
import type { PendingRequest } from "./requests";

export const pendingRequest = (over: Partial<PendingRequest> = {}): PendingRequest => ({
  id: "r-1",
  campaign: "c-3",
  machine: "hunt-box-1",
  session: "ses_a",
  role: "hunter",
  kind: "permission",
  tool: "shell",
  target: "curl https://app.example.com/export",
  target_truncated: false,
  target_redacted: false,
  detail: "",
  detail_truncated: false,
  detail_redacted: false,
  questions: [],
  deadline: "2026-01-05T11:00:00Z",
  status: "pending",
  ...over,
});
