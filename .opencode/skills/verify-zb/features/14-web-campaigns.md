# Web pages: campaigns, budgets, machines and permissions

`zb serve` embeds the web operator console and serves the admin-only
campaigns, budgets, machines and permissions pages behind the `zb_session`
cookie. The reviewer account sees only My findings and Settings, and admin
URLs land back on findings. This feature proves those pages in a real
headless Chromium browser at desktop 1280x800 and phone 390x844, driven over
the Chrome DevTools Protocol from Node's built-in `fetch`/`WebSocket` (no
Playwright or other npm package) against a disposable run store on loopback.

## Sub-features

- `web-skip-and-build`: the probe reads the page files from the checkout under test. A head without the campaigns, budgets, machines and permissions views prints `SKIP web`, exits 0 and writes no assertions; an absent or unusable Chromium (or a Node without global `fetch`/`WebSocket`) is also a SKIP. Missing `node`, `npm` or `cargo` fails. A full run builds `web` and the server from this checkout and records `web_build=ok` and `server_build=ok`.
- `web-session-and-seed`: `zb serve` starts on loopback with a run-local token, admin setup and a reviewer account succeed, three healthy machines check in through the plugin bearer endpoint and get a per-machine subagent cap through `POST /api/budgets`, admin logs in at 1280x800 and the server stops with `SIGTERM` exit 0.
- `web-campaigns-list-and-lifecycle`: the empty `/campaigns` list has New campaign and Budgets links; a campaign is created from the form, edited while prepared, started, stopped with confirmation, resumed, a second prepared campaign is discarded, and the list shows the running card with its program and hides the discarded campaign; API reads confirm every state.
- `web-budgets`: `/campaigns/budgets` starts with empty fleet tokens, saving `2` stores a 2,000,000-token warn budget, and a reload shows `2` again; API read-back confirms the stored budget.
- `web-machines`: `/machines` shows three healthy machine rows with Auto accept and Excluded switches; auto accept asks for confirmation, turns on and off, and excluded toggles on and off, each read back from `/api/machines`.
- `web-permission-waiting`: eight pending requests (five permissions, one question, two `needs_you`) are seeded through the plugin bearer route; the Overview waiting strip says `8 requests waiting for you`, the Permissions navigation count says `8`, all eight cards appear with the cascade refusal count shown, and after six decisions the strip and navigation say `1`.
- `web-decisions`: permission approvals `approve_once` and `approve_campaign` (creating a grant), refusal cascade closing only other pending permissions of the same campaign, machine and session, question answer, `needs_you` Done, and `needs_you` Dismiss each show their outcome on the card and confirm through the decided request API.
- `web-grants`: the campaign detail page lists the grant created by `approve_campaign`; Revoke removes it from the API and the Grants section disappears.
- `web-phone`: at 390x844 the same admin profile opens the campaigns list and detail, budgets, machines and the one remaining permission card, approves it once, and every page keeps `scrollWidth <= innerWidth + 1` (1px tolerance, `web-probe.mjs:657`); the last pending request count is 0.
- `web-reviewer`: a separate browser profile logs in as reviewer and lands on `/findings` titled My findings; the navigation has only My findings and Settings; `/campaigns`, `/campaigns/new`, `/campaigns/budgets`, `/machines` and `/permissions` each redirect to `/findings` with no admin heading or cards.
- `web-no-errors`: no JavaScript exception, console error/assert or log error is recorded across the admin, phone and reviewer pages.

## How to get to it (user POV)

- Admin sign-in at `/`, then Overview shows the waiting strip and the sidebar links to Permissions, Campaigns and Machines.
- Campaigns: `/campaigns` lists the current campaign and offers New campaign (`/campaigns/new`), Budgets (`/campaigns/budgets`) and the campaign link (`/campaigns/{id}`). The detail page has Start, Stop (with confirmation), Resume, Discard (prepared only) and the Grants section with Revoke.
- Budgets: `/campaigns/budgets` edits fleet and per-machine budgets and saves them whole from Save budgets.
- Machines: `/machines` lists each machine with health badge and the Auto accept and Excluded switches; auto accept asks before turning on.
- Permissions: `/permissions` shows request cards with Approve once, the campaign-allow label for the tool (`Allow this command for the campaign` for `shell`, `Allow any change to these files for the campaign` for `edit`, `Allow any command on this path for the campaign` for `external_directory`, else `Allow for the campaign`; `web/src/lib/requests.ts:122-127`), `Refuse +N other` when other permissions close with it (for example `Refuse +1 other`, `web/src/views/permissions/request-card.tsx:208`), Answer, Done and Dismiss; the Overview waiting strip links here and the navigation shows the waiting count.
- Phone: the same admin pages at 390x844 with the mobile header and drawer.
- Reviewer: sign-in lands on `/findings` (My findings); navigation shows My findings and Settings only, and admin URLs redirect to `/findings`.

## Driving it with scripts/control-zb

Preconditions:

