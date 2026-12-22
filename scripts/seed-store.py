#!/usr/bin/env python3
"""Seed a disposable zb store with deterministic synthetic data.

Every record is written through the ``zb`` CLI (zb is the only store writer);
the script only creates finding artifacts (FORM.md) and asks zb to fetch a
local policy snapshot. All names, hosts, programs and payouts are fictional
and use the reserved ``example.invalid`` domain.

The store must be disposable: a root under the checkout's ``target/`` or
``.scratch/``, or an already-initialized store carrying a ``.zubug`` marker.
The real store (``~/.local/share/zubug``) is always refused.

Scales trade volume for speed; every scale covers every program, hunt and
finding state, and the severity mix cycles through CVSS (3.1 and 4.0),
vendor and text severities plus null.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import threading
from datetime import date, timedelta
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent

PROGRAM_STATES = ["open", "paused", "closed", "unknown", "ineligible"]
HUNT_STATES = ["open", "blocked", "closed-positive", "closed-negative", "closed-duplicate"]
FINDING_STATES = [
    "provisional",
    "poc",
    "poc_verified",
    "verified",
    "draft",
    "reportable",
    "submitted",
    "duplicate",
    "informative",
    "not_applicable",
    "resolved",
    "blocked",
    "stale",
]
LEDGER_VERDICTS = [
    "finding",
    "rejected",
    "duplicate",
    "provisional",
    "partial",
    "escalated",
    "not_escalated",
]

SCALES = {
    "tiny": {
        "platforms": 2,
        "vendors": 2,
        "programs": 5,
        "hunts": 5,
        "findings": 13,
        "ledger": 4,
        "lanes": 4,
        "agents": 2,
    },
    "small": {
        "platforms": 3,
        "vendors": 3,
        "programs": 8,
        "hunts": 8,
        "findings": 26,
        "ledger": 7,
        "lanes": 8,
        "agents": 3,
    },
    "large": {
        "platforms": 3,
        "vendors": 4,
        "programs": 14,
        "hunts": 16,
        "findings": 60,
        "ledger": 14,
        "lanes": 12,
        "agents": 4,
    },
}

PLATFORMS = [
    ("nimbus", "Nimbus Disclosures"),
    ("quillbug", "Quillbug"),
    ("ferrostack", "Ferrostack"),
    ("mossline", "Mossline"),
]

VENDORS = [
    ("lantern-grove", "Lantern Grove"),
    ("hollowpine", "Hollowpine"),
    ("copperkettle", "Copperkettle"),
    ("mothwing", "Mothwing"),
]

PROGRAM_HANDLES = [
    "driftwood-labs",
    "paperkite",
    "glacier-coop",
    "tinwhistle",
    "orchard-static",
    "saltmarsh",
    "hollowpine",
    "copperkettle",
    "mothwing",
    "riverbend-labs",
    "amberfield",
    "cloudfern",
    "bramblewick",
    "nightjar",
]

PROGRAM_NAMES = [
    "Driftwood Labs",
    "Paperkite",
    "Glacier Coop",
    "Tinwhistle",
    "Orchard Static",
    "Saltmarsh",
    "Hollowpine",
    "Copperkettle",
    "Mothwing",
    "Riverbend Labs",
    "Amberfield",
    "Cloudfern",
    "Bramblewick",
    "Nightjar",
]

TAGS = ["web", "api", "mobile", "graphql", "pki"]

CWES = ["CWE-79", "CWE-89", "CWE-22", "CWE-352", "CWE-918", "CWE-200", "CWE-434", "CWE-611"]

FINDING_WORDS = [
    "cache-key",
    "ssrf-filter",
    "idor-profile",
    "xss-search",
    "sqli-report",
    "path-traversal",
    "xxe-upload",
    "csrf-settings",
    "open-redirect",
    "jwt-confusion",
    "race-checkout",
    "graphql-batch",
    "ssti-email",
]

FINDING_COMPONENTS = [
    "profile endpoint",
    "search API",
    "report export",
    "settings form",
    "upload handler",
    "checkout flow",
    "GraphQL gateway",
    "email renderer",
]

TITLE_SUBJECTS = [
    "Reflected input reaches the template",
    "Authorization check can be skipped",
    "User-controlled path escapes the root",
    "Session token is accepted after logout",
    "Unbounded query allows expensive scans",
]

LANE_KINDS = ["triage", "poc", "draft", "recon", "report", "video"]
LANE_STATES = ["open", "claimed", "working", "parked", "blocked", "done"]
LANE_FOCUS = ["auth", "api", "web", "pki", "mobile"]

# Severity specs cycle in this order. The first block is ordered so the tiny
# scale (13 findings) already carries every severity type and level except
# "none" (deliberately absent at every scale, so the severity filter has an
# empty bucket); small/large cycle further into CVSS 4.0 and a second text
# severity. `level`/`form_band` are hints used for the summary and for
# FORM.md generation, never stored on the record.
SEVERITY_SPECS = [
    {
        "severity": {"type": "cvss", "version": "3.1", "vector": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"},
        "level": "critical",
        "form_band": "Critical",
    },
    {
        "severity": {"type": "cvss", "version": "3.1", "vector": "CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:U/C:H/I:H/A:H"},
        "level": "high",
        "form_band": "High",
    },
    {
        "severity": {"type": "cvss", "version": "3.1", "vector": "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N"},
        "level": "medium",
        "form_band": "Medium",
    },
    {
        "severity": {"type": "cvss", "version": "3.1", "vector": "CVSS:3.1/AV:L/AC:H/PR:H/UI:R/S:U/C:L/I:N/A:N"},
        "level": "low",
        "form_band": "Low",
    },
    {"severity": {"type": "vendor", "vendor": "nimbus", "label": "Critical"}, "level": "critical"},
    {"severity": {"type": "vendor", "vendor": "quillbug", "label": "High"}, "level": "high"},
    {"severity": {"type": "vendor", "vendor": "ferrostack", "label": "Moderate"}, "level": "medium"},
    {"severity": {"type": "vendor", "vendor": "nimbus", "label": "Low"}, "level": "low"},
    {
        "severity": {"type": "vendor", "vendor": "quillbug", "label": "Informational"},
        "level": "informational",
    },
    {
        "severity": {"type": "vendor", "vendor": "ferrostack", "label": "Untriaged-Weird"},
        "level": "unknown",
    },
    {"severity": {"type": "text", "value": "pending triage"}, "level": "unknown"},
    {"severity": None, "level": "unknown"},
    {"severity": None, "severity_raw": "High (legacy note, no typed severity)", "level": "high"},
    {
        "severity": {"type": "cvss", "version": "4.0", "vector": "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N"},
        "level": "critical",
    },
    {"severity": {"type": "text", "value": "no severity recorded yet"}, "level": "unknown"},
]

POLICY_BODY = """# {name} disclosure policy (synthetic)

