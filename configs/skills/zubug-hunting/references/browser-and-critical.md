# Browser Walk (P04b) & Critical Hunt (P05b)

Adapted from `mdpsec/bug-bounty-hunting-prompts` + BBHunt (MIT).

## Tooling (`scope_proxy.py` + `hunt_browser.py` + OpenCode `browse` MCP)

- **Proxy-enforced scope:** start `scope_proxy.py` with `scope-hosts.txt` before active testing; out-of-scope hosts drop with 403 before leaving. Dump/replay captured `.flow` files instead of using Burp.
- **Isolated profiles:** run A and B in separate `hunt_browser.py` profiles (`chromium` or `camoufox`), or open scoped `browse` MCP tabs with `allowedOrigins` matching `scope-hosts.txt`.
- **`browse` MCP rules:** use `tabs(action: "new", allowedOrigins: [...])`, `execute`, `network`, `screenshot`, and `handoff()` for interactive CAPTCHA/MFA. Never open bounty platforms or personal accounts; close agent tabs when done.

## Phase 4b — Authenticated Browser Walk (uploads first)

- Record every visited route in `browser/coverage.jsonl` (`pending` before testing, terminal after verdict).
- **Uploads first:** profile picture, avatar, document, attachment, import — test oversize, MIME/ext mismatch, double extension (`x.php.png`), path-traversal filename, SVG/HTML active render, EXIF metadata.
- Then walk UI-reachable IDOR/access control, OAuth/SAML/SSO, DOM XSS, `postMessage`, CSRF, client-only paywalls, hidden routes, disabled controls, and JS-injected IDs.

## Phase 5b — Critical Hunt Portfolio

- Track exploration in `approaches.jsonl`:
  `{family, mechanism, surface, status: unexplored|active|blocked|partial|confirmed, evidence, blocker, next_test}`
- Keep multiple incompatible routes alive; pivot away from families that converge on dead ends.
- **Primitive-to-chain tracing:** for every primitive, trace attacker-controlled value, lifetime, affected object, trust boundary, and downstream consumers (caches, persistence, identity, async jobs, parsers, callbacks, privileged ops).
- **Before claiming `CONFIRMED-CRITICAL`:** run an independent adversarial disproof check (`escalator` / `strategist`) against reachability, prerequisites, reproducibility, scope, and impact.
