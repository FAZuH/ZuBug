---
name: vercel-bugbounty
description: >-
  Work the HackerOne Vercel program: live gate check, Tier 1 and Tier 2 asset
  scopes, what the program pays and rejects, local reproduction rules, and the
  lanes already closed in this workspace. Triggers: vercel bug bounty, HackerOne
  vercel, is X in scope for Vercel, Tier 1 OSS, Svelte/Next.js/Nuxt finding,
  what has already been tried. Filing mechanics and package format:
  @vercel-bugbounty-reporting.
---

# Vercel bug bounty

Program: HackerOne `vercel`, `https://hackerone.com/vercel`. Public, open, paid.
Verified 2026-11-03: `submission_state: open`, `offers_bounties: true`,
`i_must_verify_identity_to_submit: false`, 29 structured scopes, about $60k paid
per 90 days. The report page's own rail on the same date: $676,577 total,
$58,543 in 90 days, average award $1,198-$1,500, top award $2,842-$9,500.

## Gate check

Re-read the live record before each campaign; policy text changes without a
release note.

```sh
curl -sS -m 30 -H 'Content-Type: application/json' \
  -H 'Origin: https://hackerone.com' -H 'Referer: https://hackerone.com/vercel' \
  --data '{"query":"{team(handle:\"vercel\"){submission_state offers_bounties i_must_verify_identity_to_submit policy structured_scopes(first:100){edges{node{asset_identifier asset_type eligible_for_bounty}}}}}"}' \
  https://hackerone.com/graphql
```

Unauthenticated calls sometimes return 403. Retry later or use the saved copy in
the BugBounty workspace; do not treat the 403 as a program change. Compare the
policy string against the previous copy: a byte-identical policy means earlier
clause conclusions still hold.

## Asset classes

| Class | Assets | Band |
|---|---|---|
| Open source Tier 1 | Next.js, Nuxt, SWR, Svelte, Turborepo, AI SDK, Vercel CLI, Workflow, Flags, Nitro, vercel-labs/agent-skills, vercel-labs/skills | Highest OSS rate |
| Open source Tier 2 | Eve, chat, ms, SvelteKit, every other Vercel or vercel-labs repo | Lower OSS rate |
| Platform | vercel.com and `*.vercel.com`, v0, Vercel Sandbox, REST API and dashboard, deployments in projects you own | Platform table |

A defect in framework or library code that affects any operator is an open
source finding even when reproduced on a Vercel deployment. A defect that needs
Vercel hosting, build, edge, or tenancy is a platform finding.

Both Tier 1 skills repos and the Svelte, Next.js, Nuxt, and SvelteKit repos are
`SOURCE_CODE` scopes with `eligible_for_bounty: true`. A project's own
`SECURITY.md` overrides the program policy inside that repo; read it first.

Per-project vulnerability classes are published in the attachment the policy
links as `{F6792416}`. It is not visible to an unauthenticated session. Read it
signed in before filing; it decides which classes are lower priority.

## What pays

Wanted: authorization and authentication boundary breaches, account or session
takeover, RCE in the open source frameworks, cross-tenant data access, install
time and packaging bugs with real impact.

Required for every open source report:

1. A GitHub permalink to the affected file and line.
2. The affected published version, and the version range if known.
3. A zip with working PoC code that runs on that version.
4. The hacker alias visible on the account used for the PoC.
5. Reproducible on a stable release. Canary and RC count only when no stable
   release covers the range.

Missing asset or missing artifact moves the report to Needs More Info
automatically. A patch suggestion is optional and can earn a bonus.

## What gets rejected

Check a candidate against these before spending a day on it.

- Requires privileges the attacker would already need (`pre-privileged`).
- Requires a compromised browser, runtime, or other platform component.
- Malicious upstream input, unless the product exists to handle it.
- Destructive testing, DoS (OSS DoS is accepted by policy but never test it on
  Vercel infrastructure), MITM, CSRF on unauthenticated forms.
- Demo or reference code, esoteric or misconfigured setups.
- Vulnerable application code, or untrusted content used where the framework
  does not sanitize.
- Hardening, defense in depth, or an insufficient fix, unless it yields RCE.
- Local attacks on dev runtimes (`next dev`, `vercel dev`).
- Build tooling, provider packages outside the core SDK, SWC internals.
- Skill content problems where the skills infrastructure is not vulnerable.
- Scanner output, or a chain with an unrealistic step.
- A public zero-day patched less than a month ago, absent case-by-case approval.

## Duplicate rule

Vercel deduplicates by root cause and entry point, not by payload. A report
closed as a duplicate of another one stays closed even when the demonstrated
impact differs.

Worked example: the `npx skills add` install-root symlink was filed with a
systemd drop-in and an SSH key append, and closed as a duplicate of #4161614,
which used a different payload at the same entry point. Do not refile that root
cause with another sink.

## Working method

1. Pick an asset, then find the current version and the `main` state.
   ```sh
   npm view <package> version
   ```
   Read the release commit and the file you intend to cite; record both.
2. Look at recently changed, security-sensitive code: installers, renderers,
   path handling, token handling, archive extraction, config loaders.
3. Reproduce locally with the published package. No Vercel service, customer
   deployment, or shared infrastructure.
4. Build the negative control in the same harness: the same input with the
   vulnerable element removed must not fire.
5. Search for the cause publicly: advisories, issues, PRs, NVD, OSV, and the
   program's own reports while signed in.
6. Package it, then file with @vercel-bugbounty-reporting (draft process:
   @submit-report).

## Lanes already closed

Do not reopen without a new release or a new fix. All verified on 2026-11-03.

| Lane | Outcome |
|---|---|
| Next.js 16.4.4 middleware | Held against encodings, RSC, legacy header, method overrides; negative control with matcher removed also excluded |
| Nuxt 4.6.4 and SvelteKit 3.1.1 routing | Nuxt clean; SvelteKit canonicalization differential was application misuse, 5.9, below the Tier 2 bar |
| better-auth 1.7.15 (four lanes) | String `"false"` OAuth linking is publicly documented; SCIM, OAuth provider, SAML held |
| AI SDK 7.0.162 | SSRF filter blocked every literal and redirect vector; no prototype pollution |
| Vercel CLI 65.10.0 | Symlinks uploaded as strings, dev 404s, token redirect public as #16332 |
| Chat SDK 4.44.0 | Webhook forgery rejected on Teams, Twilio, Slack, Gmail |
| Turborepo 2.11.10 | Cache traversal contained; saved-credential routing is public #14878 |
| Workflow SDK 5.3.0 | Codec and entity guards held; dashboard not mounted |
| SWR 2.5.1 | Every verified issue already had a public issue or fix |
| Flags 4.4.0 | All cross-purpose JWE combinations rejected |
| Vercel Labs Skills | Install-root symlink verified, filed, closed as duplicate of #4161614 |

Open leads in the workspace: Svelte SSR case-duplicate attributes (verified,
unfiled), and the Kubernetes findings under a different program.

## Traps

- `offers_bounties` at team level is stale; a scope-level
  `eligible_for_bounty: true` plus policy text that does not suspend rewards is
  the real gate.
- The policy page is rendered text; fetch the GraphQL `policy` string so the
  comparison is byte-exact.
- Vercel's severity is CVSS 4.0 with adjustments for tier, default
  configuration, and beta status. A 3.1 score alone reads as an old report.
- The program pays for novelty and clarity, not volume. One reproduced chain
  beats five theoretical ones.
