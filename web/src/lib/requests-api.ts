// Calls for the permissions page. Admin only: a reviewer gets 403.
import { enc } from "./api";
import { load, send } from "./campaigns-api";
import { parseRequestList, type Decision, type RequestList } from "./requests";

export const requestsUrl = "/api/requests?status=pending";
export const decisionUrl = (id: string) => "/api/requests/" + enc(id) + "/decision";

export const loadRequests = (signal?: AbortSignal): Promise<RequestList> =>
  load(requestsUrl, signal, "requests", parseRequestList);

export const loadWaitingCount = async (signal?: AbortSignal): Promise<number> =>
  (await load(requestsUrl + "&limit=1", signal, "requests", parseRequestList)).total;

export const decide = (id: string, decision: Decision) =>
  send("POST", decisionUrl(id), decision, "Could not send the decision.");
