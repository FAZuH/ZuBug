# Phase 0 (Recon) & Phase 1 (Tenant / Account Access)

Adapted from `mdpsec/bug-bounty-hunting-prompts` (MIT).

## Phase 0 — Lightweight Unauthenticated Recon (`scout`)

- **No noisy scanning:** skip Amass, Naabu, Gau, DNSx, Nuclei, GitHub scanning, default creds, broad wordlist fuzzing.
- **Host-group sizing:**
  - Exact target: never enumerate a wildcard.
  - Wildcard: cap preflight at **200 hosts** → prioritize `app|api|auth|account|id|login|portal|dashboard|console|admin|www` → probe live hosts (`httpx` or curl/Python) → keep top **10 live hosts**.
  - Group into **3–5 related hosts** per hunt (hard cap 5 hosts/task, domains separate) by redirects, shared sign-in, page titles, or api/staging names.
- **Two-pass functional sibling promotion:** promote evidence-backed first-party siblings (redirects, forms, XHR/fetch, WebSockets, visible links) into `functional-sibling-hosts.tsv` (`host\trole\tevidence`), ignoring CDN/analytics/captcha/payment/3rd-party IdPs, then rerun the scope filter.
- **Minimal JS & API specs:**
  - Download ≤20 in-scope `.js`/`.mjs` files seen in traffic (no source maps). Grep for `/api/`, `/graphql`, auth, upload, billing, tenant, role, OAuth.
  - Import OpenAPI/Swagger/Postman **only if already seen** in traffic/links/JS (≤3 URLs, 10 MiB, 20s). Never guess doc paths.
- **Shape normalization:** collapse numeric IDs → `/{id}`, UUIDs → `/{uuid}`, 32+ hex → `/{hash}` into `recon-shapes.txt`.
- **Target graph outputs:** `scope-hosts.txt`, `functional-sibling-hosts.tsv`, `recon-shapes.txt`, `operation-candidates.jsonl`, `threat-model.json`.

## Phase 1 — Tenant / Account Access (`environment`)

- **Supplied credentials first:** check platform credential status/instructions before signup (handles passwordless magic-link accounts and platform-required email domains).
- **A & B accounts (`zele` + `deadbolt`):**
  1. Native signup using `zele` for email OTP/verify links (fresh address per signup when supported).
  2. Researcher-owned social identity (if visibly offered; clear target-origin storage only; never share between A and B).
  3. One platform-alias retry if domain rules require it.
  - Store secrets only in `deadbolt` (`deadbolt run` / `deadbolt ask`) — never in `zb`, receipts, or logs.
- **Hard-blocker shortcut:** post-auth walls (KYC, payment, invite, residency) stop the ladder immediately; auto-decline money, ID/KYC, or DNS changes.
- **MFA & TOTP:** skip optional MFA. Decode mandatory TOTP locally (`zbarimg` + `oathtool`), store refs in `deadbolt`, else mark `MFA session-only`.
- **7-category resource graph** (empty account ≠ usable access; provision minimal free-tier/trial objects; B creates its own equivalents):
  1. `tenant-account`
  2. `primary-business-object`
  3. `workflow-instance`
  4. `upload-attachment`
  5. `invitation-member`
  6. `subscription-order-entitlement`
  7. `status-transition`
  - Mark each `usable | gap | not-exposed`.
- **Authenticated walk:** URL union → walk (`hunt_browser.py` or `browse` MCP through `scope_proxy.py`) → diff traffic against P00 → auth-only JS chunks → shape collapse → parallel `OPTIONS` probe over ≤300 shape-roots.
- **Set `ACCESS MODE`:** `RICH` | `PARTIAL` | `UNAUTH`. An up-front no-account decision still writes the resource graph and `phase-01-access.md` with `UNAUTH`.
