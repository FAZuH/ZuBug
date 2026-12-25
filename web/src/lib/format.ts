// Short human forms for ages, leases and counts. No Date header comes from the
// server, so a browser clock that runs behind must never show a negative age.

const SECOND = 1000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** "4 s", "3 min", "2 h", "5 d". */
export function ago(ms: number): string {
  const t = ms > 0 ? ms : 0;
  if (t < MINUTE) return Math.floor(t / SECOND) + " s";
  if (t < HOUR) return Math.floor(t / MINUTE) + " min";
  if (t < DAY) return Math.floor(t / HOUR) + " h";
  return Math.floor(t / DAY) + " d";
}

/** "58 min", "1 h 20 min", "under 1 min". */
export function timeLeft(ms: number): string {
  if (!(ms >= MINUTE)) return "under 1 min";
  const minutes = Math.floor(ms / MINUTE);
  if (minutes < 60) return minutes + " min";
  const rest = minutes % 60;
  return Math.floor(minutes / 60) + " h" + (rest ? " " + rest + " min" : "");
}

/** "reopens in 3 d" from a day on, to the nearest; below that as `timeLeft`. */
export function reopensIn(ms: number): string {
  if (!(ms > 0)) return "reopens soon";
  return "reopens in " + (ms >= DAY ? Math.round(ms / DAY) + " d" : timeLeft(ms));
}

/** Local time of day, "16:20". */
export function clock(ts: number): string {
  const d = new Date(ts);
  return String(d.getHours()).padStart(2, "0") + ":" + String(d.getMinutes()).padStart(2, "0");
}

/** The count with its word: plural(1, "agent", "agents") is "1 agent". */
export function plural(n: number, one: string, many: string): string {
  return n + " " + (n === 1 ? one : many);
}

/** The age of the data on screen. Quiet while it is younger than 15 s. */
export function updatedLabel(ms: number): string {
  return ms < 15 * SECOND ? "Updated just now" : "Updated " + ago(ms) + " ago";
}
