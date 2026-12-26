# Campaigns, budgets, machines and plugin routes

`zb serve` keeps campaign settings, campaign lifecycle, machine health and plugin check-ins in `store.db` (schema v5) and exposes them with two credentials: `/api/budgets`, `/api/campaigns*` and `/api/machines*` are admin-only web routes behind a `zb_session` cookie, while `/plugin/check-in` and `/plugin/slots/{slot}` use the MCP bearer token and refuse a browser `Origin`. The same listener answers `GET /api/auth/check`, the role check the deployment proxy uses in front of `/board/*`. This feature proves that API surface against a disposable run on loopback.

## Sub-features

- `campaigns-admin-gates`: `/api/budgets`, `/api/campaigns` (and its sub-routes) and `/api/machines` need the admin `zb_session` cookie: no cookie is `401` JSON `{"error":"unauthorized"}`, a reviewer cookie is `403`, a `POST` with a foreign `Origin` is `403`, and an unsupported method gets `405` with `Allow`.
- `campaigns-budgets`: `GET /api/budgets` returns the defaults (`fleet:{}`, `machines:{}`, `warn_grace:{percent:120,seconds:300}`); `POST /api/budgets` saves the whole object, a round-trip reads it back, invalid shapes are `400`, and replacing with empty objects removes the stored budgets.
- `campaigns-lifecycle`: `GET /api/campaigns` lists newest first with `count`/`total` and `limit`/`offset`; `POST /api/campaigns` creates the one `prepared` campaign (`201`, a second is `409`); `POST /api/campaigns/{id}` updates while prepared; `DELETE` discards a prepared one (`204`, otherwise `409`); `POST /start` picks a healthy coordinator when null, is `409` while another runs, and ends a stopped campaign; `GET /api/campaigns/{id}` returns campaign, usage, limits, stops, waiting, findings and grants; `POST /stop` records a fleet admin stop; `POST /resume` clears admin and under-limit budget stops, or is `409` while a stop remains.
- `campaigns-machines`: `GET /api/machines` lists `name`, `healthy`, `problems`, `last_check_in`, `zb_version`, `auto_accept`, `assignment` and `warnings`; an unhealthy check-in reports `workspace`/`model`/`context_watch`; `POST /api/machines/{name}` stores `auto_accept`.
- `campaigns-plugin-auth`: `/plugin/check-in` and `/plugin/slots/{slot}` accept only the bearer token: no token, the wrong token and a web session cookie are `401` JSON; a valid token with a foreign `Origin` is `403`.
- `campaigns-plugin-check-in`: an unsupported `api` is `409` and records the machine's `version` problem; a session without `counts` is `400`; an idle check-in answers `campaign:null`; an assigned check-in returns `assignment`, `task_label`, `joined_at`, `limits`, `warn_grace`, `auto_accept`, `gone_slots`, empty `open_requests`/`decisions` and the strictest applicable `stop`; token reports merge by maximum per field, ignore `cache_read` and exclude `counts:false`; reported findings and `quota_wait_until` reach the campaign detail.
- `campaigns-plugin-slots`: `PUT /plugin/slots/{slot}` grants with `expires_at`, repeats the same slot id, refuses with `machine_cap`, `fleet_cap` or `stopped`; listing a slot in `check-in.slots` renews it; an unheld listed slot lands in `gone_slots`; `DELETE` frees it (`204`, repeat safe).
- `campaigns-proxy-auth-check`: `GET /api/auth/check` (the proxy's forward-auth call for `/board/*`) answers `401` without credentials, `200` with `X-ZuBug-Role: agent` for the bearer, `200` with `X-ZuBug-Role: operator` for the admin cookie, `401` for a wrong bearer even with a valid cookie, and `403` for a foreign `Origin`.

## How to get to it (user POV)

- In the web app: Settings → Budgets saves the fleet and machine budget object; Campaigns creates, edits, starts, stops, resumes and discards campaigns; Machines shows health and toggles auto-accept. These call `/api/budgets`, `/api/campaigns`, `/api/machines`.
- The plugin polls `POST /plugin/check-in` with its bearer token every few seconds and asks `PUT /plugin/slots/{slot}` for a subagent slot, then frees it with `DELETE`.
- The deployment proxy calls `GET /api/auth/check` before forwarding `/board/*` to the board server, and forwards `/plugin/*` to `zb serve` with the bearer token unchanged.

## Driving it with scripts/control-zb

Preconditions:

- `RUN=$(scripts/control-zb new-run)`; use a fresh run. The probe seeds `hackerone/acme` and `hackerone/acme/cache-poison` itself and expects the run's campaign ids to start at `c-1` and stored budgets to be empty.
- `scripts/control-zb build` has produced the binary this PR head needs, or `ZB_BINARY_PATH` points at it. A binary without the schema v5 routes fails these checks at the first `/api/budgets` call (`404`), not at setup. `doctor` is not required by this probe, though the baseline `doctor` may be run first.
- The probe starts its own `zb serve` on an ephemeral loopback port with a run-local `0600` token file; token, curl header file and cookie jars live under `<run>/instance/`, never in evidence.
- `python3` and `curl` are available (the skill's dependencies). It does not start Docker, Compose, Caddy, the board server or any deployed lab instance.

- **Campaigns probe.** Run `scripts/control-zb campaigns-probe "$RUN"`. Exit code `0`; `campaigns-assertions.txt` lines are all `<name>=ok`: `server_start`, `web_version`, `admin_setup`, `reviewer_account`, `reviewer_login`, the `proxy_*` auth-check role checks, `gate_*` admin/reviewer cuts, `origin_refusal_*`, `budgets_*`, `plugin_*` bearer/Origin/400/409 checks, `checkin_*`/`usage_*`/`machines_*`, `campaigns_*`, `slots_*`, `budget_stop_*`/`budgets_raise_resumes`/`budget_change_auto_running`, and `shutdown`.
- **Version and public proof.** `<run>/evidence/campaigns-http-version.json` has `api_version` and no store path; the server's startup lines are in `campaigns-serve.log`/`.out`.
- **Gate and auth-check proof.** `<run>/evidence/campaigns-http-gate-*.json` and `campaigns-http-origin-*.json` hold the `401`/`403` bodies; `campaigns-http-auth-agent.headers` and `campaigns-http-auth-operator.headers` carry `X-ZuBug-Role: agent`/`operator`.
- **Machine and plugin proof.** `campaigns-http-checkin-*.json` holds idle, auto-accept, unready, assigned, renewed-slots and budget-stop answers; `campaigns-http-machines-*.json` holds the health, warning and assignment rows; `campaigns-http-plugin-*.json` holds the bearer, Origin and bad-input refusals; the `campaigns-http-slot-*.json` files show granted, `machine_cap`, `fleet_cap` and `stopped`.
- **Campaign and budget proof.** `campaigns-http-campaign-*.json` holds create/update/list/detail/start/stop/resume answers including the `409`s, `findings` and `waiting` detail, and `campaigns-http-budgets-*.json` the default, replacement, validation, clearing and stop-clearing budgets. `campaigns-seed.log` records the program/finding seed and the `finding set cache-poison state=poc_verified` event.
- **Shutdown and cleanup.** The probe sends `SIGTERM` and requires exit `0` (`shutdown=ok`); `scripts/control-zb cleanup "$RUN"` removes `instance/` and keeps `campaigns-*` evidence.

## Gotchas

- This round implements campaigns, budgets, machines, `/plugin/check-in` and `/plugin/slots/{slot}` only: `/api/requests`, `/plugin/requests`, grant revoke and Discord are not present, so `open_requests`, `decisions` and `grants` are checked as empty and must not be reported as verified permission flows.
- Campaign ids are sequence-based per store (`c-1`, `c-2`, ...) and the probe asserts them; rerunning in a shared run where campaigns already exist fails at create. Use a fresh `RUN`.
- The finding count relies on a `finding_set` event dated at or after the campaign start; the probe starts `c-3` and then runs `zb finding set cache-poison state=poc_verified` before reporting the ref. A finding created at the threshold should also count from the contract's creation rule, but this probe's stable path uses the state event so it does not assume an unrelated finding path.
- The slot TTL is 90 s; the probe checks grant, retry, renewal through `check-in.slots`, `gone_slots` for an unheld slot and delete, not elapsed-time expiry (it does not sleep 90 s).
- Machine health gating (an unhealthy machine gets no work or slot) is checked only as `/api/machines` reporting `healthy:false` and `problems`; the probe starts work on the healthy `hunt-box-1`. Do not claim unhealthy-machine work refusal from this probe alone.
- The deployed proxy and board server are not started here: the probe covers `/api/auth/check` (the forward-auth role contract) and `/plugin/*` bearer pass-through semantics locally. Live Caddy `/board/*` checks live in `deploy/zb-serve/test-compose-up.sh` (not run by this probe); the Agent Board server's own tests and socket API are covered by the board-server feature (`board-probe`, feature 11) where present.
- Budget stops are stored once reached and stay until a budget change puts usage under the limit or `resume` clears them; the probe covers a fleet `tokens` `soft` stop, a blocked `resume` (`409`) and auto-return to `running` when the budget is raised.
- The embedded web shell at `GET /` is not part of this feature; in a fresh worktree without the gitignored `crates/cli/web-dist/` build it returns `404` while these API routes answer normally (see feature 07's web-dist precondition).