- Create a fresh run with `scripts/control-zb new-run`; the probe expects campaign ids to start at `c-1`/`c-2` and no existing machines, campaigns or requests.
- The checkout under test has `web/src/views/campaigns/campaigns-view.tsx`, `web/src/views/campaigns/budgets-view.tsx`, `web/src/views/machines/machines-view.tsx` and `web/src/views/permissions/permissions-view.tsx`. It builds `web` (`npm ci --prefer-offline --no-audit --no-fund`, `npm run build`) and `zb` (`cargo build --locked --manifest-path <repo-root>/Cargo.toml --bin zb` after touching `crates/server/src/web.rs`) from this checkout; `node`, `npm` and `cargo` are required. No prebuilt binary is trusted.
- A usable headless Chromium is required: `WEB_PROBE_CHROMIUM` names the executable, else `chromium`, `chromium-browser`, `google-chrome` or `google-chrome-stable` on `PATH`. Node needs global `fetch` and `WebSocket`. Browser profiles live under `<run>/instance/` and the npm cache under `<repo-root>/target/web-probe-npm-cache`.
- All data is invented and written to the run store: admin password, reviewer account `verify-rev`, machines `hunt-box-1`..`hunt-box-3`, campaign `c-1`/`c-2`, and request ids chosen by the probe. No real store, credentials or host is touched, and no Docker, Compose, Discord webhook or external site is contacted.

- **Web probe.** Run `scripts/control-zb web-probe "$RUN"`. On a head whose page files are absent it prints `SKIP web: web pages absent: ...` (exit `0`, empty `web-assertions.txt`, reason in `web-probe.log`); an absent/unusable browser or Node without global WebSocket prints `SKIP web: no usable browser...` (exit `0`). A full run appends 42 `<name>=ok` lines to `web-assertions.txt` (the wrapper's `web_build`, `server_build`, `seed` and `server_start`, 37 driver steps, and `shutdown`), then prints `PASS web: campaign, budgets, machines and permissions pages at desktop and phone width` and exits `0`; any failed step writes `<name>=fail`, the failure detail in `web-detail.log`, and exits nonzero. The driver appends and never truncates that file or `web-detail.log`; a nonzero driver exit with no failed assertion appends `web_driver=fail`. A failed web or server build is `FAIL`, not a skip.
- **Evidence.** `<run>/evidence/web-assertions.txt` holds the assertion lines; `web-detail.log` holds one line per step and failing stack/context; `web-probe.log` holds a skip or prerequisite error; `web-browser-check.log` holds the Chromium preflight; `web-build.log` and `server-build.log` hold the two builds; `web-seed.log` holds `zb init` and program seed; `web-serve.log`/`.out` hold `zb serve`; `web-driver.log` holds the Node driver stderr. Browser profiles and the server token live under `instance/`.
- **Shutdown and cleanup.** The probe sends `SIGTERM` to `zb serve` and requires exit `0` (`shutdown=ok`); the server traps also clean up on interrupt. `scripts/control-zb cleanup "$RUN"` removes `instance/` (store, home, token, browser profiles) and keeps all `web-*` evidence; the shared npm cache under `target/` is left for the next run.

## Gotchas

- A head without the four page files is a SKIP, never a PASS: `web-assertions.txt` stays empty and `web-probe.log` records the missing file. Once the page files exist, a broken page is a FAIL (for example a changed Campaigns heading makes `campaigns_page=fail`); do not mutate the checkout under test or commit a mutation to prove a failure.
- The wrapper initializes `web-assertions.txt` and `web-detail.log` and writes the build, seed and server-start assertions before the Node driver starts; the driver must append, not truncate, so those four lines remain in the final file. A driver crash before its first assertion still leaves `web_driver=fail`; a failed step already leaves its own `<name>=fail`.
- `decision_done` waits for the closed card status (`p[aria-live="polite"]` text `Done` and all card buttons disabled); `Done` is already the open card's button label, so matching the card text alone would pass before the decision is rendered.
- The probe builds the server from the checkout it lives in, not from a previous binary; rust-embed only re-embeds the web bundle when the server crate recompiles, so the probe touches `crates/server/src/web.rs` before `cargo build --locked --manifest-path <repo-root>/Cargo.toml --bin zb`. It uses `target/debug/zb` under that checkout only.
- `web_build` needs npm; `--prefer-offline` reuses `<repo-root>/target/web-probe-npm-cache`, and a cold cache still needs network for package tarballs. A network failure fails web_build rather than skipping. `web/node_modules` and `crates/cli/web-dist` are gitignored build outputs.
- The probe does not add a Playwright or other npm dependency. Headless Chromium is launched with a throwaway profile, `--remote-debugging-port=0`, and `--remote-allow-origins=*`; clicks are trusted CDP mouse events and fills use native setters so React sees the input. If Chromium exits or exposes no DevTools port, or the Node runtime lacks global `WebSocket`/`fetch`, the preflight exits 42 and the probe prints `SKIP web`.
- `node` and `npm` are resolved to the real binaries behind version-manager shims (for example mise) before the probe pins `HOME`; a shim that reads the user's config fails under the pinned home. The web and server builds get a run-local `TMPDIR` (`<run>/instance/tmp`) so a small `/tmp` cannot fail the build.
- The seeded store is empty of machines and campaigns; the probe seeds `hunt-box-1`..`hunt-box-3` with a per-machine subagent cap of 2 so the campaign can start, and assertions assume `c-1` is the first campaign and `c-2` the discarded one. Pending waiting counts are 8 then 1 because refusing a permission closes only pending permissions of the same campaign, machine and session; another session's permission survives until the phone approves it (count 0). Request ids are invented and include the machine in the id.
- Admin and phone pages share one browser profile so the admin cookie carries across targets; the reviewer uses a second profile so its cookie and navigation are independent. Sideways-scroll checks use each page's `scrollWidth <= innerWidth + 1` at 390x844.
- The feature covers the campaigns, budgets, machines, permissions, grant and reviewer pages only; Overview content beyond the waiting strip, findings pages, active/hunts/events pages and settings forms are feature 07/12/13 or other features, not this probe.
