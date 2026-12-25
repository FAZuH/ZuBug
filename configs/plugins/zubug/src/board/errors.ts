// Every failure of a tool says what happened and what to do next.
import { BoardError, errorMessage } from "../../lib/board.js"
import { NO_BOARD } from "./settings.js"

const NEXT: Record<string, string> = {
  task_claimed: "Somebody holds it. Take another one, or wait until that claim ends.",
  task_finished: "It has ended. To do the work again, create it with round: 2.",
  task_not_ready: "It is not ready. See what it needs with zboard_read.",
  task_waiting: "It waits for other tasks. See what it needs with zboard_read.",
  task_blocked: "It is blocked. Unblock it once the reason is gone, or wait: a block ends on its own.",
  task_assigned: "It is meant for another agent. Take another one, or use action assign.",
  message_not_found: "Check the number with zboard_tasks.",
}

export function explain(error: unknown): string {
  if (!(error instanceof BoardError)) return errorMessage(error)
  // An older `zb serve` answers /board/ with the web app's page.
  if ((error.code === "not_json" && error.status < 500) || (error.status === 404 && error.code === "unknown")) return NO_BOARD
  if (error.status === 401)
    return "The ZuBug server refused the token. Fix ZUBUG_TOKEN or the plugin's token file, then try again."
  if (error.status === 0 || error.status >= 500)
    return "The ZuBug board is down or restarting. Keep hunting and writing to zb, and try again in a few minutes."
  const next = NEXT[error.code]
  return next ? `${error.message}. ${next}` : `${error.message}. Read the task with zboard_read, then try again.`
}
