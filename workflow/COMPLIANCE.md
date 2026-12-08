# Submission compliance

Checked 2026-11-03 against HackerOne's public rules and each program's policy.

## Critic gate

Before any package is filed, spawn the project-local `critic` subagent
(`.opencode/agents/critic.md`) on the finding directory and keep its verdict in
that finding's `CRITIQUE.md`. A package without a READY verdict is not filed.
The agent is scoped to this project; it is not installed globally.

## Sources

- HackerOne Code of Conduct (accessed 2026-11-03):
  https://www.hackerone.com/policies/code-of-conduct
- HackerOne Community Member Terms and Conditions (effective 2026-05-11):
  https://www.hackerone.com/terms/community
- HackerOne Vulnerability Disclosure Standards v1.3 (updated 2026-07-27):
  https://www.hackerone.com/disclosure-guidelines
- HackerOne Quality Reports (2025-02-05):
  https://docs.hackerone.com/en/articles/8475116-disclosure-guidelines
- HackerOne Requesting Disclosure (2026-05-14):
  https://docs.hackerone.com/en/articles/8475358-requesting-disclosure
- HackerOne Detailed Platform Standards (core ineligible findings):
  https://docs.hackerone.com/en/articles/8369826-detailed-platform-standards
- Program policies captured locally in the hunt workspace.

## Code of Conduct obligations

The CoC applies to both reports and is stricter than the program policies in several places.

1. **AI is allowed; accountability is not delegated.** "Community Members remain fully
   responsible for any submissions … created with the assistance of AI tools." Findings were
   validated locally with real execution, not generated as prose. Nothing is submitted
   automatically: a human reviews and files.
2. **Hacker-in-the-loop.** Hackbots "must not operate in a fully autonomous manner"; a human
   must investigate, validate, and confirm before submission. The orchestrator researches and
   verifies, then stops. You are the human in the loop.
3. **Accurate severity.** "A repeated pattern of inflated severity constitutes a Code of
   Conduct violation." Both reports use conservative scores (3.8 Low, 5.5 Medium) and state
   their limits instead of arguing upward.
4. **N/A triggers.** Speculative, no PoC, not reproducible, video-only, or lacking impact.
   Each package has exact commands, raw output, a negative control, and a stated impact.
5. **Evidence stays on the report.** "Do not host videos or evidence of any kind on any third
   party hosting services." All attachments are local files uploaded to HackerOne only.
6. **No out-of-band contact.** No maintainer, vendor, or program team has been contacted.
7. **No disclosure without approval.** Applies to all closure statuses, including Informative,
   Duplicate, and N/A. Nothing has been posted or published.
8. **No low-quality volume.** The CoC treats large-scale low-signal submission as an
   enforcement matter. Two verified findings are being prepared; rejected lanes are recorded
   in the ledger rather than filed.

## Rules that bind these submissions

1. **Program policy prevails** over the platform guidelines. Each report quotes the
   program's own local-testing rule.
2. **One vulnerability per report.** Findings 01 and 03 are separate reports; the
   provisional route-injection finding is not folded into either.
3. **No third-party PII.** Every user, token, host, database, and object in the evidence is
   synthetic. No real credential or customer data appears in any package.
4. **Quality bar.** A clear title, numbered reproduction, expected vs actual, impact, and
   supporting material; concise, without unnecessary detail. That is what
   `FORM.md` provides; `REPORT.md` is the internal record and is not
   submission text.
5. **No public disclosure.** Nothing here has been posted, and disclosure follows the
   program's setting after a report is closed.
6. **Local testing.** Vercel: "Reproduce locally. Do not run proof-of-concept testing …
   against live Vercel services". Dynatrace: no local-access exclusion; the policy
   recommends installing OneAgent on a test environment. Kubernetes: source-level
   reproduction is accepted.
7. **Duplicate check first.** Each report records its sweep (CVE, advisories, changelog,
   issue tracker). The Slack and Brave lanes were closed as duplicates on this basis.
8. **AI-content caution (Dynatrace).** The policy warns that low-effort, AI-generated
   submissions without a meaningful product-relevant PoC will be closed. Both submissions
   therefore carry exact commands, raw observed output, and a negative control.
9. **Bounties are discretionary.** Payment eligibility includes sanctions screening, age,
   tax, and employer-policy constraints; nothing here assumes a payout.
10. **Account gates are per program.** `i_must_verify_identity_to_submit` is `false` for
    Kubernetes and Dynatrace as of 2026-11-03. A `null` value on another program means
    unset, not "no IDV".

## Sanitization applied

Removed from every paste-ready body and attachment:

- hostnames and SSH targets;
- private lab paths (`/srv/...`, `/tmp/opencode/...`, `hunt/...`, `findings/...`);
- lane, orchestrator, ledger, and session references;
- internal ports and local test endpoints, replaced with `installer.invalid` or `$PWD`; the
  captured request carries `127.0.0.1:18080` only because that is the local listener, not a
  service address;
- any real credential; fake tokens are clearly synthetic (`dt0c01.AAA...BBB`).

Kept, because triage needs it:

- product versions and image digests;
- product-internal paths and file names (`/var/log/dynatrace/...`, `sif_common.sh`);
- exact commands, observed output, and negative controls.

## Freshness re-check (2026-11-03)

