// The campaign routes of `zb serve`: plain JSON with the bearer token, no MCP.
import { discoverConnection } from "../config.js"
import { asRecord } from "../json.js"
import { parseAnswer, type Answer, type CheckIn } from "./protocol.js"

const TIMEOUT_MS = 10_000

export type CheckInResult = { supported: true; answer: Answer } | { supported: false }
export type SlotResult = { granted: true } | { granted: false; reason: string }

export interface CampaignClient {
  checkIn(body: CheckIn): Promise<CheckInResult>
  putSlot(slot: string, body: { campaign: string; machine: string; session: string }): Promise<SlotResult>
  deleteSlot(slot: string): Promise<void>
  putRequest(id: string, body: object): Promise<Record<string, unknown> | undefined>
  deleteRequest(id: string): Promise<void>
}

export function createClient(projectDir: string, origin: string): CampaignClient {
  const request = async (method: string, path: string, body?: object): Promise<Response> => {
    const connection = discoverConnection({ projectDir, env: process.env })
    // The token is only good while it is the same server's.
    if (!connection.url || new URL(connection.url).origin !== origin)
      throw new Error("the ZuBug server address changed since the start: restart OpenCode")
    return fetch(`${origin}/plugin/${path}`, {
      method,
      headers: {
        ...(connection.token ? { authorization: `Bearer ${connection.token}` } : {}),
        ...(body ? { "content-type": "application/json" } : {}),
      },
      ...(body ? { body: JSON.stringify(body) } : {}),
      redirect: "error",
      // zb itself uses no proxy, so its login must not reach one.
      ...(connection.tokenSource === "zb login" ? { proxy: false } : {}),
      signal: AbortSignal.timeout(TIMEOUT_MS),
    } as RequestInit)
  }

  const refused = async (response: Response, what: string): Promise<Error> => {
    const said = asRecord(await response.json().catch(() => undefined))?.error
    return new Error(`${what}: HTTP ${response.status}${typeof said === "string" ? `: ${said}` : ""}`)
  }

  return {
    async checkIn(body) {
      const response = await request("POST", "check-in", body)
      // A server without campaigns: 404, or the web app's page.
      if (response.status === 404) return { supported: false }
      if (!response.ok) throw await refused(response, "check-in")
      if (!(response.headers.get("content-type") ?? "").includes("json")) return { supported: false }
      const answer = parseAnswer(await response.json())
      if (!answer) throw new Error("check-in: the answer is not one")
      return { supported: true, answer }
    },
    async putSlot(slot, body) {
      const response = await request("PUT", `slots/${encodeURIComponent(slot)}`, body)
      if (!response.ok) throw await refused(response, "slot")
      const answer = asRecord(await response.json())
      if (answer?.granted === true) return { granted: true }
      return { granted: false, reason: typeof answer?.reason === "string" ? answer.reason : "refused" }
    },
    async deleteSlot(slot) {
      const response = await request("DELETE", `slots/${encodeURIComponent(slot)}`)
      if (!response.ok && response.status !== 404) throw await refused(response, "slot")
    },
    async putRequest(id, body) {
      const response = await request("PUT", `requests/${encodeURIComponent(id)}`, body)
      if (!response.ok) throw await refused(response, "request")
      return asRecord(await response.json().catch(() => undefined))
    },
    async deleteRequest(id) {
      const response = await request("DELETE", `requests/${encodeURIComponent(id)}`)
      if (!response.ok && response.status !== 404) throw await refused(response, "request")
    },
  }
}
