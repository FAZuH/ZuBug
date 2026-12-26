// The "Your password" box of the Settings page. Any role sees it, once the
// server answers /api/auth/me with a name. A server without the route hides it.
import { useState, type FormEvent } from "react";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { passwordChangeError } from "@/lib/accounts";
import { changeOwnPassword } from "@/lib/accounts-api";

export function YourPasswordSection() {
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [confirm, setConfirm] = useState("");
  const [busy, setBusy] = useState(false);
  const [missing, setMissing] = useState(false);
  const [notice, setNotice] = useState<{ ok: boolean; text: string } | null>(null);

  if (missing) return null;

  async function submit(e: FormEvent) {
    e.preventDefault();
    setNotice(null);
    const error = passwordChangeError(current, next, confirm);
    if (error) {
      setNotice({ ok: false, text: error });
      return;
    }
    setBusy(true);
    try {
      const result = await changeOwnPassword(current, next);
      if (result.kind === "ok") {
        setCurrent("");
        setNext("");
        setConfirm("");
        setNotice({ ok: true, text: "Password changed." });
        return;
      }
      if (result.kind === "missing") {
        setMissing(true);
        return;
      }
      setNotice({ ok: false, text: result.message });
    } finally {
      setBusy(false);
    }
  }

  return (
    <section aria-labelledby="your-password-title" className="max-w-xl space-y-3 rounded-lg border bg-card p-5">
      <h2 id="your-password-title" className="text-base font-semibold">
        Your password
      </h2>
      <p className="text-sm text-muted-foreground">
        Change the password for your own account. Your other open sessions will be signed out.
      </p>
      <form onSubmit={submit} className="space-y-3">
        <div className="space-y-1.5">
          <label htmlFor="pw-current" className="text-sm font-medium">
            Current password
          </label>
          <Input
            id="pw-current"
            type="password"
            autoComplete="current-password"
            value={current}
            onChange={(e) => setCurrent(e.target.value)}
            aria-invalid={notice && !notice.ok ? true : undefined}
            required
          />
        </div>
        <div className="space-y-1.5">
          <label htmlFor="pw-new" className="text-sm font-medium">
            New password
          </label>
          <Input
            id="pw-new"
            type="password"
            autoComplete="new-password"
            value={next}
            onChange={(e) => setNext(e.target.value)}
            required
          />
        </div>
        <div className="space-y-1.5">
          <label htmlFor="pw-confirm" className="text-sm font-medium">
            Confirm new password
          </label>
          <Input
            id="pw-confirm"
            type="password"
            autoComplete="new-password"
            value={confirm}
            onChange={(e) => setConfirm(e.target.value)}
            required
          />
        </div>
        <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
          <Button type="submit" disabled={busy} className="max-sm:w-full pointer-coarse:min-h-11">
            {busy ? "Saving…" : "Change password"}
          </Button>
          {notice && (
            <p
              role={notice.ok ? "status" : "alert"}
              className={notice.ok ? "text-sm text-muted-foreground" : "text-sm text-destructive"}
            >
              {notice.text}
            </p>
          )}
        </div>
      </form>
    </section>
  );
}
