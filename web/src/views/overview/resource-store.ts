// One request that is repeated once a minute while the page shows it. The last
// answer stays on screen when a later request fails.
import { Job, PollStore, type PollHost } from "@/lib/poller";

export interface Resource<T> {
  data: T | null;
  error: string;
  /** Time of the last successful answer, 0 before the first. */
  at: number;
}

const EVERY_MS = 60_000;

export class ResourceStore<T> extends PollStore<Resource<T>> {
  private readonly job: Job;

  constructor(host: PollHost, load: () => Promise<T>) {
    super(host, { data: null, error: "", at: 0 });
    this.job = new Job(host, async () => {
      try {
        const data = await load();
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
    this.job.ifDue(EVERY_MS);
  }

  protected catchUp(): Promise<void> {
    return this.job.run();
  }
}
