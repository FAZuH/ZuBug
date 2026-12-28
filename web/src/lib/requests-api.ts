// Calls for the permissions page. Admin only: a reviewer gets 403.
import { enc } from "./api";
import { load, loadPaged, send } from "./campaigns-api";
import { parseRequestPage, type Decision, type RequestList } from "./requests";

export const requestsUrl = "/api/requests?status=pending";
export const STALE_LIMIT = 20;
export const staleUrl = "/api/requests?status=stale&limit=" + STALE_LIMIT;
export const decisionUrl = (id: string) => "/api/requests/" + enc(id) + "/decision";

export async function loadRequests(signal?: AbortSignal): Promise<RequestList> {
  const page = await loadPaged(requestsUrl, signal, "requests", parseRequestPage, (request) => request.id);
  const stale = await load(staleUrl, signal, "requests", parseRequestPage);
  return { total: page.total, requests: [...page.items, ...stale.items] };
}

export const loadWaitingCount = async (signal?: AbortSignal): Promise<number> =>
  (await load(requestsUrl + "&limit=1", signal, "requests", parseRequestPage)).total;

export const decide = (id: string, decision: Decision) =>
  send("POST", decisionUrl(id), decision, "Could not send the decision.");
