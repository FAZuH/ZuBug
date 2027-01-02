# Attribution

ZuBug's hunting, verification, escalation, triage, and pre-submit review prompts
are adapted from the following MIT-licensed repositories by `@mdp_sec`:

- [mdpsec/bug-bounty-hunting-prompts](https://github.com/mdpsec/bug-bounty-hunting-prompts) (MIT License) —
  Phase 0–10 live web/API workflow, eligibility-driven sweep matrix,
  bounded non-destructive verification, escalation, triage floors, and
  offline self-duplicate convergence.
- [mdpsec/should-i-submit](https://github.com/mdpsec/should-i-submit) (MIT License) —
  read-only hostile pre-submit review protocol, manifest hash lock,
  three-axis verdict, failure attributions, action safety classes, and
  readiness scoring caps.

The BBHunt architecture concepts (two linked graphs, frontier queue, 3–5 host
groups, Pass 1.5/1.6/2/2.5 gates, full-policy verbatim quote verification,
exhaustion rule, 30-minute blocker timeout, and decoy/cache reliability rules)
come from public `@mdp_sec` write-ups.

```text
MIT License

Copyright (c) 2026 Bug Bounty Hunting Prompts contributors
Copyright (c) 2026 Should I Submit This contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
