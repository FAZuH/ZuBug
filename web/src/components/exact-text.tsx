// Hostile text on screen: plain, never a link, hidden characters spelled out.
import { cn } from "@/lib/utils";
import { pieces } from "@/lib/visible";

/** `exact` also marks marks and letters that only look like ASCII ones. */
export function Visible({ text, exact = false }: { text: string; exact?: boolean }) {
  return (
    <>
      {pieces(text, exact).map((piece, i) => {
        if (piece.kind === "hidden") {
          return (
            <span key={i} title="Hidden character" className="mx-px bg-amber-400 px-1 text-[10px] text-black">
              {piece.text}
            </span>
          );
        }
        if (piece.kind === "foreign") {
          return (
            <span key={i} title="Not plain ASCII" className="bg-amber-400/25 text-amber-200">
              {piece.text}
            </span>
          );
        }
        return piece.text;
      })}
    </>
  );
}

// Left to right in stored order, so right-to-left letters cannot move text.
const LINE =
  "min-h-5 min-w-0 flex-1 whitespace-break-spaces [direction:ltr] [unicode-bidi:bidi-override] [overflow-wrap:anywhere]";

/**
 * A command, path list or patch as it would be used: nothing trimmed, wrapped
 * but never cut. Several lines are numbered, to tell a new line from a wrap.
 */
export function ExactBlock({ label, text, quiet = false }: { label: string; text: string; quiet?: boolean }) {
  const lines = text.split("\n");
  const numbered = lines.length > 1;
  return (
    <div
      role="group"
      aria-label={label}
      // quiet: context beside the block that is being decided on.
      className={cn(
        "p-2 font-mono text-[13px] leading-5 [font-variant-ligatures:none]",
        quiet ? "border-l-2 text-muted-foreground" : "rounded-md border border-zinc-600 bg-zinc-950",
      )}
    >
      {lines.map((line, i) => (
        <div key={i} className="flex gap-3">
          {numbered && (
            <span
              aria-hidden="true"
              className="shrink-0 text-right text-zinc-600 select-none"
              style={{ width: String(lines.length).length + "ch" }}
            >
              {i + 1}
            </span>
          )}
          <span data-line className={LINE}>
            <Visible text={line} exact />
          </span>
        </div>
      ))}
    </div>
  );
}
