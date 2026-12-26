// The "Accounts" box of the Settings page, admin only. A server without the
// route answers 404 and the box hides quietly.
import { useEffect, useState, type FormEvent } from "react";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { accountNameError } from "@/lib/accounts";
import {
  createAccount,
  loadAccounts,
  setAccountDisabled,
  setAccountPassword,
  type Account,
} from "@/lib/accounts-api";

export function AccountRow({ account, onChanged }: { account: Account; onChanged: (account: Account) => void }) {
  const [editing, setEditing] = useState(false);
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<{ ok: boolean; text: string } | null>(null);
  const isAdmin = account.name === "admin" || account.role === "admin";

  async function toggle() {
    setBusy(true);
    setNotice(null);
    try {
      const result = await setAccountDisabled(account.name, !account.disabled);
      if (result.kind === "ok") {
        onChanged(result.account);
        setNotice({ ok: true, text: result.account.disabled ? `Disabled ${account.name}.` : `Enabled ${account.name}.` });
      } else {
        setNotice({ ok: false, text: result.message });
      }
    } finally {
      setBusy(false);
    }
  }

  async function savePassword(e: FormEvent) {
    e.preventDefault();
    setNotice(null);
    if (!password) {
      setNotice({ ok: false, text: "Enter a new password." });
      return;
    }
    setBusy(true);
    try {
      const result = await setAccountPassword(account.name, password);
      if (result.kind === "ok") {
        setEditing(false);
        setPassword("");
        setNotice({ ok: true, text: `New password set for ${account.name}.` });
      } else {
        setNotice({ ok: false, text: result.message });
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <li className="flex flex-col gap-2 p-3 sm:flex-row sm:items-start sm:justify-between sm:gap-4">
      <div className="min-w-0">
        <div className="flex flex-wrap items-center gap-2">
          <span className="font-mono text-sm break-all">{account.name}</span>
          <Badge variant="outline" className="font-mono text-[10px] whitespace-normal text-muted-foreground">
            {account.role}
          </Badge>
          {account.disabled && (
            <Badge variant="outline" className="font-mono text-[10px] whitespace-normal text-amber-300">
              disabled
            </Badge>
          )}
        </div>
        {!isAdmin && (
          <div className="mt-2 flex flex-col gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                aria-label={(account.disabled ? "Enable " : "Disable ") + account.name}
                onClick={() => void toggle()}
              >
                {account.disabled ? "Enable" : "Disable"}
              </Button>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                aria-expanded={editing}
                aria-label={"Set new password for " + account.name}
                onClick={() => {
                  setEditing((v) => !v);
                  setPassword("");
                  setNotice(null);
                }}
              >
                Set new password
              </Button>
            </div>
            {editing && (
              <form onSubmit={savePassword} className="flex flex-wrap items-end gap-2">
                <div className="min-w-0 flex-1 sm:flex-none">
                  <label htmlFor={`new-password-${account.name}`} className="sr-only">
                    New password for {account.name}
                  </label>
                  <Input
                    id={`new-password-${account.name}`}
                    type="password"
                    autoComplete="new-password"
                    value={password}
                    onChange={(e) => setPassword(e.target.value)}
                    placeholder="New password"
                    className="w-full sm:w-48"
                    required
                  />
                </div>
                <Button type="submit" size="sm" disabled={busy}>
                  {busy ? "Saving…" : "Save password"}
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  disabled={busy}
                  onClick={() => {
                    setEditing(false);
                    setPassword("");
                    setNotice(null);
                  }}
                >
                  Cancel
                </Button>
              </form>
            )}
            {notice && (
              <p role={notice.ok ? "status" : "alert"} className={notice.ok ? "text-xs text-muted-foreground" : "text-xs text-destructive"}>
                {notice.text}
              </p>
            )}
          </div>
        )}
      </div>
    </li>
  );
}

export function AccountsSection() {
  const [accounts, setAccounts] = useState<Account[] | null>(null);
  const [missing, setMissing] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [tick, setTick] = useState(0);
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<{ ok: boolean; text: string } | null>(null);

  useEffect(() => {
    const ctrl = new AbortController();
    setLoadError("");
    loadAccounts(ctrl.signal).then(
      (list) => {
        if (ctrl.signal.aborted) return;
        if (list === null) setMissing(true);
        else setAccounts(list);
      },
      (e) => {
        if (!ctrl.signal.aborted) setLoadError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => ctrl.abort();
  }, [tick]);

  if (missing) return null;

  async function create(e: FormEvent) {
    e.preventDefault();
    setNotice(null);
    const error = accountNameError(name) ?? (accounts?.some((a) => a.name === name) ? "That name is taken." : null);
    if (error) {
      setNotice({ ok: false, text: error });
      return;
    }
    if (!password) {
      setNotice({ ok: false, text: "Enter a first password." });
      return;
    }
    setBusy(true);
    try {
      const result = await createAccount(name, password);
      if (result.kind === "ok") {
        setAccounts((old) => [...(old ?? []), result.account]);
        setName("");
        setPassword("");
        setNotice({ ok: true, text: `Created ${result.account.name}.` });
      } else {
        setNotice({ ok: false, text: result.message });
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <section aria-labelledby="accounts-title" className="max-w-xl space-y-4 rounded-lg border bg-card p-5">
      <div>
        <h2 id="accounts-title" className="text-base font-semibold">
          Accounts
        </h2>
        <p className="mt-1 text-sm text-muted-foreground">
          Reviewers can sign in and see only the findings assigned to them. Disabling an account signs it out
          right away and keeps its name for the history.
        </p>
      </div>
      {accounts === null && !loadError ? (
        <p className="text-sm text-muted-foreground">Loading accounts…</p>
      ) : accounts === null ? (
        <div className="space-y-2">
          <p role="alert" className="text-sm text-destructive">
            Couldn't load accounts.
          </p>
          <Button type="button" variant="outline" className="pointer-coarse:min-h-11" onClick={() => setTick((n) => n + 1)}>
            Retry
          </Button>
        </div>
      ) : (
        <>
          <ul aria-label="Accounts list" className="divide-y divide-border rounded-md border">
            {accounts.map((account) => (
              <AccountRow
                key={account.name}
                account={account}
                onChanged={(next) =>
                  setAccounts((old) => (old ?? []).map((a) => (a.name === next.name ? next : a)))
                }
              />
            ))}
          </ul>
          <form onSubmit={create} className="space-y-3">
            <h3 className="text-sm font-semibold">Add a reviewer</h3>
            <div className="flex flex-col gap-3 sm:flex-row sm:items-end">
              <div className="min-w-0 flex-1 space-y-1.5">
                <label htmlFor="account-name" className="text-sm font-medium">
                  Name
                </label>
                <Input
                  id="account-name"
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  placeholder="dana"
                  autoComplete="off"
                  className="font-mono text-sm"
                />
              </div>
              <div className="min-w-0 flex-1 space-y-1.5">
                <label htmlFor="account-password" className="text-sm font-medium">
                  First password
                </label>
                <Input
                  id="account-password"
                  type="password"
                  autoComplete="new-password"
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                />
              </div>
            </div>
            <p className="text-xs text-muted-foreground">
              Names use lowercase letters, digits, hyphens or underscores, from 1 to 32 characters.
            </p>
            <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
              <Button type="submit" disabled={busy} className="max-sm:w-full pointer-coarse:min-h-11">
                {busy ? "Creating…" : "Create reviewer"}
              </Button>
              {notice && (
                <p role={notice.ok ? "status" : "alert"} className={notice.ok ? "text-sm text-muted-foreground" : "text-sm text-destructive"}>
                  {notice.text}
                </p>
              )}
            </div>
          </form>
        </>
      )}
    </section>
  );
}