- Assets in scope: only the rows listed for {handle}.
- Testing: manual, non-destructive; no scanners, no denial of service.
- Reports: one vulnerability per report, with reproduction steps.
- Disclosure: private until the fictional vendor says otherwise.
"""


def fail(message: str) -> None:
    print(f"seed-store: {message}", file=sys.stderr)
    sys.exit(2)


def is_within(path: Path, base: Path) -> bool:
    try:
        path.relative_to(base)
        return True
    except ValueError:
        return False


def check_root(raw: str) -> Path:
    root = Path(raw).expanduser().resolve()
    repo = REPO_ROOT.resolve()
    real_stores = {(Path.home() / ".local/share/zubug").resolve()}
    xdg = os.environ.get("XDG_DATA_HOME", "").strip()
    if xdg:
        real_stores.add((Path(xdg).expanduser() / "zubug").resolve())
    for real in real_stores:
        if root == real or is_within(root, real):
            fail(
                f"refusing to seed {root}: it is the real store ({real}); "
                "pass a disposable root under target/ or .scratch/"
            )
    if root == repo or is_within(repo, root):
        fail(f"refusing to seed {root}: it contains the checkout")
    allowed = [(repo / "target").resolve(), (repo / ".scratch").resolve()]
    if any(root != base and is_within(root, base) for base in allowed):
        return root
    if (root / ".zubug").is_file():
        return root
    fail(
        f"unsafe root: {root} is not under {' or '.join(str(b) for b in allowed)} "
        "and has no .zubug marker; refusing to seed"
    )
    raise AssertionError("unreachable")


def find_zb() -> str:
    explicit = os.environ.get("ZB_BIN", "").strip()
    if explicit:
        return explicit
    for candidate in (REPO_ROOT / "target/debug/zb", REPO_ROOT / "target/release/zb"):
        if candidate.is_file():
            return str(candidate)
    found = shutil.which("zb")
    if not found:
        fail("zb not found: build it (cargo build --bin zb) or set ZB_BIN")
    return found


class Zb:
    def __init__(self, root: Path) -> None:
        self.root = root
        self.bin = find_zb()
        self.calls = 0

    def run(self, *args: object, check: bool = True) -> subprocess.CompletedProcess:
        cmd = [self.bin, "--root", str(self.root)] + [str(a) for a in args]
        self.calls += 1
        proc = subprocess.run(cmd, check=False, capture_output=True, text=True)
        if check and proc.returncode != 0:
            detail = "\n".join(
                part.strip() for part in (proc.stdout, proc.stderr) if part.strip()
            )
            fail(
                "zb command failed (exit {}): {}\n{}".format(
                    proc.returncode, " ".join(cmd), detail[-4000:]
                )
            )
        return proc

    def json(self, *args: object):
        out = self.run(*args).stdout.strip()
        return json.loads(out) if out else None


def today() -> date:
    return date.today()


def offset_date(days_ago: int) -> str:
    return (today() - timedelta(days=max(days_ago, 0))).isoformat()


def policy_text(handle: str, name: str) -> str:
    return POLICY_BODY.format(handle=handle, name=name)


class _PolicyHandler(BaseHTTPRequestHandler):
    def do_GET(self) -> None:
        parts = [p for p in self.path.split("/") if p]
        handle = parts[0] if parts else "unknown"
        body = policy_text(handle, handle.replace("-", " ").title()).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/plain; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_args: object) -> None:
        pass


def start_policy_server() -> tuple[ThreadingHTTPServer, str]:
    server = ThreadingHTTPServer(("127.0.0.1", 0), _PolicyHandler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, f"http://127.0.0.1:{server.server_address[1]}"


def form_markdown(finding: dict) -> str:
    asset = finding["asset"]
    band = finding["form_band"]
    return f"""---
