---
name: zubug-environment
description: >-
  Prepare a single-machine live web/API hunt: P01 A/B tenant setup with zele
  and deadbolt, MFA/TOTP, 7-category resource graph, scope_proxy.py (mitmproxy
  allowlist + flows), hunt_browser.py (isolated chromium/camoufox), OpenCode
  browse MCP, and canonical repo clones.
---

# ZuBug environment (P01)

One reused `environment` session per hunt. Only `planner` addresses it (requiring `approvals/<NN>-<action>.md` for installs, sudo, account creation, or vendor interaction). Auto-decline routine requests needing **money, ID/KYC, or DNS changes**.

## 1. Proxy, Isolated Browsers & `browse` MCP

Executable helpers live in `scripts/` beside this file (`configs/skills/zubug-environment/scripts/`):

- **Scope-enforcing proxy (`scope_proxy.py`):**
  ```bash
  python3 scope_proxy.py start --hunt <slug> --role a --scope-file <scope-hosts.txt> --port 8081
  python3 scope_proxy.py dump --flow <path> --limit 200
  python3 scope_proxy.py replay --scope-file <scope-hosts.txt> --method GET --url <url> --proxy http://127.0.0.1:8081
  python3 scope_proxy.py stop --hunt <slug> --role a
  ```
  Drops out-of-scope hosts with HTTP 403 before leaving. Pass `--req-header` / `--req-rps` **only** when explicitly mandated by program policy.
- **Isolated browsers (`hunt_browser.py`):**
  ```bash
  python3 hunt_browser.py start --hunt <slug> --role a --proxy http://127.0.0.1:8081 --browser auto --cdp-port 9222
  python3 hunt_browser.py stop --hunt <slug> --role a
  ```
  Uses `chromium` by default (`--browser auto`), or `camoufox` via its Python package when requested (`--browser camoufox`). Profiles live under `{{ZUBUG_CACHE}}/browser-profiles/<hunt>/<role>/profile/`.
- **OpenCode `browse` MCP:** use `tabs(action: "new", allowedOrigins: [...])`, `execute`, `network`, `screenshot`, and `handoff()` for interactive CAPTCHA/MFA. Always scope `allowedOrigins` to `scope-hosts.txt`, close agent tabs when done, and never touch bounty platforms or personal accounts.

## 2. A & B Accounts (`zele` + `deadbolt`)

1. Check platform-supplied credentials first (handles passwordless magic-link accounts and platform-required domains).
2. Create dedicated A and B accounts only with approval, using **`zele`** for verification emails/codes and **`deadbolt`** for secret storage (`deadbolt run` / `deadbolt ask`). Never print, persist, or put secrets in argv or `zb`.
3. Fallback: native signup (`zele`) → researcher-owned social identity (if offered, target-origin cleared only, never shared between A and B) → one platform-alias retry.
4. Skip optional MFA. For mandatory TOTP, decode QR locally with `zbarimg`, store refs in `deadbolt`, and verify with `oathtool --totp -b`; otherwise mark `MFA session-only`.

## 3. 7-Category Resource Graph

An empty account is not usable access. Provision smallest free-tier/trial objects (never card/payment/KYC/sales); **B creates its own equivalents**:

1. `tenant-account`
2. `primary-business-object`
3. `workflow-instance`
4. `upload-attachment`
5. `invitation-member`
6. `subscription-order-entitlement`
7. `status-transition`

Mark each `usable | gap | not-exposed`. Set `ACCESS MODE` to `RICH | PARTIAL | UNAUTH`.

## 4. Canonical Repo Clones (when applicable)

Check `list_records(kind: "gc")` first. Clones live only under `{{ZUBUG_CACHE}}`:
- Mirror: `clones/mirrors/<remote-hash>.git`
- Worktree (detached): `clones/worktrees/<owner-key>/<remote-hash>/`
Register via `register_gc` (server mode: `zb gc register`); never edit `registry.json` by hand. Run `git worktree prune` in the mirror before adding a worktree at a previously swept path.

## Never

- Never test vulnerabilities, send email, touch personal mailboxes/sessions, write to `/tmp`, or submit anything.
