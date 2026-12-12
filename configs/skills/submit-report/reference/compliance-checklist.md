# Vendor / platform compliance checklist

Copy this file to `<finding>/.scratch/COMPLIANCE.md` and fill it from live
sources on the date checked. It is internal: **do not paste this file or its
rule table into the submission.**

## Sources

- Program brief: `<url>` - checked `<date>`, state `<state>`.
- Vendor disclosure policy / supplemental terms: `<url>` - checked `<date>`.
- Platform standard disclosure terms, T&C, reporting docs: `<urls>` - checked `<date>`.
- Form read-back: title `<n>`, description `<n>`, target `<label>`, severity
  `<label>`, attachments `<n>`, terms `<checked/unchecked>`, saved `<state>`.

## Checklist

| # | Rule / requirement | Status | Evidence / note |
|---|---|---|---|
| 1 | Program public, open, paid | | |
| 2 | Tested asset and vulnerability class pass @zubug-scope | | |
| 3 | Out-of-scope assets untouched | | |
| 4 | Testing only on authorized targets; no customer data or instances | | |
| 5 | No scanners, automated tools, DoS, or load on production | | |
| 6 | Banned test classes avoided (social engineering, physical, etc.) | | |
| 7 | Vendor AI-generated / low-effort clause | | |
| 8 | One vulnerability per report | | |
| 9 | Impact to the target's security posture stated | | |
| 10 | Affected version and artifact identified | | |
| 11 | Clear reproduction and negative controls | | |
| 12 | PoC attachment: allowed, sanitized, or intentionally absent | | |
| 13 | Severity / taxonomy consistent with the evidence | | |
| 14 | Required fields and length limits | | |
| 15 | Submission quota and draft state | | |
| 16 | Confidentiality / no public disclosure | | |
| 17 | Report filed through the platform; communication through its channels | | |
| 18 | Credentials / tenant rules (if the brief provides them) | | |
| 19 | No PII, secrets, customer data, or private lab paths | | |
| 20 | Report text matches the evidence package | | |
| 21 | Test environment disclosed; synthetic inputs named | | |
| 22 | Live rules re-checked on submission day | | |
| 23 | Hold respected; explicit approval names this report and action | | |
| 24 | AI accountability: the report owner remains responsible for AI-assisted content, which a human reviewed and validated | | |
| 25 | Hacker in the loop: no fully autonomous testing or filing; a human investigated, validated, and confirmed before submission | | |
| 26 | Evidence stays on the report, never on a third-party hosting service | | |
| 27 | No out-of-band contact with maintainers, vendors, or program teams | | |

## Screenshot review (pre-submission)

When the user supplies a screenshot of the platform form, review it before
continuing:

- Read every visible field against `FORM.md` front matter: the asset/target
  selected is exactly the front-matter `target` (no wildcard or neighbouring
  asset), and weakness, CWE and severity match.
- Confirm each attachment named in the form is visibly present.
- Classify every banner as informational or blocking.
- Answer continue/stop with the blocking items only.

The screenshot is the source of truth for what the form shows; garbled
dictation of its contents is ignored.

Status values: **PASS**, **PASS (note)**, **FLAG**, **N/A**.

## Verdict

`<No rule violation found / list the violations.>`

Open flags and decisions:

1. `<flag>` - `<decision or owner>`.
2. `<flag>` - `<decision or owner>`.

## Attachments

`<None / list>`. If attached: sanitized, no keys, profiles, private paths, real
credentials, or customer data. Platform and vendor attachment limits: `<quote>`.
