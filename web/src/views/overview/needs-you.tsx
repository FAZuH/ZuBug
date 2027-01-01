// What waits for the operator: the page's header and the strip under it.
import { PageHeader } from "@/components/page-header";
import { summarySentence, waitingItems, type Waiting } from "@/lib/overview";
import { Link } from "@/lib/router";

export interface FindingCounts {
  /** null while unknown. */
  ready: number | null;
  blockedFindings: number | null;
  blockedHunts: number | null;
}

interface NeedsYouProps {
  counts: FindingCounts;
  /** Both requests of the page have answered or failed. */
  settled: boolean;
  updatedAt: number;
  onRefresh: () => void;
}

export function NeedsYou({ counts, settled, updatedAt, onRefresh }: NeedsYouProps) {
  const waiting: Waiting = {
    ready: counts.ready ?? 0,
    blockedFindings: counts.blockedFindings ?? 0,
    blockedHunts: counts.blockedHunts ?? 0,
  };
  const items = waitingItems(waiting);
  const loading = !settled;
  const unknown = Object.values(counts).includes(null);
  // "Nothing is waiting" is only said when everything has been counted.
  const sentence = loading ? "Loading overview." : items.length || !unknown ? summarySentence(waiting) : "";

  return (
    <>
      {/* With the strip on screen the sentence would say it twice: it stays for screen readers. */}
      <div className={loading || items.length > 0 ? "ov-header-quiet" : undefined}>
        <PageHeader title="Overview" sentence={sentence} updatedAt={updatedAt} onRefresh={onRefresh} />
      </div>
      {loading ? (
        <div className="ov-strip" aria-hidden="true">
          <div className="ov-strip-item">
            <span className="h-[42px] w-full max-w-40 bg-zinc-900" />
          </div>
        </div>
      ) : (
        items.length > 0 && (
          <nav aria-label="Needs you">
            <ul className="ov-strip" data-n={items.length}>
              {items.map((item) => (
                <li key={item.id} className="ov-strip-cell">
                  <Link to={item.to} className="ov-strip-item group">
                    <span className={"font-pixel text-[33px] leading-[42px] ov-tone-" + item.id}>{item.n}</span>{" "}
                    <span className="max-w-32 text-sm leading-[18px] text-foreground group-hover:underline">
                      {item.words}
                    </span>
                  </Link>
                </li>
              ))}
            </ul>
          </nav>
        )
      )}
    </>
  );
}
