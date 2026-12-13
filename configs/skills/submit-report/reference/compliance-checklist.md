# Vendor / platform compliance checklist (generated view)

Compliance rows are recorded with `compliance_set(ref: <ref>, ...)` and rendered
to `.scratch/stages/10_HUNTER_COMPLIANCE.md`; rule texts live in the
versioned Rust registry (v1), and the numbered list below is the binding
copy the registry test checks against the rendered view. Stored statuses:
`PASS`, `PASS_NOTE`, `FLAG`, `NA`; evidence is required on PASS, PASS_NOTE
and FLAG. This file is internal: never paste it or its rule table into a
submission.

## Rules (registry v1)

1. Program public, open, paid
2. Tested asset and vulnerability class pass @zubug-scope
3. Out-of-scope assets untouched
4. Testing only on authorized targets; no customer data or instances
5. No scanners, automated tools, DoS, or load on production
6. Banned test classes avoided (social engineering, physical, etc.)
7. Vendor AI-generated / low-effort clause
8. One vulnerability per report
9. Impact to the target's security posture stated
10. Affected version and artifact identified
11. Clear reproduction and negative controls
12. PoC attachment: allowed, sanitized, or intentionally absent
13. Severity / taxonomy consistent with the evidence
14. Required fields and length limits
15. Submission quota and draft state
16. Confidentiality / no public disclosure
17. Report filed through the platform; communication through its channels
18. Credentials / tenant rules (if the brief provides them)
19. No PII, secrets, customer data, or private lab paths
20. Report text matches the evidence package
21. Test environment disclosed; synthetic inputs named
22. Live rules re-checked on submission day
23. Hold respected; explicit approval names this report and action
24. AI accountability: the report owner remains responsible for AI-assisted content, which a human reviewed and validated
25. Hacker in the loop: no fully autonomous testing or filing; a human investigated, validated, and confirmed before submission
26. Evidence stays on the report, never on a third-party hosting service
27. No out-of-band contact with maintainers, vendors, or program teams

## Screenshot review (pre-submission)

Judgment, not coded: when the user supplies a screenshot of the platform
form, classify every banner as informational or blocking, confirm each
attachment named in the form is visibly present, and answer continue/stop
with the blocking items only. The screenshot is the source of truth for
what the form shows; garbled dictation of its contents is ignored.