title: {finding["title"]}
target: {asset}
asset: {asset}
weakness: {finding["weakness"]}
cwe: {finding["cwe"]}
severity: {band}
---

## Summary

{finding["title"]} on {asset}.

## Description

The synthetic {finding["component"]} trusts input from an unauthenticated
request and reaches a sensitive sink. This is fictional data for local UI work.

## Steps to reproduce

1. Send the crafted request to the synthetic endpoint.

```bash
curl -s '{asset}/api/{finding["slug"]}?probe=1'
# expected: 400 invalid request
# actual: 200 with the synthetic record body
```

Negative control: the same request without `probe=1` returns 400.

## Suggested fix

Validate the input against an allowlist in the synthetic handler.

## Impact

A fictional attacker could read another tenant's synthetic record.
"""


def seed(scale: str, root: Path) -> dict:
    cfg = SCALES[scale]
    zb = Zb(root)
    zb.run("init")

    platforms = [PLATFORMS[i] for i in range(cfg["platforms"])]
    for pid, name in platforms:
        zb.run("platform", "add", pid, "--name", name)

    vendors = [VENDORS[i] for i in range(cfg["vendors"])]
    for vid, name in vendors:
        zb.run(
            "vendor",
            "add",
            vid,
            "--name",
            name,
            "--domain",
            f"{vid}.example.invalid",
        )

    programs: list[dict] = []
    for i in range(cfg["programs"]):
        platform = platforms[i % len(platforms)][0]
        handle = PROGRAM_HANDLES[i]
        name = PROGRAM_NAMES[i]
        vendor = vendors[i % len(vendors)][0]
        state = PROGRAM_STATES[i % len(PROGRAM_STATES)]
        ref = f"{platform}/{handle}"
        zb.run(
            "program",
            "add",
            ref,
            "--name",
            name,
            "--vendor",
            vendor,
            "--url",
            f"https://{handle}.example.invalid",
            "--policy-url",
            f"https://{handle}.example.invalid/security",
            "--state",
            state,
        )
        offers = True if state == "open" else [True, False, None][i % 3]
        tags = [] if i == cfg["programs"] - 2 else TAGS[: (i % 3) + 1]
        assets = [
            f"api.{handle}.example.invalid",
            f"www.{handle}.example.invalid",
            f"*.cdn.{handle}.example.invalid",
            f"admin.{handle}.example.invalid",
        ]
        scope = [
            {
                "asset": assets[0],
                "type": "api",
                "bounty": True,
                "submission": True,
                "max_severity": "critical",
                "payout_row": "default",
            },
            {
                "asset": assets[1],
                "type": "web",
                "bounty": False,
                "submission": True,
                "max_severity": "medium",
            },
            {
                "asset": assets[2],
                "type": "wildcard",
                "bounty": True,
                "submission": True,
                "excluded_assets": [f"internal.{handle}.example.invalid"],
            },
            {
                "asset": assets[3],
                "type": "web",
                "bounty": True,
                "archived": True,
            },
        ]
        fields = [
            f"offers_bounties={json.dumps(offers)}",
            "tags=" + json.dumps(tags),
            "scope=" + json.dumps(scope, separators=(",", ":")),
            f"idv_required={json.dumps(i % 2 == 0)}",
            f"paid_90d={250 * (i + 1)}",
        ]
        if state == "open":
            payout = {
                "rows": [
                    {
                        "name": "default",
                        "use_range": False,
                        "low": 100,
                        "medium": 500,
                        "high": 1200,
                        "critical": 2500,
                    }
                ],
                "source": "synthetic",
                "fetched_at": offset_date(0) + "T00:00:00Z",
            }
            fields.append("payout=" + json.dumps(payout, separators=(",", ":")))
        zb.run("program", "set", ref, *fields)
        if state == "ineligible":
            zb.run(
                "program",
                "set",
                ref,
                "state=ineligible",
                "--reason",
                "Synthetic program declines all reports",
            )
        programs.append(
            {
                "ref": ref,
                "platform": platform,
                "handle": handle,
                "name": name,
                "state": state,
                "assets": assets,
                "tags": tags,
                "offers": offers,
            }
        )

    # ---- policy snapshots for every program doctor expects one on ----
    server, base_url = start_policy_server()
    try:
        for program in programs:
            if program["state"] == "ineligible":
                continue
            zb.run(
                "policy",
                "fetch",
                program["ref"],
                "--url",
                f"{base_url}/{program['handle']}/policy.txt",
            )
    finally:
        server.shutdown()
        server.server_close()

    # ---- hunts: every state, dates spread over ~90 days ----
    hunts: list[dict] = []
    hunt_programs = programs[:-1] if len(programs) > 1 else programs
    for j in range(cfg["hunts"]):
        program = hunt_programs[j % len(hunt_programs)]
        state = HUNT_STATES[j % len(HUNT_STATES)]
        days_ago = (j * 13) % 90
        hunt_date = offset_date(days_ago)
        slug = f"wave-{j + 1:02d}"
        asset = program["assets"][j % 2]
        args: list[object] = [
            "hunt",
            "add",
            slug,
            "--program",
            program["ref"],
            "--date",
            hunt_date,
            "--batch",
            f"batch-{(j % 3) + 1}",
            "--state",
            state,
        ]
        if j % 4 != 3:
            args += ["--asset", asset]
        zb.run(*args)
        full = f"{hunt_date}-{slug}"
        if state.startswith("closed"):
            closed = offset_date(max(days_ago - 5, 0))
            zb.run("hunt", "set", full, f"closed={closed}")
        if j % 5 == 0:
            zb.run(
                "hunt",
                "set",
                full,
                "summary=A synthetic hunt summary used by the local UI seed",
            )
        hunts.append(
            {
                "full": full,
                "slug": slug,
                "date": hunt_date,
                "program": program["ref"],
                "state": state,
                "asset": asset if j % 4 != 3 else None,
            }
        )

    # ---- findings: every state, typed severities, artifacts ----
    findings: list[dict] = []
    finding_programs = programs[:-1] if len(programs) > 1 else programs
    for k in range(cfg["findings"]):
        program = finding_programs[k % len(finding_programs)]
        state = FINDING_STATES[k % len(FINDING_STATES)]
        word = FINDING_WORDS[k % len(FINDING_WORDS)]
        slug = f"{word}-{k + 1:03d}"
        component = FINDING_COMPONENTS[k % len(FINDING_COMPONENTS)]
        title = f"{TITLE_SUBJECTS[k % len(TITLE_SUBJECTS)]} in {component}"
        program_hunts = [h for h in hunts if h["program"] == program["ref"]]
        hunt = program_hunts[k % len(program_hunts)] if program_hunts and k % 4 != 0 else None
        ref = f"{program['ref']}/{slug}"
        args = [
            "finding",
            "new",
            ref,
            "--title",
            title,
            "--state",
            state,
        ]
        if hunt:
            args += ["--hunt", hunt["full"]]
        zb.run(*args)

        spec = SEVERITY_SPECS[k % len(SEVERITY_SPECS)]
        inherited_asset = hunt["asset"] if hunt else None
        asset = inherited_asset or program["assets"][k % 2]
        fields: list[str] = []
        if not inherited_asset:
            fields.append(f"asset={asset}")
        fields.append(f"cwe={CWES[k % len(CWES)]}")
        if spec.get("severity") is not None:
            fields.append("severity=" + json.dumps(spec["severity"], separators=(",", ":")))
        if spec.get("severity_raw"):
            fields.append(f"severity_raw={spec['severity_raw']}")
        days_ago = (k * 7) % 90
        if state in ("submitted", "duplicate"):
            fields.append(f"submitted={offset_date(days_ago)}")
            fields.append(f"report_id=SMPL-{k + 1:04d}")
        if state in ("submitted", "duplicate", "informative", "not_applicable", "resolved", "stale"):
            fields.append(f"closed={offset_date(max(days_ago - 3, 0))}")
        if state == "duplicate":
            fields.append(f"duplicate_of={program['ref']}/{FINDING_WORDS[0]}-001")
        if state in ("submitted", "resolved"):
            fields.append(
                "payout="
                + json.dumps(
                    {"amount": 150 * (k + 1), "currency": "USD", "band": "medium"},
                    separators=(",", ":"),
                )
            )
        zb.run("finding", "set", ref, *fields)

        finding = {
            "ref": ref,
            "slug": slug,
            "title": title,
            "program": program["ref"],
            "state": state,
            "asset": asset,
            "cwe": CWES[k % len(CWES)],
            "component": component,
            "weakness": "Synthetic weakness",
            "level": spec["level"],
            "severity_kind": "null" if spec.get("severity") is None else spec["severity"].get("type", "text"),
            "form_band": spec.get("form_band"),
        }
        findings.append(finding)
        if finding["form_band"]:
            form_path = root / "findings" / program["platform"] / program["handle"] / slug / "FORM.md"
            form_path.write_text(form_markdown(finding))
            check = zb.run("check", "finding", ref, check=False)
            if check.returncode != 0:
                print(
                    f"seed-store: warning: zb check finding {ref} reported:\n{check.stdout}{check.stderr}",
                    file=sys.stderr,
                )

    # ---- ledger: every verdict ----
    for n in range(cfg["ledger"]):
        program = programs[n % len(programs)]
        verdict = LEDGER_VERDICTS[n % len(LEDGER_VERDICTS)]
        args: list[object] = [
            "ledger",
            "add",
            "--target",
            f"{program['handle']}/api",
            "--verdict",
            verdict,
            "--reason",
            f"Synthetic {verdict} ledger note",
            "--cwe",
            CWES[n % len(CWES)],
        ]
        if n % 2 == 1:
            args += [
                "--json",
                json.dumps(
                    {
                        "program": program["ref"],
                        "impact": f"Synthetic impact note {n + 1}",
                    }
                ),
            ]
        zb.run(*args)

    # ---- lanes: open, claimed, working, parked, blocked, done ----
    lanes: list[dict] = []
    for n in range(cfg["lanes"]):
        hunt = hunts[n % len(hunts)]
        kind = LANE_KINDS[n % len(LANE_KINDS)]
        priority = ["normal", "high", "low"][n % 3]
        focus = LANE_FOCUS[n % len(LANE_FOCUS)]
        args = [
            "lane",
            "open",
            hunt["full"],
            "--kind",
            kind,
            "--title",
            f"Synthetic {kind} lane {n + 1}",
            "--priority",
            priority,
            "--focus",
            focus,
        ]
        if n >= 1 and scale != "tiny":
            args += ["--requires", lanes[n - 1]["id"]]
        if n == 1 and scale != "tiny":
            args += ["--parts", "2"]
        zb.run(*args)
        lane_id = f"{hunt['full']}/{kind}"
        split = n == 1 and scale != "tiny"
        claim_target = f"{lane_id}#1/2" if split else lane_id
        lane_state = LANE_STATES[n % len(LANE_STATES)]
        if lane_state != "open":
            claimed = zb.json(
                "lane", "claim", claim_target, "--agent", "seed-agent-a", "--ttl", "2h", "--json"
            )
            nonce = claimed["nonce"]
            if lane_state == "working":
                zb.run(
                    "lane",
                    "heartbeat",
                    claim_target,
                    "--nonce",
                    nonce,
                    "--phase",
                    "record",
                    "--percent",
                    "40",
                    "--note",
                    "Synthetic progress note",
                )
            elif lane_state in ("parked", "blocked", "done"):
                zb.run(
                    "lane",
                    "release",
                    claim_target,
                    "--nonce",
                    nonce,
                    "--outcome",
                    lane_state,
                    "--note",
                    f"Synthetic {lane_state} outcome",
                )
        lanes.append({"id": lane_id, "claim_target": claim_target, "hunt": hunt["full"], "state": lane_state})

    # ---- agent presence ----
    for n in range(cfg["agents"]):
        state = ["idle", "busy", "paused"][n % 3]
        args = [
            "agent",
            "status",
            "--agent",
            f"seed-agent-{chr(ord('a') + n)}",
            "--machine",
            f"seedbox-{n + 1}",
            "--session",
            f"seed-session-{n + 1}",
            "--project",
            "synthetic-demo",
            "--state",
            state,
        ]
        if state == "busy" and lanes:
            args += ["--lane", lanes[n % len(lanes)]["claim_target"]]
        zb.run(*args)

    # ---- gate checks: a subset must pass, a non-open program must block ----
    gate_pass = 0
    gate_blocked = 0
    gate_ruled_out = 0
    for program in programs:
        if program["state"] == "open" and program["offers"] is True:
            proc = zb.run(
                "gate",
                "check",
                program["ref"],
                "--asset",
                program["assets"][0],
                "--json",
                check=False,
            )
            result = json.loads(proc.stdout or "{}").get("result")
            if result == "PASS" and proc.returncode == 0:
                gate_pass += 1
            else:
                gate_blocked += 1
                print(
                    f"seed-store: warning: gate did not pass for {program['ref']}: {proc.stdout.strip()}",
                    file=sys.stderr,
                )
    for program in programs:
        if program["state"] == "paused":
            proc = zb.run("gate", "check", program["ref"], check=False)
            if proc.returncode == 2:
                gate_blocked += 1
            break
    for program in programs:
        if program["state"] == "ineligible":
            proc = zb.run("gate", "check", program["ref"], check=False)
            if proc.returncode == 3:
                gate_ruled_out += 1
            break
    if gate_pass == 0:
        fail("no program passed the gate; the seeded policy/scope subset is broken")

    return {
        "zb": zb,
        "programs": programs,
        "hunts": hunts,
        "findings": findings,
        "lanes": lanes,
        "gate_pass": gate_pass,
        "gate_blocked": gate_blocked,
        "gate_ruled_out": gate_ruled_out,
        "cfg": cfg,
    }


def db_counts(root: Path) -> dict:
    db = root / "store.db"
    conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    try:
        out: dict = {}
        for table in ("platforms", "vendors", "programs", "hunts", "findings", "events", "ledger"):
            out[table] = conn.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0]
        out["agent_presence"] = conn.execute("SELECT COUNT(*) FROM agent_presence").fetchone()[0]
        out["programs_by_state"] = dict(
            conn.execute(
                "SELECT json_extract(data,'$.state'), COUNT(*) FROM programs GROUP BY 1 ORDER BY 1"
            )
        )
        out["hunts_by_state"] = dict(
            conn.execute(
                "SELECT json_extract(data,'$.state'), COUNT(*) FROM hunts GROUP BY 1 ORDER BY 1"
            )
        )
        out["findings_by_state"] = dict(
            conn.execute(
                "SELECT json_extract(data,'$.state'), COUNT(*) FROM findings GROUP BY 1 ORDER BY 1"
            )
        )
        out["findings_by_severity_kind"] = dict(
            conn.execute(
                "SELECT CASE WHEN json_type(data,'$.severity')='object' THEN json_extract(data,'$.severity.type') "
                "WHEN json_type(data,'$.severity')='null' OR json_extract(data,'$.severity') IS NULL THEN 'null' "
                "ELSE 'legacy' END, COUNT(*) FROM findings GROUP BY 1 ORDER BY 1"
            )
        )
        out["ledger_by_verdict"] = dict(
            conn.execute(
                "SELECT json_extract(data,'$.verdict'), COUNT(*) FROM ledger GROUP BY 1 ORDER BY 1"
            )
        )
    finally:
        conn.close()
    return out


def summarize(root: Path, state: dict) -> None:
    cfg = state["cfg"]
    counts = db_counts(root)
    print(f"scale: {cfg}")
    print(
        "platforms: {platforms}  vendors: {vendors}  programs: {programs}  "
        "hunts: {hunts}  findings: {findings}  ledger: {ledger}  agents: {agent_presence}".format(
            **counts
        )
    )
    for key, label in (
        ("programs_by_state", "programs by state"),
        ("hunts_by_state", "hunts by state"),
        ("findings_by_state", "findings by state"),
        ("findings_by_severity_kind", "findings by severity kind"),
        ("ledger_by_verdict", "ledger by verdict"),
    ):
        print(f"{label}: {counts[key]}")
    lane_states: dict = {}
    for lane in state["lanes"]:
        lane_states[lane["state"]] = lane_states.get(lane["state"], 0) + 1
    print(f"lanes by state: {dict(sorted(lane_states.items()))}")
    print(
        "gate checks: {} PASS, {} BLOCKED, {} RULED_OUT".format(
            state["gate_pass"], state["gate_blocked"], state["gate_ruled_out"]
        )
    )

    # The CLI list commands and the DB must agree: the printed counts are the
    # DB's, so a mismatch means a record was not indexed.
    zb = state["zb"]
    for kind, table in (
        ("platform", "platforms"),
        ("vendor", "vendors"),
        ("program", "programs"),
        ("hunt", "hunts"),
        ("finding", "findings"),
    ):
        listed = len(zb.json(kind, "list", "--json") or [])
        if listed != counts[table]:
            fail(f"count mismatch: zb {kind} list has {listed}, {table} table has {counts[table]}")
    lane_records = zb.json("lane", "list", "--json") or []
    listed_lanes = {entry.get("lane", "") for entry in lane_records}
    missing = [
        lane["id"]
        for lane in state["lanes"]
        if not any(name == lane["id"] or name.startswith(lane["id"] + "#") for name in listed_lanes)
    ]
    if missing:
        fail(f"count mismatch: zb lane list is missing {missing}")
    print(
        f"lane list: {len(lane_records)} records for {len(state['lanes'])} opened lanes "
        f"(part lanes included)"
    )
    print(f"record counts match zb list queries ({state['zb'].calls} zb calls)")


def filter_seeds(root: Path, state: dict) -> None:
    """Print the values each list filter can select and the empty cases it has."""
    findings = state["findings"]
    programs = state["programs"]
    hunts = state["hunts"]
    finding_programs = {f["program"] for f in findings}
    hunt_programs = {h["program"] for h in hunts}
    empty_finding_program = next((p["ref"] for p in programs if p["ref"] not in finding_programs), None)
    empty_hunt_program = next((p["ref"] for p in programs if p["ref"] not in hunt_programs), None)
    levels = sorted({f["level"] for f in findings})
    kinds = sorted({f["severity_kind"] for f in findings})
    buckets = {"informational": "info", "unknown": "unknown", "none": "none"}
    bucket_set = {buckets.get(level, level) for level in levels}
    missing_bucket = next(
        (b for b in ("critical", "high", "medium", "low", "info", "none", "unknown") if b not in bucket_set),
        None,
    )
    print("filter seeds (non-empty / empty):")
    print("  state filters cover every enum value; an unknown state is the empty case")
    print(f"  programs state: {sorted({p['state'] for p in programs})} / no-such-state")
    print(f"  programs platform: {sorted({p['platform'] for p in programs})} / no-such-platform")
    print(
        "  programs bounties: {} / - (other values are ignored)".format(
            sorted({json.dumps(p["offers"]) for p in programs})
        )
    )
    tags = sorted({t for p in programs for t in p["tags"]})
    print(f"  programs tag: {tags} / no-such-tag")
    print(f"  programs q: {sorted(p['handle'].split('-')[0] for p in programs)[:3]} / zz-no-match")
    print(f"  findings state: {sorted({f['state'] for f in findings})} / no-such-state")
    print(
        f"  findings severity: {levels} kinds={kinds} / "
        f"{missing_bucket if missing_bucket else '-'}"
    )
    print(
        f"  findings program: {sorted(finding_programs)} / {empty_finding_program or 'zz-no-program'}"
    )
    print(f"  hunts state: {sorted({h['state'] for h in hunts})} / no-such-state")
    print(f"  hunts program: {sorted(hunt_programs)} / {empty_hunt_program or 'zz-no-program'}")
    print("  hunts q: wave / zz-no-match")


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Seed a disposable zb store with deterministic synthetic data.",
    )
    parser.add_argument("--root", required=True, help="store root (must be disposable)")
    parser.add_argument(
        "--scale", choices=sorted(SCALES), default="small", help="data volume (default: small)"
    )
    args = parser.parse_args()

    root = check_root(args.root)
    if (root / "store.db").is_file():
        try:
            conn = sqlite3.connect(f"file:{root / 'store.db'}?mode=ro", uri=True)
            existing = conn.execute("SELECT COUNT(*) FROM programs").fetchone()[0]
            conn.close()
        except sqlite3.Error:
            existing = 1
        if existing:
            fail(f"{root} already holds records; remove it or pass a fresh root")
    root.mkdir(parents=True, exist_ok=True)

    state = seed(args.scale, root)
    summarize(root, state)
    filter_seeds(root, state)

    doctor = state["zb"].run("doctor", check=False)
    print(doctor.stdout.strip())
    if doctor.stderr.strip():
        print(doctor.stderr.strip(), file=sys.stderr)
    return doctor.returncode


if __name__ == "__main__":
    sys.exit(main())
