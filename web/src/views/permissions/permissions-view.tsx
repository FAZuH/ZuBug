// /permissions: what waits for the admin's decision.
import { useState, useSyncExternalStore } from "react";

import { ErrorAlert, LoadingRows, ViewTitle } from "@/components/shared";
import { Button } from "@/components/ui/button";
import { browserHost } from "@/lib/poller";
import { mergeCards, outcomeText, refusedWith, type Card, type Decision, type RequestList } from "@/lib/requests";
import { decide, loadRequests } from "@/lib/requests-api";
import { useNow } from "@/lib/use-now";
import { visibleText } from "@/lib/visible";
import { ResourceStore } from "@/views/overview/resource-store";
import { REQUEST_POLL_MS, waitingStore } from "./data";
import { RequestCard } from "./request-card";

/** What a card shows: the outcome here, else "Closed" once gone. */
export function cardClosed(card: Card, decided: ReadonlyMap<string, string>): string | null {
  return decided.get(card.key) ?? (card.gone ? "Closed" : null);
}

/** Keeps pending cards; decided or gone cards leave. */
export function clearClosedCards(cards: Card[], decided: ReadonlyMap<string, string>): Card[] {
  return cards.filter((card) => cardClosed(card, decided) === null);
}

/** The request id and decision the page sends for one card. */
export async function decideCard(card: Card, decision: Decision) {
  return decide(card.request.id, decision);
}

export function PermissionsView() {
  // Its own store: a list from an earlier visit is never shown as waiting.
  const [store] = useState(() => new ResourceStore<RequestList>(browserHost, loadRequests, REQUEST_POLL_MS));
  const list = useSyncExternalStore(store.subscribe, store.getSnapshot);
  const [board, setBoard] = useState<{ from: RequestList | null; cards: Card[] }>({ from: null, cards: [] });
  const [decided, setDecided] = useState<ReadonlyMap<string, string>>(() => new Map());
  const now = useNow(5_000);

  if (list.data && list.data !== board.from) {
    setBoard({ from: list.data, cards: mergeCards(board.cards, list.data.requests) });
  }

  const closed = (card: Card) => cardClosed(card, decided);
  const anyClosed = board.cards.some((card) => closed(card) !== null);

  async function send(card: Card, decision: Decision, outcome: string) {
    const result = await decideCard(card, decision);
    if (result.kind === "ok") {
      setDecided((old) => new Map(old).set(card.key, outcomeText(result.data.outcome, outcome)));
    }
    await store.refresh();
    void waitingStore.refresh();
    return result;
  }

  return (
    <div className="max-w-3xl space-y-5">
      {/* As high with the button as without: the cards below must not move. */}
      <div className="flex min-h-11 flex-wrap items-center justify-between gap-3">
        <ViewTitle>Permissions</ViewTitle>
        {/* In this row, so a failed refresh does not push the cards down. */}
        {list.data && list.error && (
          <p role="alert" title={visibleText(list.error)} className="mr-auto min-w-0 truncate text-sm text-destructive">
            Not updating
          </p>
        )}
        {anyClosed && (
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() => setBoard({ ...board, cards: clearClosedCards(board.cards, decided) })}
            className="pointer-coarse:min-h-11"
          >
            Clear closed
          </Button>
        )}
      </div>

      {!list.data && list.error ? (
        <ErrorAlert title="Couldn't load requests." onRetry={() => void store.refresh()}>
          {list.error}
        </ErrorAlert>
      ) : !list.data ? (
        <LoadingRows count={3} />
      ) : (
        <>
          {board.cards.length === 0 ? (
            <p className="text-sm text-muted-foreground">Nothing is waiting.</p>
          ) : (
            <div className="space-y-4">
              {board.cards.map((card) => (
                <RequestCard
                  key={card.key}
                  request={card.request}
                  now={now}
                  closed={closed(card)}
                  others={refusedWith(card.request, list.data?.requests ?? [])}
                  onDecide={(decision, outcome) => send(card, decision, outcome)}
                />
              ))}
            </div>
          )}
        </>
      )}
    </div>
  );
}
