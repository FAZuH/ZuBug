// One request that is repeated every minute while the page shows it. The last
// answer stays on screen when a later request fails.
import { Job, PollStore, withTimeLimit, type PollHost } from "@/lib/poller";

export interface Resource<T> {
  data: T | null;
  error: string;
  /** Time of the last successful answer, 0 before the first. */
  at: number;
}

const EVERY_MS = 60_000;
const LIMIT_MS = 15_000;

export class ResourceStore<T> extends PollStore<Resource<T>> {
  private readonly job: Job;

  constructor(
    host: PollHost,
    load: (signal: AbortSignal) => Promise<T>,
    private readonly everyMs = EVERY_MS,
  ) {
    super(host, { data: null, error: "", at: 0 });
    this.job = new Job(host, async () => {
      try {
        const data = await withTimeLimit(host, LIMIT_MS, load);
        this.publish({ data, error: "", at: host.now() });
      } catch (e) {
        this.publish({ ...this.snapshot, error: e instanceof Error ? e.message : String(e) });
      }
    });
  }

  /** Ask for data newer than this call. */
  refresh(): Promise<void> {
    return this.job.rerun();
  }

  protected poll(): void {
    this.job.ifDue(this.everyMs);
  }

  protected catchUp(): Promise<void> {
    return this.job.run();
  }
}
