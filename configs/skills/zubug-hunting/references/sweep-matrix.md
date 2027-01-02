# Phase 2 Sweep Matrix, Disruptive Tail & Stage C Chaining

Adapted from `mdpsec/bug-bounty-hunting-prompts` (MIT).

## Eligibility-Driven Coverage (not 38 × every URL)

Build per-class eligible/reason lists from traffic flows (`scope_proxy.py dump`), browser walks, API specs, JS chunks, and SPA routes. Orphan exclusions require file-backed proof (`duplicate`, `policy-excluded`, `third-party`, `parser-artifact`).

Start with the **8 high/critical classes** via `frontier.jsonl` (auth bypass & BAC/IDOR account for ~2/3 of payouts).

## 47-Row Matrix

- **9 target-scoped infra rows:** `public-admin-debug`, `exposed-code-config`, `information-disclosure`, `dns-takeover` *(Not-Hunted unless explicitly scoped)*, `cloud-storage`, `open-backends`, `bundle-secrets`, `auth-aware-infra`, `websockets`.
- **38 endpoint-scoped classes:**
  - *Server-side:* `ssrf` *(High/Crit only)*, `ssti`, `xxe`, `deser`, `jndi`, `lfi`, `redirect`, `upload`
  - *Access control:* `idor-x`, `idor`, `unauth-access`, `id-walk`, `path-bypass`, `method-override`, `api-version` *(probe `/v1`, `/v2`, `/v3`, unversioned, header/query variants)*, `func-level`, `graphql-authz`
  - *Auth & session:* `jwt`, `session`, `oauth`, `pwreset`, `token-leak`, `siwe`, `preauth-bypass`
  - *Business logic:* `numeric`, `massassign`, `race`, `idempotency`, `workflow`, `method-swap`, `entitlement`
  - *Client & protocol:* `domxss`, `cswsh`, `cache`, `header-inj`, `second-order`, `api-abuse`
  - *Demoted:* `injection` *(SQLi/NoSQLi/OS-cmd/CSV/GraphQL fuzzing — opportunistic only; SSTI, LFI, and header-inj remain active)*

## UNAUTH Lane Priorities

1. Secrets in JS / source maps / mobile bundles (check decoy patterns first).
2. Exposed unauth backends (GraphQL introspection, `/metrics`, Actuator, Hasura, Supabase weak RLS, Swagger, admin).
3. Unauth API discovery & BOLA.
4. Pre-auth bypass.
5. CI / supply chain *(never claim package namespaces)*.

## Key Sweep Rules

- **Challenge replay:** replay 403/406/captcha HTML/login HTML once through authenticated `hunt_browser.py` or `browse` MCP (`in-page fetch`). Challenge HTML never becomes `DEAD`.
- **Bidirectional cross-account matrix (`idor-x`):** A→A & B→B controls, then **both A→B and B→A**, plus unauth replay, plus one reversible write marker verified on owner and restored.
- **Disruptive tail** (after cross-account & stateless work return; **B is sacrificial**, A stays clean control):
  - Logout sequence: pre-logout baseline + access/refresh snapshot → logout → replay access token → replay refresh token → check protected resource.
  - Race / idempotency: start with 2 concurrent requests against a reversible own action; hard ceiling **5**.
  - Auth-failure checks: B only, concrete hypothesis, ceiling **3 attempts** (or 1 below lockout).
  - Stop immediately on first `429`, `Retry-After`, warning, captcha/MFA step-up, unexpected `401`, or lockout email.

## Stage C — Chaining & Scale Pass

Pair primitives across findings, angles (`PARTIAL`), and leads:

| Chain | Becomes |
|---|---|
| Upload / stored content + permissive origin/CORS | Account takeover |
| SSRF + open redirect or DNS rebind | Internal service / metadata reach |
| Info disclosure (IDs/emails/tenants) + IDOR | Mass extraction |
| Auth bypass + IDOR | Unauth mass PII |
| Bundle secret + accepting API | Privileged unauth access |
| Stacked minor OAuth flaws (redirect/state/reuse) | Code theft / ATO |
| Logic flaw + missing cap | High-impact scale abuse |
| Second-order planted value → sink | Stored impact |

Scale cap: ≤5 repeats (non-auth/own resource), ≤3 (identity-sensitive, B only). Record disproved chains as `DEAD`.
