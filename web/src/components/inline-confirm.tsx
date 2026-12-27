// Inline confirmation, like the MCP token reset: a question and the two buttons.
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

export function InlineConfirm({
  question,
  confirmLabel,
  busy,
  busyLabel = "Working…",
  onConfirm,
  onCancel,
  destructive = true,
}: {
  question: string;
  confirmLabel: string;
  busy: boolean;
  busyLabel?: string;
  onConfirm: () => void;
  onCancel: () => void;
  destructive?: boolean;
}) {
  return (
    <div className="space-y-2">
      <p
        role="alert"
        className={cn(destructive ? "text-sm text-destructive" : "text-sm", "min-w-0 [overflow-wrap:anywhere]")}
      >
        {question}
      </p>
      <div className="flex flex-wrap gap-2">
        <Button
          type="button"
          variant={destructive ? "destructive" : "default"}
          onClick={onConfirm}
          disabled={busy}
          className="pointer-coarse:min-h-11"
        >
          {busy ? busyLabel : confirmLabel}
        </Button>
        <Button
          type="button"
          variant="outline"
          onClick={onCancel}
          disabled={busy}
          className="pointer-coarse:min-h-11"
        >
          Cancel
        </Button>
      </div>
    </div>
  );
}
