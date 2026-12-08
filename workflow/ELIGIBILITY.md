# Eligibility snapshot 2026-11-04

Which paid programs can this account submit to without spending a trial report.

## Method

Signed-in Brave session, HackerOne GraphQL (CSRF token from the page meta tag):

```
opportunities_search(query: {}, filter: {}, from: 0, size: 100)   x5 pages
  nodes { handle name offers_bounties submission_state }
team(handle: "<handle>") { submission_state offers_bounties signal_requirements_setting { target_signal } }
```

Only the personalized directory is visible this way: 447 listed programs. A program
outside that list is not covered.

## Population

| Filter | Count |
|---|---|
| Listed for this account | 447 |
| `offers_bounties` and `submission_state = open` | 151 |
| ... with **no** signal requirement row | **0** |
| ... at `-1.0` (the floor) | 5 |
| ... at `0.0` | 64 |
| ... at `1.0` or above | 82 |

Signal requirement is never absent on a paid, open program. There is no paid program
that accepts a submission without a trial report while the account's signal is below
the requirement.

## Uncalculated signal fails even the floor

`https://hackerone.com/kubernetes/reports/new`, rendered text:

```
Caution!
Kubernetes enforces a Signal Requirement that you do not currently meet. Submitting now
consumes a trial report.
Signal Required: -1.0
Your past-year Signal: not yet calculated — needs three closed reports
```

So `-1.0` is not a bypass: an uncalculated signal does not meet it either. Every one of
the 151 paid programs is trial-gated for this account today.

## Consequence

The account submitted three reports on 2026-11-03 (#4170110, #4170303 both Vercel, and
#4170441 Kubernetes), all closed as duplicate. Each went to a program whose requirement
the account did not meet, so each spent a trial report, and no duplicate restored one.
Draft #4171185 reports `can_submit_draft: false`.

Filing is blocked platform-side until a report of ours is Triaged or Resolved, or the
90-day pause ends. Lanes therefore build verified packages, not submissions.

## Floor programs (requirement -1.0)

| Handle | Program | Paid scopes | Local-auditable assets |
|---|---|---|---|
| `kubernetes` | Kubernetes (CNCF) | 62 | 52 SOURCE_CODE repos |
| `crypto` | Crypto.com | 34 | `crypto-org-chain/chain-main`, `crypto-com/chain-tx-enclave`, 2 smart contracts |
| `1win_com` | 1win | 15 | 3 Solana programs |
| `six-group` | SIX Group | 60 | 7 app-store listings, CIDR ranges |
| `affirm` | Affirm | 7 | 2 app-store listings |

These five are the only programs this account will clear outright once its signal is
calculated at 0.0, which needs three closed reports; three are now closed.

## Lanes chosen

Ten lanes, eight of them on source scopes so the work stays local:

| Lane | Program | Scope asset | Class under test |
|---|---|---|---|
| KGS | kubernetes | `kubernetes/git-sync` | symlink/path handling in a synced worktree |
| KAX | kubernetes | `kubernetes/apiextensions-apiserver` | structural-schema and conversion bypass |
| KAG | kubernetes | `kubernetes/kube-aggregator` | aggregated APIService backend trust |
| KKA | kubernetes | `kubernetes/kubeadm` | bootstrap token and kubeconfig handling |
| KKO | kubernetes | `kubernetes/kops` | state store and secret handling |
| KDB | kubernetes | `kubernetes/dashboard` | authentication/authorization path |
| KNP | kubernetes | `kubernetes/node-problem-detector` | plugin/config input handling |
| KCE | crypto | `crypto-com/chain-tx-enclave` | attestation and enclave protocol |
| KCM | crypto | `crypto-org-chain/chain-main` | upgrade handler and consensus state |
| KWS | 1win_com | Solana program `GWvQinGBRa7ZUzhXY23MrLjdsx3KfRGxH8yXURBwrz1R` | instruction validation / payout logic |

Scope rows come from the API (`structured_scopes`, `eligible_for_submission: true`), not the
policy page's CSV export: for `crypto` the API returns 42 scopes where the lane's CSV had 31, and
`crypto-com/chain-tx-enclave` is present with `eligible_for_bounty` and `eligible_for_submission`
true even though the repo was archived in 2022.

Asset health, checked against the GitHub API while the lanes ran: `apiextensions-apiserver`,
`kube-aggregator` and `kubeadm` are active (pushed 2026-10-29 to 2026-11-03); `dashboard` is
archived and moved to `kubernetes-retired`; `chain-tx-enclave` was archived in 2022. Both
archived assets still appear in the structured scope with `eligible_for_bounty: true`, so a
finding there is in scope but likely to be closed as unmaintained.

`six-group` and `affirm` are app-and-domain only with no source or binary asset model
this workflow can audit locally, so they get no lane this round.