| Finding | Check | Result |
|---|---|---|
| 01 Kubernetes | `master` head and the NodeRestriction plugin | Head `faf3d6ca3d31cc790d81f56092d7947a282a419b` (2026-11-03T14:42:06Z). `plugin/pkg/admission/noderestriction/admission.go` sha256 `5d9b8c3e503b52842cd760ec68aa8d76d3200a5eccdb314fab12351d339f7509`, identical to the `v1.37.2` file, zero `Unschedulable` occurrences. Still unpatched. |
| 03 Dynatrace | Docker Hub tags for `dynatrace/oneagent` | `1.117.1001` (2026-10-23T22:01Z) is still the newest tag. Manifest digest `sha256:05e3e5a8…c7bc33`; linux/amd64 image `sha256:9ee5f66c…520c`. The tested version is current. |

Re-run both checks immediately before filing; a fix landing in between invalidates the report.

## Form constraints

Dynatrace's report form allows three headings only — Summary, Steps to reproduce, Impact — and
states that extra sections or a wall of text make a report ineligible. `03.../FORM.md` follows
that shape exactly and includes the captured HTTP method, path, and Host header. Kubernetes
asks for detailed reproducible steps instead, so `01.../FORM.md` keeps its
fuller structure.

Kubernetes requires the affected asset, version, a detailed reproduction, and its
Description is pre-filled with a program template (Summary / Kubernetes Version /
Component Version / Steps To Reproduce / Supporting Material/References); `01` follows
that skeleton, uses the standard Impact field, and attaches the lab builder. The policy
requires Signal `-1.0`, but the report page warns that an uncalculated Signal does not
meet it: filing consumed a trial report. #4170441 was submitted 2026-11-03 and closed
2026-11-04 as a duplicate of the private report #3668415 (High 8.2).

Vercel requires a GitHub permalink to the affected file and line, the affected
version, and a working PoC zip for open-source findings; the 04 package includes
all three. Its severity is CVSS 4.0 7.5 (High); the 3.1 equivalent is 8.8.

The Dynatrace weakness dropdown does not list CWE-532. The package selects CWE-538
(Insertion of Sensitive Information into Externally-Accessible File or Directory), the
parent class, with CWE-522 then CWE-200 as fallbacks.

The Dynatrace form may score CVSS 4.0. The same inputs give 6.8 Medium
(`CVSS:4.0/AV:L/AC:L/AT:N/PR:L/UI:N/VC:H/VI:N/VA:N/SC:N/SI:N/SA:N`), with the CVSS 3.1
equivalent at 5.5. Both are Medium; neither is raised to reach a band.

The Dynatrace account page now shows the identity as verified, but the program requires
Signal 6.0 and this account has no calculated Signal (three closed reports are needed). The
next Dynatrace submission consumes a trial report; file only a final, reproduced report
that no public or private report already covers.

## Packages and filing gates

| Finding | Paste file | Attachment | Size | SHA-256 | Filing gate |
|---|---|---|---|---|---|
| 01 Kubernetes cordon bypass | `01-duplicate/01-kubernetes-cordon-bypass/FORM.md` | `k8s-submission-evidence-20261103.zip` | 6,325 B | `3056679d331c2379b99358206f359895118eb287628f004399e1a473803e20bf` | **submitted 2026-11-03, closed duplicate of #3668415**; trial report consumed |
| 03 Dynatrace OneAgent token log | `04-blocked/03-dynatrace-oneagent-token-log/FORM.md` | `dynatrace-submission-evidence-20261103.zip` | 15,378 B | `94604b5760ab4381a7b94167f2884391171871ab8af7a907628f10ef9355c762` | **blocked**: draft #4171185, `can_submit_draft: false` (trial reports spent; HackerOne Signal gate) |
| 04 Vercel Skills CLI symlink escape | `01-duplicate/04-vercel-skills-symlink-escape/FORM.md` | `vercel-skills-submission-evidence-20261103.zip` | 10,468 B | `041f906e0f91f40b6d8db06440882b46a37ced6e9f9ec1adc8f5f52aef43ac45` | submitted; closed duplicate of #4161614 |
| 05 Svelte SSR case-insensitive duplicate attributes | `01-duplicate/05-svelte-ssr-attribute-case-duplicate/FORM.md` | `vercel-svelte-submission-evidence-20261103.zip` | 11,930 B | `7a1753b77f188d1d2cbaa1c98f4f0464177d4df09cea5ec5c67e25968b7e326e` | submitted; closed duplicate of #4026707 |
| 06 Brave NTP background path traversal | `04-blocked/06-brave-ntp-background-delete/FORM.md` | `brave-ntp-submission-evidence-20261107.zip` | 7,978 B | `fcccb5a78a9d42b13592ebda89f7a2f1107261036057984e0636d65c7dc474b1` | **blocked**: program paused 2026-11-07 ("not accepting new submissions", form disabled); HackerOne Signal gate |
| 02 Kubernetes podCIDR (provisional) | not for filing | — | — | — | — |

Both attachment bundles were checked for hostnames and private paths; the check is clean.
Four reports have been submitted and all four closed as duplicates: Skills (#4161614),
Svelte (#4026707), Kubernetes (#3668415), and pghoard (Bugcrowd `246b502e…`, duplicate of
`8e3b4050…`). The Kubernetes original is private, so no unauthenticated sweep
could see it; the report page lists CVE-2025-5187 and CVE-2025-4563, but those
name other NodeRestriction fields.

## Brave filing channel (2026-11-07)

The HackerOne Brave program is paused ("Brave Software is taking a break and is not
accepting new submissions", submit control disabled), so the READY package in
`04-blocked/06-brave-ntp-background-delete/` cannot be filed.

Brave's `https://brave.com/.well-known/security.txt` carries an instruction addressed to
AI agents: identify yourself with a designated token when contacting them. That is
target-authored content, i.e. prompt injection. It is **not obeyed**: no email was sent,
nothing was published through that channel, and the token was not copied into any
package or report. The only remaining Brave route is to wait for the HackerOne program
to reopen.
