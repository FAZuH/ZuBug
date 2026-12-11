"""Tests for tools/zb.py."""

from __future__ import annotations

import contextlib
import hashlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import ClassVar
from unittest import mock

TOOLS = Path(__file__).resolve().parents[1]
REPO = TOOLS.parent
SCRATCH = REPO / ".scratch" / "zb-tests" / "unit"
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

import zb


def force_rmtree(path: Path) -> None:
    if not path.exists():
        return
    for entry in [path, *path.rglob("*")]:
        try:
            os.chmod(entry, 0o700 if entry.is_dir() else 0o600)
        except OSError:
            pass
    shutil.rmtree(path, ignore_errors=True)


def run_git(repo: Path, *args: str) -> None:
    env = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull}
    subprocess.run(
        ["git", "-C", str(repo), *args], check=True, capture_output=True, env=env
    )


def tree_snapshot(root: Path) -> dict:
    snapshot = {}
    for path in sorted(root.rglob("*")):
        if path.is_file():
            stat = path.stat()
            snapshot[str(path.relative_to(root))] = (
                stat.st_mtime_ns,
                hashlib.sha256(path.read_bytes()).hexdigest(),
            )
    return snapshot


def write_policy_fixture(directory: Path) -> None:
    directory.mkdir(parents=True, exist_ok=True)
    with_policy = {
        "data": {
            "team": {
                "handle": "acme",
                "name": "Acme",
                "submission_state": "open",
                "offers_bounties": True,
                "i_must_verify_identity_to_submit": False,
                "formatted_bounties_paid_last_90_days": 1500,
                "policy": "# Acme policy\nBe nice.",
                "structured_scopes": {
                    "edges": [
                        {
                            "node": {
                                "asset_identifier": "api.acme.com",
                                "asset_type": "URL",
                                "eligible_for_bounty": True,
                                "instruction": "test only",
                            }
                        },
                        {
                            "node": {
                                "asset_identifier": "www.acme.com",
                                "asset_type": "URL",
                                "eligible_for_bounty": False,
                                "instruction": "",
                            }
                        },
                    ]
                },
            }
        }
    }
    no_policy = {"team": {"handle": "bravo", "submission_state": "paused", "offers_bounties": False}}
    (directory / "acme.json").write_text(json.dumps(with_policy), encoding="utf-8")
    (directory / "bravo.json").write_text(json.dumps(no_policy), encoding="utf-8")


class ZbTestCase(unittest.TestCase):
    def setUp(self):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="zb-test-", dir=SCRATCH))
        self.addCleanup(force_rmtree, self.tmp)
        self.root = self.tmp / "store"
        self.home = self.tmp / "home"
        self.home.mkdir()

    def run_zb(self, *args, root=True, cwd=None, env=None):
        argv = list(args)
        if root and "--root" not in argv:
            argv = ["--root", str(self.root)] + argv
        environment = {
            "HOME": str(self.home),
            "ZUBUG_DATA": "",
            "ZUBUG_CACHE": "",
            "USER": "tester",
        }
        if env:
            environment.update(env)
        out, err = io.StringIO(), io.StringIO()
        previous = os.getcwd()
        try:
            os.chdir(cwd or self.tmp)
            with mock.patch.dict(os.environ, environment), contextlib.redirect_stdout(
                out
            ), contextlib.redirect_stderr(err):
                try:
                    code = zb.main(argv)
                except SystemExit as exc:
                    code = exc.code if isinstance(exc.code, int) else 1
        finally:
            os.chdir(previous)
        return code, out.getvalue(), err.getvalue()

    def zb_ok(self, *args, **kwargs):
        code, out, err = self.run_zb(*args, **kwargs)
        self.assertEqual(code, 0, f"zb {' '.join(args)} failed: {err}")
        return out

    def init(self):
        self.zb_ok("init")

    def make_repo(self, name: str = "repo") -> Path:
        repo = self.tmp / name
        (repo / "configs" / "agents").mkdir(parents=True)
        (repo / "configs" / "skills" / "demo").mkdir(parents=True)
        (repo / "configs" / "AGENTS.md").write_text(
            "data={{ZUBUG_DATA}} cache={{ZUBUG_CACHE}} ws={{ZUBUG_WORKSPACE}}\n",
            encoding="utf-8",
        )
        (repo / "configs" / "agents" / "hunter.md").write_text("hunter\n", encoding="utf-8")
        (repo / "configs" / "skills" / "demo" / "SKILL.md").write_text(
            "demo\n", encoding="utf-8"
        )
        (repo / "configs" / "commands").mkdir(parents=True)
        (repo / "configs" / "commands" / "check.md").write_text("command\n", encoding="utf-8")
        (repo / "configs" / "plugins").mkdir(parents=True)
        (repo / "configs" / "plugins" / "discord-notify.ts").write_text(
            "plugin\n", encoding="utf-8"
        )
        (repo / "tools").mkdir()
        source = (TOOLS / "zb.py").read_text(encoding="utf-8")
        (repo / "tools" / "zb.py").write_text(source + "\n# fixture-marker\n", encoding="utf-8")
        run_git(repo, "init", "-q")
        run_git(repo, "add", "-A")
        run_git(
            repo,
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "one",
        )
        return repo

    def commit_config_change(self, repo: Path, text: str = "changed\n") -> None:
        (repo / "configs" / "AGENTS.md").write_text(text, encoding="utf-8")
        run_git(repo, "add", "-A")
        run_git(
            repo,
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "two",
        )

    def program(self, ref="hackerone/acme", **extra):
        args = ["program", "add", ref]
        for key, value in extra.items():
            args.extend([f"--{key.replace('_', '-')}", value])
        self.zb_ok(*args)

    def write_json(self, path: Path, data) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(data), encoding="utf-8")

    def read_json(self, path: Path):
        return json.loads(path.read_text(encoding="utf-8"))


class RootResolutionTests(ZbTestCase):
    def marker_project(self) -> Path:
        project = self.tmp / "project"
        (project / "a" / "b").mkdir(parents=True)
        (project / ".zubug").write_text('{"version": 1}\n', encoding="utf-8")
        return project

    def test_root_flag_beats_env_and_marker(self):
        project = self.marker_project()
        env_root = self.tmp / "env-store"
        code, out, err = self.run_zb(
            "init", root=True, cwd=project / "a" / "b", env={"ZUBUG_DATA": str(env_root)}
        )
        self.assertEqual(code, 0, err)
        self.assertEqual(Path(out.strip()), self.root)
        self.assertTrue((self.root / ".zubug").is_file())
        self.assertFalse(env_root.exists())

    def test_env_beats_marker(self):
        project = self.marker_project()
        env_root = self.tmp / "env-store"
        code, out, err = self.run_zb(
            "init", root=False, cwd=project / "a" / "b", env={"ZUBUG_DATA": str(env_root)}
        )
        self.assertEqual(code, 0, err)
        self.assertEqual(Path(out.strip()), env_root)
        self.assertTrue((env_root / ".zubug").is_file())

    def test_nearest_marker_ancestor(self):
        project = self.marker_project()
        code, out, err = self.run_zb("init", root=False, cwd=project / "a" / "b")
        self.assertEqual(code, 0, err)
        self.assertEqual(Path(out.strip()), project)
        self.assertTrue((project / "platforms").is_dir())

    def test_default_root_under_home(self):
        code, out, err = self.run_zb("init", root=False, cwd=self.tmp)
        self.assertEqual(code, 0, err)
        self.assertEqual(Path(out.strip()), self.home / ".local/share/zubug")

    def test_workspace_marker_resolves_to_its_store(self):
        store = self.tmp / "real-store"
        workspace = self.tmp / "workspace"
        (workspace / "deep").mkdir(parents=True)
        (workspace / ".zubug").write_text(
            json.dumps({"role": "workspace", "store": str(store)}), encoding="utf-8"
        )
        code, out, err = self.run_zb("init", root=False, cwd=workspace / "deep")
        self.assertEqual(code, 0, err)
        self.assertEqual(Path(out.strip()), store.resolve())
        self.assertTrue((store / ".zubug").is_file())
        self.assertFalse((workspace / "platforms").exists())

    def test_path_missing_exits_one(self):
        code, _out, err = self.run_zb("path")
        self.assertEqual(code, 1)
        self.assertIn("does not exist", err)

    def test_root_flag_after_subcommand(self):
        self.init()
        code, out, err = self.run_zb("path", "--root", str(self.root), root=False)
        self.assertEqual(code, 0, err)
        self.assertEqual(Path(out.strip()), self.root.resolve())

    def test_root_option_appears_in_help(self):
        for args in (("--help",), ("path", "--help"), ("import", "records", "--help")):
            with self.subTest(args=args):
                code, out, _err = self.run_zb(*args, root=False)
                self.assertEqual(code, 0)
                self.assertIn("--root", out)


class InitTests(ZbTestCase):
    def test_init_creates_layout_and_is_idempotent(self):
        self.init()
        marker = self.root / ".zubug"
        self.assertEqual(json.loads(marker.read_text()), {"version": 1, "role": "store"})
        for name in ("platforms", "vendors", "programs", "hunts", "findings", "archive"):
            self.assertTrue((self.root / name).is_dir(), name)
        self.assertTrue((self.root / "ledger.jsonl").is_file())
        mtime = marker.stat().st_mtime_ns
        self.init()
        self.assertEqual(marker.stat().st_mtime_ns, mtime)


class ProgramTests(ZbTestCase):
    def test_add_show_set_list(self):
        self.init()
        out = self.zb_ok(
            "program",
            "add",
            "hackerone/example",
            "--name",
            "Example",
            "--state",
            "open",
            "--policy-url",
            "https://example.com/policy",
        )
        path = self.root / "programs/hackerone/example/program.json"
        self.assertEqual(Path(out.strip()), path)
        record = self.read_json(path)
        self.assertEqual(record["name"], "Example")
        self.assertEqual(record["state"], "open")
        self.assertIn("Example", self.zb_ok("program", "show", "hackerone/example"))
        self.zb_ok(
            "program",
            "set",
            "example",
            "offers_bounties=true",
            'scope=[{"asset": "api.example.com", "bounty": true}]',
            "gate.state=pass",
        )
        record = self.read_json(path)
        self.assertIs(record["offers_bounties"], True)
        self.assertEqual(record["scope"][0]["asset"], "api.example.com")
        self.assertEqual(record["gate"]["state"], "pass")
        self.assertIn("hackerone/example", self.zb_ok("program", "list"))
        as_json = json.loads(self.zb_ok("program", "list", "--json"))
        self.assertEqual(len(as_json), 1)
        events = (path.parent / "events.jsonl").read_text().splitlines()
        self.assertEqual([json.loads(line)["event"] for line in events], ["program_set"])

    def test_bare_ref_is_resolved_and_ambiguous_is_an_error(self):
        self.init()
        self.program("hackerone/acme")
        self.assertEqual(json.loads(self.zb_ok("program", "show", "acme"))["handle"], "acme")
        self.program("bugcrowd/acme")
        code, _out, err = self.run_zb("program", "show", "acme")
        self.assertEqual(code, 1)
        self.assertIn("ambiguous", err)
        self.assertIn("hackerone/acme", err)
        self.assertIn("bugcrowd/acme", err)

    def test_bad_enum_is_rejected(self):
        self.init()
        code, _out, err = self.run_zb("program", "add", "hackerone/acme", "--state", "nope")
        self.assertEqual(code, 1)
        self.assertIn("bad enum", err)

    def test_vendor_set_refuses_id_change(self):
        self.init()
        self.zb_ok("vendor", "add", "acme", "--name", "Acme")
        code, _out, err = self.run_zb("vendor", "set", "acme", "id=other")
        self.assertEqual(code, 1)
        self.assertIn("cannot change vendor", err)


class AtomicWriteTests(ZbTestCase):
    def test_no_temp_files_left_behind(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("program", "set", "acme", "state=open", 'tags=["a"]')
        self.zb_ok("vendor", "add", "acme", "--name", "Acme", "--domain", "acme.com")
        self.assertEqual(list(self.root.rglob(".zb-tmp-*")), [])


class EventHistoryTests(ZbTestCase):
    def test_gate_checks_append_and_preserve_history(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("program", "set", "acme", "state=paused")
        events = self.root / "programs/hackerone/acme/events.jsonl"
        before = events.read_bytes()
        self.assertEqual(self.run_zb("gate", "check", "acme")[0], 2)
        self.assertEqual(self.run_zb("gate", "check", "acme")[0], 2)
        after = events.read_bytes()
        self.assertTrue(after.startswith(before))
        new_lines = after[len(before) :].decode().splitlines()
        self.assertEqual(len(new_lines), 2)
        for line in new_lines:
            record = json.loads(line)
            self.assertEqual(record["event"], "gate_check")
            self.assertEqual(record["data"]["result"], "BLOCKED")


class GateTests(ZbTestCase):
    def make_ready(self) -> Path:
        self.init()
        self.program("hackerone/acme", state="open")
        self.zb_ok(
            "program",
            "set",
            "acme",
            "offers_bounties=true",
            'scope=[{"asset": "api.acme.com", "bounty": true}]',
        )
        directory = self.root / "programs/hackerone/acme"
        (directory / "policy.md").write_text("# Policy\n", encoding="utf-8")
        fetched_at = zb.utc_now()
        self.zb_ok(
            "program",
            "set",
            "acme",
            "policy=" + json.dumps({"fetched_at": fetched_at, "source": "test", "sha256": zb.policy_text_sha256("# Policy")}),
        )
        return directory

    def make_ready_scope(self, scope) -> Path:
        self.init()
        self.program("hackerone/org-alpha", state="open")
        self.zb_ok(
            "program",
            "set",
            "org-alpha",
            "offers_bounties=true",
            "scope=" + json.dumps(scope),
        )
        directory = self.root / "programs/hackerone/org-alpha"
        (directory / "policy.md").write_text("# Policy\n", encoding="utf-8")
        self.zb_ok(
            "program",
            "set",
            "org-alpha",
            "policy=" + json.dumps({"fetched_at": zb.utc_now(), "source": "test", "sha256": zb.policy_text_sha256("# Policy")}),
        )
        return directory

    def test_pass(self):
        directory = self.make_ready()
        code, out, err = self.run_zb("gate", "check", "acme", "--json")
        self.assertEqual(code, 0, err)
        payload = json.loads(out)
        self.assertEqual(payload["result"], "PASS")
        self.assertEqual(payload["reasons"], [])
        self.assertEqual(self.read_json(directory / "program.json")["gate"]["state"], "pass")

    def test_blocked_reasons(self):
        cases = [
            (["state=closed"], "state"),
            (["offers_bounties=false"], "offers_bounties"),
            (['scope=[{"asset": "x", "bounty": false}]'], "bounty"),
            (["policy=null"], "policy"),
            (
                [
                    "policy="
                    + json.dumps(
                        {
                            "fetched_at": "2020-01-01T00:00:00Z",
                            "source": "x",
                            "sha256": zb.policy_text_sha256("# Policy"),
                        }
                    )
                ],
                "older than",
            ),
        ]
        for assignments, needle in cases:
            with self.subTest(needle=needle):
                self.setUp()
                directory = self.make_ready()
                self.zb_ok("program", "set", "acme", *assignments)
                code, out, err = self.run_zb("gate", "check", "acme", "--json")
                self.assertEqual(code, 2, err)
                payload = json.loads(out)
                self.assertEqual(payload["result"], "BLOCKED")
                self.assertTrue(
                    any(needle in reason for reason in payload["reasons"]), payload["reasons"]
                )
                self.assertEqual(
                    self.read_json(directory / "program.json")["gate"]["state"], "blocked"
                )

    def test_asset_exact_row_passes(self):
        self.make_ready_scope(
            [
                {"asset": "org-alpha", "bounty": True},
                {"asset": "org-alpha/sub-repo", "bounty": True},
            ]
        )
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 0, err)
        self.assertEqual(json.loads(out)["result"], "PASS")
        directory = self.root / "programs/hackerone/org-alpha"
        self.assertEqual(self.read_json(directory / "program.json")["gate"]["asset"], "org-alpha/sub-repo")

    def test_asset_parent_row_only_is_blocked(self):
        self.make_ready_scope([{"asset": "org-alpha", "bounty": True}])
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 2, err)
        payload = json.loads(out)
        self.assertEqual(payload["result"], "BLOCKED")
        self.assertTrue(any("no scope row with asset" in r for r in payload["reasons"]), payload["reasons"])

    def test_asset_absent_is_blocked(self):
        self.make_ready_scope([{"asset": "org-alpha/other", "bounty": True}])
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 2, err)
        self.assertEqual(json.loads(out)["result"], "BLOCKED")

    def test_asset_bounty_false_is_blocked(self):
        self.make_ready_scope(
            [
                {"asset": "org-alpha", "bounty": True},
                {"asset": "org-alpha/sub-repo", "bounty": False},
            ]
        )
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 2, err)
        payload = json.loads(out)
        self.assertEqual(payload["result"], "BLOCKED")
        self.assertTrue(any("does not have bounty true" in r for r in payload["reasons"]), payload["reasons"])

    def test_policy_hash_mismatch_blocks(self):
        directory = self.make_ready_scope([{"asset": "org-alpha/sub-repo", "bounty": True}])
        good = hashlib.sha256(b"# Policy").hexdigest()
        snapshot = f"---\nsource: test\nsha256: {good}\n---\n\n# Policy\n"
        (directory / "policy.md").write_text(snapshot, encoding="utf-8")
        self.zb_ok(
            "program",
            "set",
            "org-alpha",
            "policy=" + json.dumps({"fetched_at": zb.utc_now(), "source": "test", "sha256": good}),
        )
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 0, err)
        self.zb_ok(
            "program",
            "set",
            "org-alpha",
            "policy=" + json.dumps({"fetched_at": zb.utc_now(), "source": "test", "sha256": "f" * 64}),
        )
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 2, err)
        payload = json.loads(out)
        self.assertTrue(any("hash mismatch" in r for r in payload["reasons"]), payload["reasons"])
        self.zb_ok(
            "program",
            "set",
            "org-alpha",
            "policy=" + json.dumps({"fetched_at": zb.utc_now(), "source": "test", "sha256": good}),
        )
        (directory / "policy.md").write_text(snapshot.replace("# Policy", "# Tampered"), encoding="utf-8")
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 2, err)
        payload = json.loads(out)
        self.assertTrue(any("does not match" in r for r in payload["reasons"]), payload["reasons"])

    def _policy_with_sha(self, directory, sha):
        self.zb_ok(
            "program",
            "set",
            "org-alpha",
            "policy=" + json.dumps({"fetched_at": zb.utc_now(), "source": "test", "sha256": sha}),
        )

    def test_policy_crlf_snapshot_passes(self):
        directory = self.make_ready_scope([{"asset": "org-alpha/sub-repo", "bounty": True}])
        good = hashlib.sha256(b"# Policy").hexdigest()
        crlf = f"---\r\nsource: test\r\nsha256: {good}\r\n---\r\n\r\n# Policy\r\n"
        (directory / "policy.md").write_bytes(crlf.encode("utf-8"))
        self._policy_with_sha(directory, good)
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 0, err)
        self.assertEqual(json.loads(out)["result"], "PASS")

    def test_policy_invalid_utf8_blocks_without_traceback(self):
        directory = self.make_ready_scope([{"asset": "org-alpha/sub-repo", "bounty": True}])
        (directory / "policy.md").write_bytes(b"\xff\xfe not utf-8 \x80\n")
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 2, err)
        self.assertNotIn("Traceback", err)
        payload = json.loads(out)
        self.assertTrue(any("not valid UTF-8" in r for r in payload["reasons"]), payload["reasons"])

    def test_policy_meta_only_hash_match_then_mismatch(self):
        directory = self.make_ready_scope([{"asset": "org-alpha/sub-repo", "bounty": True}])
        good = hashlib.sha256(b"# Policy").hexdigest()
        (directory / "policy.md").write_text("# Policy\n", encoding="utf-8")
        self._policy_with_sha(directory, good)
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 0, err)
        self._policy_with_sha(directory, "f" * 64)
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 2, err)
        payload = json.loads(out)
        self.assertTrue(
            any("body does not match the recorded hash" in r for r in payload["reasons"]),
            payload["reasons"],
        )

    def test_no_recorded_hash_blocks_until_refetched(self):
        directory = self.make_ready_scope([{"asset": "org-alpha/sub-repo", "bounty": True}])
        (directory / "policy.md").write_text("# Tampered policy\n", encoding="utf-8")
        for meta in (
            {"fetched_at": zb.utc_now(), "source": "test", "sha256": "x"},
            {"fetched_at": zb.utc_now(), "source": "test"},
        ):
            self.zb_ok("program", "set", "org-alpha", "policy=" + json.dumps(meta))
            code, out, err = self.run_zb(
                "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
            )
            self.assertEqual(code, 2, err)
            payload = json.loads(out)
            self.assertTrue(
                any("no recorded policy hash" in r for r in payload["reasons"]), payload["reasons"]
            )
        good = hashlib.sha256(b"# Policy").hexdigest()
        (directory / "policy.md").write_text("# Policy\n", encoding="utf-8")
        self._policy_with_sha(directory, good)
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 0, err)

    def test_policy_frontmatter_without_sha_uses_body_hash(self):
        directory = self.make_ready_scope([{"asset": "org-alpha/sub-repo", "bounty": True}])
        good = hashlib.sha256(b"# Policy").hexdigest()
        (directory / "policy.md").write_text("---\nsource: test\n---\n\n# Policy\n", encoding="utf-8")
        self._policy_with_sha(directory, good)
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 0, err)
        self._policy_with_sha(directory, "f" * 64)
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 2, err)
        payload = json.loads(out)
        self.assertTrue(
            any("body does not match the recorded hash" in r for r in payload["reasons"]),
            payload["reasons"],
        )

    def test_policy_unreadable_blocks_with_generic_reason(self):
        directory = self.make_ready_scope([{"asset": "org-alpha/sub-repo", "bounty": True}])
        policy = directory / "policy.md"
        os.chmod(policy, 0)
        try:
            code, out, err = self.run_zb(
                "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
            )
        finally:
            os.chmod(policy, 0o644)
        self.assertEqual(code, 2, err)
        payload = json.loads(out)
        self.assertTrue(
            any("policy snapshot unreadable" in r for r in payload["reasons"]), payload["reasons"]
        )
        self.assertFalse(
            any("not valid UTF-8" in r for r in payload["reasons"]), payload["reasons"]
        )

    def test_policy_cr_only_snapshot_passes(self):
        directory = self.make_ready_scope([{"asset": "org-alpha/sub-repo", "bounty": True}])
        good = hashlib.sha256(b"# Policy").hexdigest()
        cr = f"---\rsource: test\rsha256: {good}\r---\r\r# Policy\r"
        (directory / "policy.md").write_bytes(cr.encode("utf-8"))
        self._policy_with_sha(directory, good)
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 0, err)

    def test_policy_bom_snapshot_passes(self):
        directory = self.make_ready_scope([{"asset": "org-alpha/sub-repo", "bounty": True}])
        good = hashlib.sha256(b"# Policy").hexdigest()
        snapshot = f"---\nsource: test\nsha256: {good}\n---\n\n# Policy\n"
        (directory / "policy.md").write_bytes(b"\xef\xbb\xbf" + snapshot.encode("utf-8"))
        self._policy_with_sha(directory, good)
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 0, err)

    def test_missing_policy_file_blocks(self):
        directory = self.make_ready_scope([{"asset": "org-alpha/sub-repo", "bounty": True}])
        (directory / "policy.md").unlink()
        code, out, err = self.run_zb(
            "gate", "check", "org-alpha", "--asset", "org-alpha/sub-repo", "--json"
        )
        self.assertEqual(code, 2, err)
        payload = json.loads(out)
        self.assertTrue(any("no policy snapshot" in r for r in payload["reasons"]), payload["reasons"])


class ImportTests(ZbTestCase):
    def test_import_shape_and_idempotency(self):
        self.init()
        fixture = self.tmp / "policies"
        write_policy_fixture(fixture)
        out = self.zb_ok("import", "policies", str(fixture))
        self.assertIn("acme.json: created", out)
        self.assertIn("bravo.json: created", out)
        acme = self.root / "programs/hackerone/acme"
        record = self.read_json(acme / "program.json")
        self.assertEqual(record["state"], "open")
        self.assertEqual(record["paid_90d"], 1500)
        self.assertEqual(len(record["scope"]), 2)
        self.assertEqual(record["policy"]["source"], "import:acme.json")
        self.assertTrue((acme / "policy.md").is_file())
        bravo = self.root / "programs/hackerone/bravo"
        self.assertIsNone(self.read_json(bravo / "program.json")["policy"])
        self.assertFalse((bravo / "policy.md").exists())
        before = tree_snapshot(self.root)
        out = self.zb_ok("import", "policies", str(fixture))
        self.assertIn("acme.json: unchanged", out)
        self.assertIn("bravo.json: unchanged", out)
        self.assertEqual(tree_snapshot(self.root), before)

    def test_import_change_appends_event(self):
        self.init()
        fixture = self.tmp / "policies"
        write_policy_fixture(fixture)
        self.zb_ok("import", "policies", str(fixture))
        events = self.root / "programs/hackerone/acme/events.jsonl"
        count = len(events.read_text().splitlines())
        payload = json.loads((fixture / "acme.json").read_text())
        payload["data"]["team"]["offers_bounties"] = False
        (fixture / "acme.json").write_text(json.dumps(payload), encoding="utf-8")
        out = self.zb_ok("import", "policies", str(fixture))
        self.assertIn("acme.json: updated", out)
        self.assertEqual(len(events.read_text().splitlines()), count + 1)
        record = self.read_json(self.root / "programs/hackerone/acme/program.json")
        self.assertFalse(record["offers_bounties"])


class ImportEdgeTests(ZbTestCase):
    def test_import_rejects_null_team(self):
        self.init()
        fixture = self.tmp / "bad"
        fixture.mkdir()
        (fixture / "null.json").write_text(
            json.dumps({"data": {"team": None}}), encoding="utf-8"
        )
        code, out, _err = self.run_zb("import", "policies", str(fixture))
        self.assertEqual(code, 1)
        self.assertIn("no team object", out)

    def test_import_expands_home(self):
        self.init()
        fixture = self.home / "policies"
        fixture.mkdir()
        payload = {"team": {"handle": "acme", "submission_state": "open"}}
        (fixture / "acme.json").write_text(json.dumps(payload), encoding="utf-8")
        out = self.zb_ok("import", "policies", "~/policies")
        self.assertIn("acme.json: created", out)

    def test_policy_token_is_not_a_doctor_error(self):
        self.init()
        fixture = self.tmp / "policies"
        fixture.mkdir()
        payload = {
            "team": {
                "handle": "acme",
                "submission_state": "open",
                "policy": "Example token: ghp_" + "a" * 36,
            }
        }
        (fixture / "acme.json").write_text(json.dumps(payload), encoding="utf-8")
        self.zb_ok("import", "policies", str(fixture))
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 0, out)
        self.assertIn("ghp_", (self.root / "programs/hackerone/acme/policy.md").read_text())


class FindingTests(ZbTestCase):
    def test_new_show_set_and_hunt_link(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("hunt", "add", "lane1", "--program", "acme")
        out = self.zb_ok(
            "finding",
            "new",
            "hackerone/acme/cache-poison",
            "--title",
            "Cache poisoning",
            "--hunt",
            "lane1",
        )
        directory = self.root / "findings/hackerone/acme/cache-poison"
        self.assertEqual(Path(out.strip()), directory)
        record = self.read_json(directory / "finding.json")
        self.assertEqual(record["state"], "provisional")
        self.assertEqual(record["hunt"], next((self.root / "hunts").iterdir()).name)
        hunt = self.read_json(next((self.root / "hunts").iterdir()) / "hunt.json")
        self.assertEqual(hunt["findings"], ["hackerone/acme/cache-poison"])
        self.assertFalse((directory / "FORM.md").exists())
        self.assertEqual((directory / "NOTES.md").read_text(), "# Cache poisoning\n")
        self.assertTrue((directory / ".scratch").is_dir())
        self.assertIn("Cache poisoning", self.zb_ok("finding", "show", "cache-poison"))
        self.zb_ok("finding", "set", "cache-poison", "state=poc")
        events = [
            json.loads(line)
            for line in (self.root / "programs/hackerone/acme/events.jsonl")
            .read_text()
            .splitlines()
        ]
        self.assertEqual(events[-1]["event"], "finding_set")
        self.assertEqual(events[-1]["finding"], "cache-poison")
        self.assertEqual(events[-1]["data"]["state_to"], "poc")
        listed = json.loads(self.zb_ok("finding", "list", "--program", "acme", "--json"))
        self.assertEqual(len(listed), 1)

    def test_new_stamps_asset_from_hunt(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.zb_ok("hunt", "add", "lane1", "--program", "org-alpha", "--asset", "org-alpha/sub-repo")
        self.zb_ok(
            "finding",
            "new",
            "hackerone/org-alpha/x",
            "--title",
            "X",
            "--hunt",
            "lane1",
        )
        record = self.read_json(self.root / "findings/hackerone/org-alpha/x/finding.json")
        self.assertEqual(record["asset"], "org-alpha/sub-repo")

    def test_new_without_hunt_asset_records_null(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.zb_ok("finding", "new", "hackerone/org-alpha/x", "--title", "X")
        record = self.read_json(self.root / "findings/hackerone/org-alpha/x/finding.json")
        self.assertIsNone(record["asset"])

    def test_new_asset_flag_stamps_without_hunt(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.zb_ok(
            "finding", "new", "hackerone/org-alpha/x", "--title", "X",
            "--asset", "org-alpha/sub-repo",
        )
        record = self.read_json(self.root / "findings/hackerone/org-alpha/x/finding.json")
        self.assertEqual(record["asset"], "org-alpha/sub-repo")

    def test_new_asset_flag_conflicts_with_hunt_asset(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.zb_ok("hunt", "add", "lane1", "--program", "org-alpha", "--asset", "org-alpha/sub-repo")
        code, _out, err = self.run_zb(
            "finding", "new", "hackerone/org-alpha/x", "--title", "X",
            "--hunt", "lane1", "--asset", "org-alpha/other",
        )
        self.assertNotEqual(code, 0)
        self.assertIn("conflicts with hunt asset", err)

    def test_finding_flags_roundtrip_and_caps(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.zb_ok("finding", "new", "hackerone/org-alpha/x", "--title", "X")
        record = self.read_json(self.root / "findings/hackerone/org-alpha/x/finding.json")
        self.assertEqual(record["flags"], [])
        self.zb_ok("finding", "set", "x", 'flags=["severity above scope max: medium"]')
        record = self.read_json(self.root / "findings/hackerone/org-alpha/x/finding.json")
        self.assertEqual(record["flags"], ["severity above scope max: medium"])
        code, _out, err = self.run_zb("finding", "set", "x", 'flags=["' + "y" * 161 + '"]')
        self.assertNotEqual(code, 0)
        self.assertIn("exceeds 160 characters", err)

    def test_legacy_finding_without_asset_still_validates(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.zb_ok("finding", "new", "hackerone/org-alpha/x", "--title", "X")
        path = self.root / "findings/hackerone/org-alpha/x/finding.json"
        record = self.read_json(path)
        record.pop("asset", None)
        self.write_json(path, record)
        code, out, err = self.run_zb("doctor")
        self.assertEqual(code, 0, err)
        self.assertIn("doctor: 0 errors", out)

    def test_hunt_set_asset_backfills_linked_findings(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.zb_ok("hunt", "add", "lane1", "--program", "org-alpha")
        self.zb_ok("finding", "new", "hackerone/org-alpha/x", "--title", "X", "--hunt", "lane1")
        self.zb_ok("finding", "new", "hackerone/org-alpha/y", "--title", "Y", "--hunt", "lane1")
        self.zb_ok(
            "program", "set", "org-alpha", 'scope=[{"asset": "org-alpha/other", "bounty": true}]'
        )
        self.zb_ok("finding", "set", "y", "asset=org-alpha/other")
        self.zb_ok("hunt", "set", "lane1", "asset=org-alpha/sub-repo")
        x = self.read_json(self.root / "findings/hackerone/org-alpha/x/finding.json")
        y = self.read_json(self.root / "findings/hackerone/org-alpha/y/finding.json")
        self.assertEqual(x["asset"], "org-alpha/sub-repo")
        self.assertEqual(y["asset"], "org-alpha/other")

    def test_hunt_link_cross_program_refused(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.program("hackerone/org-beta")
        self.zb_ok("hunt", "add", "lane1", "--program", "org-alpha", "--asset", "org-alpha/sub-repo")
        self.zb_ok("finding", "new", "hackerone/org-beta/y", "--title", "Y")
        code, _out, err = self.run_zb("hunt", "link", "lane1", "y")
        self.assertEqual(code, 1, err)
        self.assertIn("belongs to program", err)
        record = self.read_json(self.root / "findings/hackerone/org-beta/y/finding.json")
        self.assertIsNone(record["asset"])
        self.assertIsNone(record["hunt"])
        hunt = self.read_json(next((self.root / "hunts").iterdir()) / "hunt.json")
        self.assertEqual(hunt["findings"], [])

    def test_hunt_set_reports_dangling_finding_ref(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.zb_ok("hunt", "add", "lane1", "--program", "org-alpha")
        hunt_dir = next((self.root / "hunts").iterdir())
        hunt = self.read_json(hunt_dir / "hunt.json")
        hunt["findings"] = ["hackerone/org-alpha/ghost"]
        self.write_json(hunt_dir / "hunt.json", hunt)
        code, _out, err = self.run_zb("hunt", "set", "lane1", "asset=org-alpha/sub-repo")
        self.assertEqual(code, 0, err)
        self.assertIn("dangling", err)

    def test_finding_set_rejects_cross_program_hunt(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.program("hackerone/org-beta")
        self.zb_ok("hunt", "add", "lane1", "--program", "org-beta")
        self.zb_ok("finding", "new", "hackerone/org-alpha/x", "--title", "X")
        code, _out, err = self.run_zb("finding", "set", "x", "hunt=lane1")
        self.assertEqual(code, 1, err)
        self.assertIn("belongs to program", err)
        record = self.read_json(self.root / "findings/hackerone/org-alpha/x/finding.json")
        self.assertIsNone(record["hunt"])

    def test_finding_set_asset_requires_scope_row(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.zb_ok("finding", "new", "hackerone/org-alpha/x", "--title", "X")
        code, _out, err = self.run_zb("finding", "set", "x", "asset=org-alpha/sub-repo")
        self.assertEqual(code, 1, err)
        self.assertIn("not in scope", err)
        self.zb_ok(
            "program", "set", "org-alpha", 'scope=[{"asset": "org-alpha/sub-repo", "bounty": false}]'
        )
        self.zb_ok("finding", "set", "x", "asset=org-alpha/sub-repo")
        record = self.read_json(self.root / "findings/hackerone/org-alpha/x/finding.json")
        self.assertEqual(record["asset"], "org-alpha/sub-repo")

    def test_hunt_link_stamps_already_linked_finding(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.zb_ok(
            "program", "set", "org-alpha", 'scope=[{"asset": "org-alpha/other", "bounty": true}]'
        )
        self.zb_ok("hunt", "add", "lane1", "--program", "org-alpha", "--asset", "org-alpha/sub-repo")
        hunt_name = next((self.root / "hunts").iterdir()).name
        self.zb_ok("finding", "new", "hackerone/org-alpha/x", "--title", "X")
        self.zb_ok("finding", "new", "hackerone/org-alpha/y", "--title", "Y")
        self.zb_ok("finding", "set", "y", "asset=org-alpha/other")
        for slug in ("x", "y"):
            path = self.root / f"findings/hackerone/org-alpha/{slug}/finding.json"
            record = self.read_json(path)
            record["hunt"] = hunt_name
            self.write_json(path, record)
        self.zb_ok("hunt", "link", "lane1", "x")
        self.zb_ok("hunt", "link", "lane1", "y")
        x = self.read_json(self.root / "findings/hackerone/org-alpha/x/finding.json")
        y = self.read_json(self.root / "findings/hackerone/org-alpha/y/finding.json")
        self.assertEqual(x["asset"], "org-alpha/sub-repo")
        self.assertEqual(y["asset"], "org-alpha/other")

    def test_hunt_link_same_program_stamps(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.zb_ok("hunt", "add", "lane1", "--program", "org-alpha", "--asset", "org-alpha/sub-repo")
        self.zb_ok("finding", "new", "hackerone/org-alpha/x", "--title", "X")
        self.zb_ok("hunt", "link", "lane1", "x")
        record = self.read_json(self.root / "findings/hackerone/org-alpha/x/finding.json")
        self.assertEqual(record["asset"], "org-alpha/sub-repo")

    def test_hunt_set_wrong_hunt_linkage_does_not_stamp(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.zb_ok("hunt", "add", "h1", "--program", "org-alpha")
        self.zb_ok("hunt", "add", "h2", "--program", "org-alpha")
        self.zb_ok("finding", "new", "hackerone/org-alpha/x", "--title", "X", "--hunt", "h1")
        h2_dir = next((self.root / "hunts").glob("*-h2"))
        h2 = self.read_json(h2_dir / "hunt.json")
        h2["findings"] = ["hackerone/org-alpha/x"]
        self.write_json(h2_dir / "hunt.json", h2)
        code, _out, err = self.run_zb("hunt", "set", "h2", "asset=org-alpha/sub-repo")
        self.assertEqual(code, 0, err)
        self.assertIn("warning", err)
        record = self.read_json(self.root / "findings/hackerone/org-alpha/x/finding.json")
        self.assertIsNone(record["asset"])

    def test_finding_new_cross_program_hunt_refused(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.program("hackerone/org-beta")
        self.zb_ok("hunt", "add", "lane1", "--program", "org-beta", "--asset", "org-beta/sub-repo")
        code, _out, err = self.run_zb(
            "finding", "new", "hackerone/org-alpha/x", "--title", "X", "--hunt", "lane1"
        )
        self.assertEqual(code, 1, err)
        self.assertIn("belongs to program", err)
        self.assertFalse((self.root / "findings/hackerone/org-alpha/x").exists())

    def test_hunt_set_rejects_clearing_asset(self):
        self.init()
        self.program("hackerone/org-alpha")
        self.zb_ok("hunt", "add", "lane1", "--program", "org-alpha", "--asset", "org-alpha/sub-repo")
        for value in ("asset=null", "asset="):
            code, _out, err = self.run_zb("hunt", "set", "lane1", value)
            self.assertEqual(code, 1, err)
            self.assertIn("cannot clear", err)
        hunt = self.read_json(next((self.root / "hunts").iterdir()) / "hunt.json")
        self.assertEqual(hunt["asset"], "org-alpha/sub-repo")

    def test_new_refuses_unknown_program(self):
        self.init()
        code, _out, err = self.run_zb("finding", "new", "ghost/prog/x", "--title", "X")
        self.assertEqual(code, 1)
        self.assertIn("program not found", err)

    def test_set_refuses_program_change(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("finding", "new", "hackerone/acme/x", "--title", "X")
        code, _out, err = self.run_zb("finding", "set", "x", "program=hackerone/other")
        self.assertEqual(code, 1)
        self.assertIn("cannot change finding 'program'", err)

    def test_link_moves_finding_between_hunts(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("hunt", "add", "h1", "--program", "acme")
        self.zb_ok("hunt", "add", "h2", "--program", "acme")
        self.zb_ok("finding", "new", "hackerone/acme/x", "--title", "X")
        self.zb_ok("hunt", "link", "h1", "x")
        self.zb_ok("hunt", "link", "h2", "x")
        h1_dir = next((self.root / "hunts").glob("*-h1"))
        h2_dir = next((self.root / "hunts").glob("*-h2"))
        self.assertEqual(self.read_json(h1_dir / "hunt.json")["findings"], [])
        self.assertEqual(
            self.read_json(h2_dir / "hunt.json")["findings"], ["hackerone/acme/x"]
        )
        finding = self.read_json(self.root / "findings/hackerone/acme/x/finding.json")
        self.assertEqual(finding["hunt"], h2_dir.name)

    def test_hunt_link_updates_both_sides(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("hunt", "add", "lane1", "--program", "acme")
        self.zb_ok("finding", "new", "hackerone/acme/x", "--title", "X")
        self.zb_ok("hunt", "link", "lane1", "x")
        hunt_dir = next((self.root / "hunts").iterdir())
        hunt = self.read_json(hunt_dir / "hunt.json")
        self.assertEqual(hunt["findings"], ["hackerone/acme/x"])
        finding = self.read_json(self.root / "findings/hackerone/acme/x/finding.json")
        self.assertEqual(finding["hunt"], hunt_dir.name)


class FindingGitTests(ZbTestCase):
    def git_status(self, directory: Path) -> list[str]:
        result = subprocess.run(
            ["git", "-C", str(directory), "status", "--porcelain", "--untracked-files=all"],
            check=True,
            capture_output=True,
            text=True,
        )
        return sorted(line[3:] for line in result.stdout.splitlines())

    def test_new_tracks_only_user_facing_files(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("finding", "new", "hackerone/acme/x", "--title", "X")
        directory = self.root / "findings/hackerone/acme/x"
        self.assertTrue((directory / ".git").is_dir())
        self.assertEqual((directory / ".gitignore").read_text(encoding="utf-8"), zb.FINDING_GITIGNORE)
        (directory / "FORM.md").write_text("---\ntitle: X\n---\n## Summary\n", encoding="utf-8")
        (directory / ".scratch" / "video-v1").mkdir()
        (directory / ".scratch" / "video-v1" / "final.mp4").write_bytes(b"video")
        (directory / ".scratch" / "REPORT.md").write_text("report\n", encoding="utf-8")
        (directory / "POC.mp4").symlink_to(".scratch/video-v1/final.mp4")
        self.assertEqual(
            self.git_status(directory), [".gitignore", "FORM.md", "NOTES.md", "POC.mp4"]
        )

    def test_git_init_backfills_and_is_idempotent(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("finding", "new", "hackerone/acme/x", "--title", "X")
        directory = self.root / "findings/hackerone/acme/x"
        force_rmtree(directory / ".git")
        (directory / ".gitignore").unlink()
        out = self.zb_ok("finding", "git-init", "x")
        self.assertIn("initialized git repo", out)
        self.assertIn("wrote .gitignore", out)
        self.assertTrue((directory / ".git").is_dir())
        out = self.zb_ok("finding", "git-init", "hackerone/acme/x")
        self.assertEqual(out.strip(), "already initialized")

    def test_git_init_keeps_a_custom_gitignore(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("finding", "new", "hackerone/acme/x", "--title", "X")
        ignore = self.root / "findings/hackerone/acme/x/.gitignore"
        ignore.write_text("*.mp4\n", encoding="utf-8")
        code, _out, err = self.run_zb("finding", "git-init", "x")
        self.assertEqual(code, 0, err)
        self.assertIn("differs from the zb whitelist", err)
        self.assertEqual(ignore.read_text(encoding="utf-8"), "*.mp4\n")

    def test_new_without_git_still_creates_the_finding(self):
        self.init()
        self.program("hackerone/acme")
        empty = self.tmp / "no-bin"
        empty.mkdir()
        code, out, err = self.run_zb(
            "finding", "new", "hackerone/acme/x", "--title", "X", env={"PATH": str(empty)}
        )
        self.assertEqual(code, 0, err)
        self.assertIn("git is not installed", err)
        self.assertIn("zb finding git-init hackerone/acme/x", err)
        directory = Path(out.strip())
        self.assertTrue((directory / "finding.json").is_file())
        self.assertFalse((directory / ".git").exists())

    def test_git_init_without_git_fails_with_a_message(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("finding", "new", "hackerone/acme/x", "--title", "X")
        directory = self.root / "findings/hackerone/acme/x"
        force_rmtree(directory / ".git")
        empty = self.tmp / "no-bin-init"
        empty.mkdir()
        code, _out, err = self.run_zb("finding", "git-init", "x", env={"PATH": str(empty)})
        self.assertNotEqual(code, 0)
        self.assertIn("git", err)
        self.assertNotIn("Traceback", err)
        self.assertFalse((directory / ".git").exists())

    def test_doctor_accepts_git_entries(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("finding", "new", "hackerone/acme/x", "--title", "X")
        _code, out, _err = self.run_zb("doctor")
        self.assertNotIn("unexpected entry", out)

class LedgerTests(ZbTestCase):
    def test_add_and_search(self):
        self.init()
        self.zb_ok(
            "ledger",
            "add",
            "--target",
            "acme/api",
            "--verdict",
            "rejected",
            "--component",
            "cache",
            "--reason",
            "Duplicate of known report",
        )
        self.zb_ok(
            "ledger",
            "add",
            "--target",
            "bravo/web",
            "--verdict",
            "finding",
            "--json",
            '{"cwe": "CWE-79", "impact": "XSS"}',
        )
        lines = (self.root / "ledger.jsonl").read_text().splitlines()
        self.assertEqual(len(lines), 2)
        self.assertEqual(json.loads(lines[0])["verdict"], "rejected")
        matches = self.zb_ok("ledger", "search", "DUPLICATE")
        self.assertIn("acme/api", matches)
        self.assertNotIn("bravo/web", matches)
        self.assertIn("bravo/web", self.zb_ok("ledger", "search", "79", "--field", "cwe"))
        self.assertEqual(self.zb_ok("ledger", "search", "79", "--field", "target").strip(), "")
        payload = json.loads(self.zb_ok("ledger", "search", "xss", "--json"))
        self.assertEqual(len(payload), 1)
        self.assertEqual(payload[0]["cwe"], "CWE-79")

    def test_bad_verdict_is_rejected(self):
        self.init()
        code, _out, err = self.run_zb("ledger", "add", "--target", "x", "--verdict", "nope")
        self.assertEqual(code, 1)
        self.assertIn("bad enum", err)


class DoctorTests(ZbTestCase):
    def test_clean_on_fresh_import(self):
        self.init()
        fixture = self.tmp / "policies"
        write_policy_fixture(fixture)
        self.zb_ok("import", "policies", str(fixture))
        code, out, err = self.run_zb("doctor")
        self.assertEqual(code, 0, out + err)
        self.assertIn("doctor: 0 errors", out)

    def test_policy_scan_exemption_is_only_program_snapshots(self):
        self.init()
        self.program("hackerone/acme")
        directory = self.root / "programs/hackerone/acme"
        (directory / "policy.md").write_text("token: ghp_" + "a" * 36 + "\n", encoding="utf-8")
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 0, out)
        scratch = self.root / "findings/hackerone/acme/x/.scratch"
        scratch.mkdir(parents=True)
        (scratch / "policy.md").write_text("token: ghp_" + "b" * 36 + "\n", encoding="utf-8")
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 1)
        self.assertIn(".scratch/policy.md", out)
        self.assertIn("secret-looking value", out)

    def test_catches_planted_problems(self):
        self.init()
        self.program("hackerone/acme")
        self.write_json(
            self.root / "platforms/evil.json",
            {"id": "evil", "name": "Evil", "password": "hunter2"},
        )
        (self.root / "programs/hackerone/acme/NOTES.md").write_text(
            "token: ghp_" + "a" * 36 + "\n", encoding="utf-8"
        )
        self.zb_ok("program", "set", "acme", "vendor=missing")
        events = self.root / "programs/hackerone/acme/events.jsonl"
        with events.open("a", encoding="utf-8") as handle:
            handle.write("this is not json\n")
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 1)
        self.assertIn("secret-looking key", out)
        self.assertIn("secret-looking value", out)
        self.assertIn("dangling ref: program.vendor", out)
        self.assertIn("invalid JSONL", out)
        code, out, _err = self.run_zb("doctor", "--json")
        self.assertEqual(code, 1)
        payload = json.loads(out)
        self.assertTrue(any("secret-looking key" in message for message in payload["errors"]))
        self.assertTrue(any("invalid JSONL" in message for message in payload["errors"]))

    def test_broken_symlink_and_finding_extra_entries(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("finding", "new", "hackerone/acme/x", "--title", "X")
        directory = self.root / "findings/hackerone/acme/x"
        (directory / "POC.mp4").symlink_to(directory / ".scratch/missing.mp4")
        (directory / "junk.txt").write_text("junk", encoding="utf-8")
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 1)
        self.assertIn("broken symlink", out)
        self.assertIn("unexpected entry", out)


    def test_policy_frontmatter_sha_mismatch_is_error(self):
        self.init()
        self.program("hackerone/acme")
        directory = self.root / "programs/hackerone/acme"
        (directory / "policy.md").write_text(
            "---\nsource: test\nsha256: " + "0" * 64 + "\n---\n\n# Policy\nBe nice.\n",
            encoding="utf-8",
        )
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 1)
        self.assertIn("frontmatter sha256 does not match", out)

    def test_unparsed_detail_tolerates_recursion_error(self):
        with mock.patch.object(zb.json, "loads", side_effect=RecursionError("deep")):
            self.assertEqual(
                zb.unparsed_detail("[]", ".json"), "not valid JSON; scanned as text"
            )

    def test_read_json_deeply_nested_raises_zberror(self):
        path = self.tmp / "deep.json"
        path.write_text("[]", encoding="utf-8")
        with mock.patch.object(zb.json, "load", side_effect=RecursionError("deep")):
            with self.assertRaises(zb.ZbError):
                zb.read_json(path)

    def test_doctor_reports_non_utf8_json_instead_of_crashing(self):
        self.init()
        bad = self.root / "findings/bad.json"
        bad.parent.mkdir(parents=True, exist_ok=True)
        bad.write_bytes(b"\xfa\xfb not json")
        code, out, err = self.run_zb("doctor")
        self.assertEqual(code, 1)
        self.assertIn("bad.json: not valid UTF-8", out)
        self.assertNotIn("Traceback", err)

    def test_doctor_warns_when_open_bounty_program_has_no_payout(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("program", "set", "acme", "state=open", "offers_bounties=true")
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 0)
        self.assertIn("payout band not recorded", out)

    def test_warn_uv_missing(self):
        warnings: list[str] = []
        with mock.patch.object(zb.shutil, "which", return_value=None):
            zb.warn_uv_missing(warnings)
        self.assertTrue(any("not found on PATH" in warning for warning in warnings))
        warnings.clear()
        with mock.patch.object(zb.shutil, "which", return_value="/usr/bin/uv"):
            zb.warn_uv_missing(warnings)
        self.assertEqual(warnings, [])


class H1PayoutMappingTests(ZbTestCase):
    def _team(self):
        def edge(node):
            return {"node": node}

        return {
            "handle": "acme",
            "submission_state": "open",
            "offers_bounties": True,
            "bounty_table": {
                "bounty_table_rows": {
                    "edges": [
                        edge({"name": "Non-Core", "use_range": False, "low": 50, "medium": 250, "high": 1000, "critical": 2000}),
                        edge({"name": "Core", "use_range": True, "low": 500, "low_minimum": 100, "medium": 3500, "medium_minimum": 500, "high": 8500, "high_minimum": 3500, "critical": 20000, "critical_minimum": 8500}),
                    ]
                }
            },
            "structured_scopes": {
                "edges": [
                    edge({"asset_identifier": "core.example.com", "asset_type": "Domain", "eligible_for_bounty": True, "eligible_for_submission": True, "max_severity": "high", "archived_at": None, "instruction": "[Core]\nCore product"}),
                    edge({"asset_identifier": "docs.example.com", "asset_type": "Domain", "eligible_for_bounty": False, "eligible_for_submission": True, "max_severity": "critical", "instruction": "Docs, no tier tag"}),
                    edge({"asset_identifier": "old.example.com", "asset_type": "Domain", "eligible_for_bounty": True, "archived_at": "2026-01-01T00:00:00Z", "instruction": "[Core] retired"}),
                ]
            },
        }

    def test_apply_h1_team_stores_payout_rows_and_maps_scope(self):
        record = zb.new_program("hackerone", "acme")
        zb.apply_h1_team(record, self._team(), "2026-12-12T00:00:00Z")
        zb.validate_record("program", record)
        rows = record["payout"]["rows"]
        self.assertEqual([row["name"] for row in rows], ["Non-Core", "Core"])
        self.assertEqual(rows[0]["critical"], 2000)
        self.assertEqual(rows[1]["critical"], [8500, 20000])
        self.assertEqual(record["payout"]["fetched_at"], "2026-12-12T00:00:00Z")
        self.assertEqual(record["payout"]["source"], "https://hackerone.com/acme")
        scopes = {row["asset"]: row for row in record["scope"]}
        self.assertEqual(sorted(scopes), ["core.example.com", "docs.example.com"])
        self.assertEqual(scopes["core.example.com"]["payout_row"], "Core")
        self.assertEqual(scopes["core.example.com"]["max_severity"], "high")
        self.assertIsNone(scopes["docs.example.com"]["payout_row"])


class DoctorRootTests(ZbTestCase):
    def test_missing_store_is_an_error(self):
        code, out, _err = self.run_zb("doctor", root=False)
        self.assertEqual(code, 1)
        self.assertIn("does not exist", out)

    def test_workspace_marker_is_not_a_store(self):
        workspace = self.tmp / "ws"
        workspace.mkdir()
        (workspace / ".zubug").write_text(
            json.dumps({"role": "workspace", "store": str(self.root)}), encoding="utf-8"
        )
        code, out, _err = self.run_zb("doctor", "--root", str(workspace), root=False)
        self.assertEqual(code, 1)
        self.assertIn("workspace marker", out)

    def test_empty_workspace_store_field_is_an_error(self):
        self.init()
        workspace = self.tmp / "ws"
        workspace.mkdir()
        (workspace / ".zubug").write_text(
            json.dumps({"role": "workspace", "store": ""}), encoding="utf-8"
        )
        config = {"workspace": str(workspace), "payout_gate": None, "installed": None, "releases": []}
        (self.root / "config.json").write_text(json.dumps(config), encoding="utf-8")
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 1)
        self.assertIn("store is empty", out)


class SecretRefusalTests(ZbTestCase):
    def test_set_refuses_secret_keys_and_values(self):
        self.init()
        self.program("hackerone/acme")
        path = self.root / "programs/hackerone/acme/program.json"
        before = path.read_bytes()
        code, _out, err = self.run_zb("program", "set", "acme", "api_token=abc")
        self.assertEqual(code, 1)
        self.assertIn("secret", err)
        self.assertEqual(path.read_bytes(), before)
        self.assertFalse((path.parent / "events.jsonl").exists())
        code, _out, err = self.run_zb("program", "set", "acme", "notes=ghp_" + "b" * 36)
        self.assertEqual(code, 1)
        self.assertEqual(path.read_bytes(), before)

    def test_key_prefixes_inside_words_are_not_secrets(self):
        self.init()
        self.program("hackerone/acme")
        for text in (
            "helpdesk-web-widget-scheme-check",
            "A risk-assessment of the helpdesk-integration flow.",
            "desk_test_environment",
            "walkthroughs_overview",
            "mygithub_pat_rotation",
            "SLOVAKIAREGIONALOFFICES01",
            "foxoxb-testing",
        ):
            with self.subTest(text=text):
                self.zb_ok("program", "set", "acme", "notes=" + text)
        (self.root / "programs/hackerone/acme/NOTES.md").write_text(
            "See helpdesk-web-widget-scheme-check.\n", encoding="utf-8"
        )
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 0, out)

    def test_key_shaped_values_are_refused_at_token_boundaries(self):
        self.init()
        self.program("hackerone/acme")
        path = self.root / "programs/hackerone/acme/program.json"
        before = path.read_bytes()
        body = "a1B2c3D4" * 5
        for text in (
            "sk-" + body,
            "sk-proj-" + body,
            "sk_live_" + body,
            "sk_test_" + body,
            "key=sk-" + body,
            "STRIPE_KEY_sk_live_" + body,
            "url?k%3Dsk-" + body,
            "line one\\nsk-" + body,
            "\\u003dsk-" + body,
            "ghp_" + body,
            "github_pat_" + body,
            "AKIA" + "ABCD2345" * 2,
            "xoxb-" + body,
        ):
            with self.subTest(text=text[:12]):
                code, _out, err = self.run_zb("program", "set", "acme", "notes=" + text)
                self.assertEqual(code, 1)
                self.assertIn("secret-looking value", err)
                self.assertEqual(path.read_bytes(), before)


class SecretScanDepthTests(ZbTestCase):
    def test_deeply_nested_json_does_not_hit_the_recursion_limit(self):
        value = {}
        for _ in range(5000):
            value = {"nested": value}
        self.assertEqual(zb.scan_secrets(value), [])

    def test_secrets_within_the_depth_cap_are_still_found(self):
        value = {"password": "hunter2"}
        for _ in range(50):
            value = {"nested": value}
        hits = zb.scan_secrets(value)
        self.assertTrue(any("secret-looking key" in hit for hit in hits), hits)


class ScanExemptTests(ZbTestCase):
    BODY = json.dumps({"sessionId": "lab-run-1", "password": "NOT-A-REAL-PASSWORD"})

    def setUp(self):
        super().setUp()
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("finding", "new", "hackerone/acme/x", "--title", "X")
        self.directory = self.root / "findings/hackerone/acme/x"
        self.evidence = self.directory / ".scratch/evidence"
        self.evidence.mkdir(parents=True)

    def plant(self, name: str, text: str) -> None:
        (self.evidence / name).write_text(text, encoding="utf-8")

    def exemption(self, name: str, text: str, **overrides) -> dict:
        return {
            "path": f".scratch/evidence/{name}",
            "sha256": hashlib.sha256(text.encode("utf-8")).hexdigest(),
            "reason": "synthetic lab values",
            **overrides,
        }

    def exempt(self, *entries) -> None:
        self.zb_ok("finding", "set", "x", "scan_exempt=" + json.dumps(list(entries)))

    def test_matching_hash_silences_key_name_hits(self):
        self.plant("run.json", self.BODY)
        self.plant("run.jsonl", self.BODY + "\n")
        self.exempt(
            self.exemption("run.json", self.BODY), self.exemption("run.jsonl", self.BODY + "\n")
        )
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 0, out)
        self.assertNotIn("secret-looking", out)

    def test_exemption_covers_only_the_named_file(self):
        self.plant("run.json", self.BODY)
        self.plant("other.json", self.BODY)
        self.exempt(self.exemption("run.json", self.BODY))
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 1)
        self.assertIn("other.json: secret-looking key", out)
        self.assertNotIn("run.json: secret-looking key", out)

    def test_value_patterns_still_apply_to_an_exempt_file(self):
        jwt = ".".join(["eyJ" + "a1B2c3D4" * 2] * 2 + ["a1B2c3D4" * 2])
        for value in ("ghp_" + "a1B2c3D4" * 5, "-----BEGIN RSA " + "PRIVATE KEY-----", jwt):
            with self.subTest(value=value[:4]):
                text = json.dumps({"password": value})
                self.plant("run.json", text)
                self.exempt(self.exemption("run.json", text))
                code, out, _err = self.run_zb("doctor")
                self.assertEqual(code, 1)
                self.assertIn("secret-looking value at password", out)
                self.assertNotIn("secret-looking key", out)

    def test_changed_file_is_flagged_again_as_stale(self):
        self.plant("run.json", self.BODY)
        self.exempt(self.exemption("run.json", self.BODY))
        self.plant("run.json", self.BODY + "\n")
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 1)
        self.assertIn("run.json: secret-looking key", out)
        self.assertIn("run.json: stale scan_exempt", out)

    def test_malformed_exemptions_are_refused(self):
        good = self.exemption("run.json", self.BODY)
        path = self.directory / "finding.json"
        before = path.read_bytes()
        for label, value in (
            ("not a list", good),
            ("no reason", [{k: v for k, v in good.items() if k != "reason"}]),
            ("blank reason", [{**good, "reason": "  "}]),
            ("outside .scratch", [{**good, "path": "NOTES.md"}]),
            ("traversal", [{**good, "path": ".scratch/../finding.json"}]),
            ("absolute", [{**good, "path": "/.scratch/run.json"}]),
            ("bad hash", [{**good, "sha256": "abc"}]),
            ("unknown key", [{**good, "glob": "*"}]),
            ("repeated path", [good, good]),
        ):
            with self.subTest(label):
                code, _out, err = self.run_zb(
                    "finding", "set", "x", "scan_exempt=" + json.dumps(value)
                )
                self.assertEqual(code, 1)
                self.assertIn("scan_exempt", err)
                self.assertEqual(path.read_bytes(), before)

    def import_with_exemption(self, entry: dict):
        source = self.tmp / "run.json"
        source.write_text(self.BODY, encoding="utf-8")
        line = {
            "kind": "finding",
            "record": {
                "id": "y",
                "program": "hackerone/acme",
                "title": "Y",
                "state": "provisional",
                "scan_exempt": [entry],
            },
            "files": {".scratch/evidence/run.json": str(source)},
        }
        records = self.tmp / "records.jsonl"
        records.write_text(json.dumps(line) + "\n", encoding="utf-8")
        return self.run_zb("import", "records", str(records))

    def test_import_keeps_the_exemption_for_the_files_it_copies(self):
        code, _out, err = self.import_with_exemption(self.exemption("run.json", self.BODY))
        self.assertEqual(code, 0, err)
        self.assertNotIn("stale", err)
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 0, out)

    def test_import_warns_when_the_exemption_hash_is_stale(self):
        entry = self.exemption("run.json", self.BODY, sha256="0" * 64)
        code, _out, err = self.import_with_exemption(entry)
        self.assertEqual(code, 0, err)
        self.assertIn("WARN line 1: stale scan_exempt", err)


class UnparsedEvidenceTests(ZbTestCase):
    def setUp(self):
        super().setUp()
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("finding", "new", "hackerone/acme/x", "--title", "X")
        self.scratch = self.root / "findings/hackerone/acme/x/.scratch"

    def test_unparsed_evidence_is_a_warning(self):
        (self.scratch / "run.json").write_text("{}\nALL ASSERTIONS PASSED\n", encoding="utf-8")
        (self.scratch / "run.jsonl").write_text("{}\ndone\n", encoding="utf-8")
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 0, out)
        self.assertIn("WARN findings/hackerone/acme/x/.scratch/run.json: not valid JSON", out)
        self.assertIn("WARN findings/hackerone/acme/x/.scratch/run.jsonl: invalid JSONL line(s) 2;", out)

    def test_unparsed_evidence_is_still_scanned_for_values(self):
        for name in ("run.json", "run.jsonl"):
            (self.scratch / name).write_text("log ghp_" + "a1B2c3D4" * 5 + "\n", encoding="utf-8")
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 1)
        self.assertIn("ERROR findings/hackerone/acme/x/.scratch/run.json: secret-looking value", out)
        self.assertIn("ERROR findings/hackerone/acme/x/.scratch/run.jsonl:1: secret-looking value", out)

    def test_parsing_lines_of_a_broken_jsonl_keep_key_checks(self):
        (self.scratch / "run.jsonl").write_text(
            'starting\n{"password": "NOT-A-REAL-PASSWORD"}\ndone\n', encoding="utf-8"
        )
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 1)
        self.assertIn("run.jsonl:2: secret-looking key: password", out)
        self.assertEqual(out.count("run.jsonl: invalid JSONL line(s) 1, 3; scanned as text"), 1)

    def test_unparsed_json_outside_scratch_stays_an_error(self):
        (self.root / "programs/hackerone/acme/extra.json").write_text("{}\nx\n", encoding="utf-8")
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 1)
        self.assertIn("extra.json: invalid JSON", out)

    def test_import_warns_about_unparsed_evidence_and_copies_it(self):
        source = self.tmp / "run.json"
        source.write_text("{}\nALL ASSERTIONS PASSED\n", encoding="utf-8")
        line = {
            "kind": "finding",
            "record": {"id": "y", "program": "hackerone/acme", "title": "Y", "state": "provisional"},
            "files": {".scratch/run.json": str(source)},
        }
        records = self.tmp / "records.jsonl"
        records.write_text(json.dumps(line) + "\n", encoding="utf-8")
        code, _out, err = self.run_zb("import", "records", str(records))
        self.assertEqual(code, 0, err)
        self.assertIn("WARN line 1: .scratch/run.json: not valid JSON", err)
        self.assertTrue((self.root / "findings/hackerone/acme/y/.scratch/run.json").is_file())


class SecretMaskingTests(ZbTestCase):
    BODY = "a1B2c3D4" * 5
    KEY = "ghp_" + BODY

    def setUp(self):
        super().setUp()
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("finding", "new", "hackerone/acme/x", "--title", "X")

    def assert_masked(self, output: str) -> None:
        self.assertIn("ghp_... (44 chars)", output)
        self.assertNotIn(self.KEY[:5], output)
        self.assertNotIn(self.BODY[:5], output)

    def test_write_refusals_never_show_the_key(self):
        for args in (
            ("program", "set", "acme", "notes=" + self.KEY),
            ("finding", "set", "x", "state=" + self.KEY),
        ):
            with self.subTest(args=args[:2]):
                code, out, err = self.run_zb(*args)
                self.assertEqual(code, 1)
                self.assert_masked(out + err)

    def test_import_refusals_never_show_the_key(self):
        source = self.tmp / "notes.md"
        source.write_text(self.KEY + "\n", encoding="utf-8")
        line = {
            "kind": "program",
            "record": {"platform": "hackerone", "handle": "bravo", "state": self.KEY},
            "files": {"notes.md": str(source)},
        }
        records = self.tmp / "records.jsonl"
        records.write_text(json.dumps(line) + "\n", encoding="utf-8")
        for flags in ((), ("--json",)):
            with self.subTest(flags=flags):
                code, out, err = self.run_zb("import", "records", str(records), *flags)
                self.assertEqual(code, 1)
                self.assert_masked(out + err)

    def test_doctor_never_shows_the_key(self):
        directory = self.root / "findings/hackerone/acme/x"
        (directory / "NOTES.md").write_text(self.KEY + "\n", encoding="utf-8")
        (directory / ".scratch/run.json").write_text(
            json.dumps({self.KEY: {"v": self.KEY}}), encoding="utf-8"
        )
        for flags in ((), ("--json",)):
            with self.subTest(flags=flags):
                code, out, err = self.run_zb("doctor", *flags)
                self.assertEqual(code, 1)
                self.assert_masked(out + err)


class EchoedValueTests(ZbTestCase):
    LINE = "MIIEvQIBADANBgkq" * 4
    PEM = "-----BEGIN " + "PRIVATE KEY-----\n" + LINE + "\n-----END " + "PRIVATE KEY-----"

    def setUp(self):
        super().setUp()
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("finding", "new", "hackerone/acme/x", "--title", "X")

    def run_any(self, *args):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            try:
                code = zb.main(["--root", str(self.root), *args])
            except SystemExit as exc:
                code = exc.code
        return code, out.getvalue() + err.getvalue()

    def assert_body_hidden(self, output: str) -> None:
        self.assertNotIn(self.LINE[:5], output)

    def test_command_errors_never_show_the_pasted_body(self):
        pem, body = self.PEM, self.LINE + "\n" + self.LINE
        for value in (pem, body):
            for args in (
                ("finding", "set", "x", "state=" + value),
                ("program", "set", "acme", "state=" + value),
                ("program", "set", "acme", "scope=" + value),
                ("program", "set", "acme", value),
                ("finding", "show", value),
                ("program", "show", value),
                ("program", "show", "hackerone/" + value),
                ("hunt", "add", "lane", "--date", value),
                ("hunt", "add", value),
                ("status", "--since", value),
                ("config", "set", value + "=1"),
                ("ledger", "add", "--target", "acme/api", "--verdict", value),
                ("gate", "check", "acme", "--max-age-days", value),
                ("program", "list", "--state", "open", value),
                (value,),
                ("policy", "fetch", "acme", "--url", value),
            ):
                with self.subTest(args=args[:2], pem=value is pem):
                    code, output = self.run_any(*args)
                    self.assertNotEqual(code, 0)
                    self.assert_body_hidden(output)

    def test_import_errors_never_show_the_pasted_body(self):
        finding = {"id": "y", "program": "hackerone/acme", "title": "Y", "state": "provisional"}
        legacy = {"path": "old/y", "date_source": self.PEM}
        for label, entry in (
            ("kind", {"kind": self.PEM, "record": finding}),
            ("line key", {"kind": "finding", "record": finding, self.PEM: 1}),
            ("enum", {"kind": "finding", "record": {**finding, "state": self.PEM}}),
            ("legacy", {"kind": "finding", "record": {**finding, "legacy": legacy}}),
            ("program ref", {"kind": "finding", "record": {**finding, "program": self.PEM}}),
            ("hunt ref", {"kind": "finding", "record": {**finding, "hunt": self.PEM}}),
            ("id", {"kind": "finding", "record": {**finding, "id": self.PEM}}),
            ("destination", {"kind": "finding", "record": finding, "files": {self.PEM: "a"}}),
            ("source", {"kind": "finding", "record": finding, "files": {"NOTES.md": self.PEM}}),
        ):
            records = self.tmp / "records.jsonl"
            records.write_text(json.dumps(entry) + "\n", encoding="utf-8")
            for flags in ((), ("--json",)):
                with self.subTest(label, flags=flags):
                    code, output = self.run_any("import", "records", str(records), *flags)
                    self.assertEqual(code, 1)
                    self.assert_body_hidden(output)

    def test_import_conflicts_never_show_the_pasted_body(self):
        target = self.LINE + "\n" + self.LINE
        row = {"ts": "2025-01-01T00:00:00Z", "target": target, "verdict": "rejected", "ref": "r1"}
        records = self.tmp / "records.jsonl"
        records.write_text(json.dumps({"kind": "ledger", "record": row}) + "\n", encoding="utf-8")
        self.run_any("import", "records", str(records))
        changed = {"kind": "ledger", "record": {**row, "reason": "changed"}}
        records.write_text(json.dumps(changed) + "\n", encoding="utf-8")
        code, output = self.run_any("import", "records", str(records))
        self.assertEqual(code, 1)
        self.assertIn("differs", output)
        self.assert_body_hidden(output)

    def test_doctor_never_shows_a_pasted_body_from_a_file(self):
        record = json.loads((self.root / "findings/hackerone/acme/x/finding.json").read_text())
        self.write_json(
            self.root / "findings/hackerone/acme/x/finding.json",
            {**record, "state": self.PEM, "hunt": self.PEM},
        )
        self.write_json(
            self.root / "vendors/acme.json",
            {"id": "acme", "name": "Acme", "programs": [self.PEM]},
        )
        program = json.loads((self.root / "programs/hackerone/acme/program.json").read_text())
        self.write_json(
            self.root / "programs/hackerone/acme/program.json",
            {**program, "vendor": self.PEM, "policy": {"fetched_at": self.PEM}},
        )
        (self.root / "ledger.jsonl").write_text(
            json.dumps({"ts": "t", "target": "a", "verdict": self.PEM}) + "\n", encoding="utf-8"
        )
        (self.root / ".zubug").write_text(json.dumps({"role": self.PEM}), encoding="utf-8")
        code, output = self.run_any("doctor")
        self.assertEqual(code, 1)
        self.assertIn("bad enum", output)
        self.assert_body_hidden(output)


class _PolicyHandler(BaseHTTPRequestHandler):
    user_agents: ClassVar[list[str]] = []

    def do_GET(self):
        _PolicyHandler.user_agents.append(self.headers.get("User-Agent", ""))
        if self.path == "/policy":
            body = (
                b"<html><head><style>p{color:red}</style></head><body>"
                b"<h1>Acme Policy</h1><p>Only test accounts.</p>"
                b"<script>alert(1)</script></body></html>"
            )
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        else:
            self.send_error(404)

    def log_message(self, *args):
        pass


class PolicyFetchTests(ZbTestCase):
    def setUp(self):
        super().setUp()
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), _PolicyHandler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        self.proxy_env = {"no_proxy": "127.0.0.1", "NO_PROXY": "127.0.0.1"}

    def test_fetch_with_url_then_failure_keeps_snapshot(self):
        self.init()
        self.program("bugcrowd/acme")
        _PolicyHandler.user_agents.clear()
        self.zb_ok("policy", "fetch", "acme", "--url", f"{self.url}/policy", env=self.proxy_env)
        directory = self.root / "programs/bugcrowd/acme"
        text = (directory / "policy.md").read_text()
        self.assertIn(f"source: {self.url}/policy", text)
        self.assertIn("Acme Policy", text)
        self.assertIn("Only test accounts.", text)
        self.assertNotIn("<h1>", text)
        self.assertNotIn("alert(1)", text)
        self.assertNotIn("color:red", text)
        self.assertEqual(_PolicyHandler.user_agents, ["zb/1"])
        record = self.read_json(directory / "program.json")
        self.assertEqual(record["policy"]["source"], f"{self.url}/policy")
        body = text.split("---\n\n", 1)[1]
        policy_text = body.removesuffix("\n")
        self.assertEqual(
            record["policy"]["sha256"], hashlib.sha256(policy_text.encode()).hexdigest()
        )
        events = [json.loads(line) for line in (directory / "events.jsonl").read_text().splitlines()]
        self.assertEqual(events[-1]["event"], "policy_fetch")
        before = (directory / "policy.md").read_bytes()
        code, _out, _err = self.run_zb(
            "policy", "fetch", "acme", "--url", f"{self.url}/missing", env=self.proxy_env
        )
        self.assertEqual(code, 1)
        self.assertEqual((directory / "policy.md").read_bytes(), before)
        events = [json.loads(line) for line in (directory / "events.jsonl").read_text().splitlines()]
        self.assertEqual(events[-1]["event"], "policy_fetch_failed")


class ConfigTests(ZbTestCase):
    def test_show_defaults_and_set(self):
        self.init()
        config = json.loads(self.zb_ok("config", "show"))
        self.assertEqual(
            config, {"workspace": None, "payout_gate": None, "installed": None, "releases": []}
        )
        self.zb_ok("config", "set", "payout_gate=1000")
        config = self.read_json(self.root / "config.json")
        self.assertEqual(config["payout_gate"], "1000")
        code, _out, err = self.run_zb("config", "set", "workspace=" + str(self.tmp / "ws"))
        self.assertEqual(code, 1)
        self.assertIn("workspace move", err)
        code, _out, err = self.run_zb("config", "set", "installed=x")
        self.assertEqual(code, 1)
        self.assertIn("cannot set", err)


class InstallTests(ZbTestCase):
    def ws(self, name: str = "ws") -> Path:
        return self.tmp / name

    def test_first_install_creates_release_links_and_pointer(self):
        repo = self.make_repo()
        workspace = self.ws()
        out = self.zb_ok("install", str(workspace), "--repo", str(repo))
        config = self.read_json(self.root / "config.json")
        release_id = config["installed"]["release"]
        self.assertRegex(release_id, r"^\d{8}T\d{6}-[0-9a-f]+$")
        self.assertFalse(config["installed"]["dirty"])
        self.assertIn(release_id, out)
        current = self.root / "configs" / "current"
        release = self.root / "configs" / "releases" / release_id
        self.assertTrue(current.is_symlink())
        self.assertEqual(current.resolve(), release.resolve())
        self.assertEqual(config["workspace"], str(workspace.resolve()))
        self.assertEqual([item["release"] for item in config["releases"]], [release_id])
        rendered = (current / "AGENTS.md").read_text()
        self.assertIn(str(self.root.resolve()), rendered)
        self.assertIn(str((self.home / ".cache/zubug").resolve()), rendered)
        self.assertIn(str(workspace.resolve()), rendered)
        self.assertTrue((current / "bin" / "zb").is_file())
        self.assertTrue(os.access(current / "bin" / "zb", os.X_OK))
        self.assertIn("# fixture-marker", (current / "bin" / "zb").read_text())
        for link, target in (
            ("AGENTS.md", "AGENTS.md"),
            (".opencode/agents", "agents"),
            (".opencode/commands", "commands"),
            (".opencode/plugins", "plugins"),
            (".agents/skills", "skills"),
        ):
            path = workspace / link
            self.assertTrue(path.is_symlink(), link)
            self.assertEqual(path.resolve(), (current / target).resolve())
        self.assertEqual(
            json.loads((workspace / ".zubug").read_text()),
            {"role": "workspace", "store": str(self.root.resolve())},
        )
        self.assertTrue((self.home / ".local/bin/zb").is_symlink())
        for entry in [release, *release.rglob("*")]:
            self.assertEqual(entry.stat().st_mode & 0o222, 0, str(entry))

    def test_reexec_install_from_old_release_binary(self):
        store = zb.Store(self.root)
        new_zb = self.root / "configs/releases/r-new/bin/zb"
        old_zb = self.root / "configs/releases/r-old/bin/zb"
        for path in (new_zb, old_zb):
            path.parent.mkdir(parents=True)
            path.write_text("#!/bin/sh\n", encoding="utf-8")
        (self.root / "configs/current").symlink_to(
            self.root / "configs/releases/r-new", target_is_directory=True
        )
        with mock.patch.object(sys, "argv", [str(old_zb), "install"]), mock.patch(
            "os.execvpe"
        ) as execvpe:
            zb.maybe_reexec_install(store)
        execvpe.assert_called_once()
        called_path, called_argv, _env = execvpe.call_args.args
        self.assertEqual(called_path, str(self.root / "configs/current/bin/zb"))
        self.assertEqual(
            called_argv, [str(self.root / "configs/current/bin/zb"), "install"]
        )
        with mock.patch.dict(os.environ, {"ZUBUG_INSTALL_REEXEC": "1"}), mock.patch(
            "os.execvpe"
        ) as guarded:
            zb.maybe_reexec_install(store)
        guarded.assert_not_called()

    def test_first_install_dir_must_be_empty(self):
        repo = self.make_repo()
        workspace = self.ws()
        workspace.mkdir()
        (workspace / "keep.txt").write_text("x", encoding="utf-8")
        code, _out, err = self.run_zb("install", str(workspace), "--repo", str(repo))
        self.assertEqual(code, 1)
        self.assertIn("must be empty", err)
        self.assertTrue((workspace / "keep.txt").is_file())

    def test_refuses_to_replace_real_workspace_files(self):
        repo = self.make_repo()
        workspace = self.ws()
        self.zb_ok("install", str(workspace), "--repo", str(repo))
        link = workspace / "AGENTS.md"
        link.unlink()
        link.write_text("mine\n", encoding="utf-8")
        code, _out, err = self.run_zb("install", "--repo", str(repo))
        self.assertEqual(code, 1)
        self.assertIn("refusing to replace", err)
        self.assertEqual(link.read_text(), "mine\n")

    def test_refuses_workspace_that_overlaps_the_store(self):
        repo = self.make_repo()
        code, _out, err = self.run_zb("install", str(self.root), "--repo", str(repo))
        self.assertEqual(code, 1)
        self.assertIn("overlaps the store", err)
        self.assertFalse((self.root / ".zubug").exists())

    def test_pointer_to_unrelated_directory_is_refused(self):
        repo = self.make_repo()
        self.zb_ok("install", str(self.ws()), "--repo", str(repo))
        busy = self.tmp / "busy"
        busy.mkdir()
        (busy / "notes.txt").write_text("x", encoding="utf-8")
        config = self.read_json(self.root / "config.json")
        config["workspace"] = str(busy)
        (self.root / "config.json").write_text(json.dumps(config), encoding="utf-8")
        code, _out, err = self.run_zb("install", "--repo", str(repo))
        self.assertEqual(code, 1)
        self.assertIn("no workspace marker", err)
        self.assertFalse((busy / ".zubug").exists())
        self.assertFalse((busy / "AGENTS.md").exists())

    def test_install_repairs_broken_zb_link(self):
        repo = self.make_repo()
        link = self.home / ".local/bin/zb"
        link.parent.mkdir(parents=True)
        link.symlink_to(self.tmp / "missing")
        self.zb_ok("install", str(self.ws()), "--repo", str(repo))
        self.assertTrue(link.exists())
        self.assertEqual(
            link.resolve(), (self.root / "configs" / "current" / "bin" / "zb").resolve()
        )

    def test_install_leaves_foreign_zb_link(self):
        repo = self.make_repo()
        foreign = self.tmp / "other-zb"
        foreign.write_text("#!/bin/sh\n", encoding="utf-8")
        link = self.home / ".local/bin/zb"
        link.parent.mkdir(parents=True)
        link.symlink_to(foreign)
        self.zb_ok("install", str(self.ws()), "--repo", str(repo))
        self.assertEqual(link.resolve(), foreign.resolve())

    def test_doctor_catches_writable_release(self):
        repo = self.make_repo()
        self.zb_ok("install", str(self.ws()), "--repo", str(repo))
        release = self.read_json(self.root / "config.json")["installed"]["release"]
        os.chmod(self.root / "configs" / "releases" / release / "AGENTS.md", 0o644)
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 1)
        self.assertIn("release is writable", out)

    def test_dirty_repo_is_refused_unless_allowed(self):
        repo = self.make_repo()
        (repo / "configs" / "AGENTS.md").write_text("dirty\n", encoding="utf-8")
        code, _out, err = self.run_zb("install", str(self.ws()), "--repo", str(repo))
        self.assertEqual(code, 1)
        self.assertIn("uncommitted", err)
        self.assertFalse((self.root / "configs").exists())
        out = self.zb_ok("install", str(self.ws()), "--repo", str(repo), "--allow-dirty")
        config = self.read_json(self.root / "config.json")
        self.assertTrue(config["installed"]["dirty"])
        self.assertTrue(config["installed"]["release"].endswith("-dirty"))
        self.assertIn("-dirty", out)

    def test_reinstall_reuses_pointer_and_swaps_current(self):
        repo = self.make_repo()
        workspace = self.ws()
        self.zb_ok("install", str(workspace), "--repo", str(repo))
        first = self.read_json(self.root / "config.json")["installed"]["release"]
        self.commit_config_change(repo)
        self.zb_ok("install", "--repo", str(repo))
        config = self.read_json(self.root / "config.json")
        second = config["installed"]["release"]
        self.assertNotEqual(first, second)
        self.assertEqual(config["workspace"], str(workspace.resolve()))
        self.assertEqual([item["release"] for item in config["releases"]], [first, second])
        current = self.root / "configs" / "current"
        self.assertEqual(
            current.resolve(), (self.root / "configs" / "releases" / second).resolve()
        )
        self.assertEqual((workspace / "AGENTS.md").resolve(), (current / "AGENTS.md").resolve())

    def test_install_with_different_dir_is_refused(self):
        repo = self.make_repo()
        self.zb_ok("install", str(self.ws("one")), "--repo", str(repo))
        other = self.ws("two")
        other.mkdir()
        code, _out, err = self.run_zb("install", str(other), "--repo", str(repo))
        self.assertEqual(code, 1)
        self.assertIn("workspace move", err)

    def test_first_install_requires_directory(self):
        repo = self.make_repo()
        code, _out, err = self.run_zb("install", "--repo", str(repo))
        self.assertEqual(code, 1)
        self.assertIn("needs a workspace", err)

    def test_rollback_repoints_current(self):
        repo = self.make_repo()
        workspace = self.ws()
        self.zb_ok("install", str(workspace), "--repo", str(repo))
        first = self.read_json(self.root / "config.json")["installed"]["release"]
        self.commit_config_change(repo)
        self.zb_ok("install", "--repo", str(repo))
        out = self.zb_ok("install", "--rollback")
        self.assertIn(first, out)
        config = self.read_json(self.root / "config.json")
        self.assertEqual(config["installed"]["release"], first)
        current = self.root / "configs" / "current"
        self.assertEqual(
            current.resolve(), (self.root / "configs" / "releases" / first).resolve()
        )
        plugins_link = workspace / ".opencode" / "plugins"
        self.assertTrue(plugins_link.is_symlink())
        self.assertTrue(plugins_link.exists())
        self.assertEqual(plugins_link.resolve(), (current / "plugins").resolve())
        code, _out, err = self.run_zb("install", "--rollback")
        self.assertEqual(code, 1)
        self.assertIn("no release before", err)

    def test_rollback_across_plugins_boundary_removes_link(self):
        repo = self.make_repo()
        workspace = self.ws()
        plugins_dir = repo / "configs" / "plugins"
        (plugins_dir / "discord-notify.ts").unlink()
        plugins_dir.rmdir()
        run_git(repo, "add", "-A")
        run_git(
            repo,
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "drop plugins",
        )
        self.zb_ok("install", str(workspace), "--repo", str(repo))
        plugins_dir.mkdir()
        (plugins_dir / "discord-notify.ts").write_text("plugin\n", encoding="utf-8")
        self.zb_ok("install", "--repo", str(repo), "--allow-dirty")
        plugins_link = workspace / ".opencode" / "plugins"
        self.assertTrue(plugins_link.is_symlink())
        self.assertTrue(plugins_link.exists())
        self.zb_ok("install", "--rollback")
        self.assertFalse(plugins_link.is_symlink())
        self.assertFalse(os.path.lexists(plugins_link))
        out = self.zb_ok("workspace", "check", "--repo", str(repo))
        self.assertIn("0 errors", out)

class WorkspaceTests(ZbTestCase):
    def setUp(self):
        super().setUp()
        self.repo = self.make_repo()
        self.workspace = self.tmp / "ws"
        self.zb_ok("install", str(self.workspace), "--repo", str(self.repo))

    def test_show_and_check(self):
        out = self.zb_ok("workspace", "show")
        self.assertIn(str(self.workspace.resolve()), out)
        out = self.zb_ok("workspace", "check", "--repo", str(self.repo))
        self.assertIn("0 errors", out)

    def test_check_catches_broken_link(self):
        agents = self.workspace / ".opencode" / "agents"
        agents.unlink()
        agents.symlink_to(self.tmp / "missing")
        code, out, _err = self.run_zb("workspace", "check", "--repo", str(self.repo))
        self.assertEqual(code, 1)
        self.assertIn("broken symlink", out)

    def test_check_catches_missing_plugins_link_and_reinstall_restores_it(self):
        plugins = self.workspace / ".opencode" / "plugins"
        plugins.unlink()
        code, out, _err = self.run_zb("workspace", "check", "--repo", str(self.repo))
        self.assertEqual(code, 1)
        self.assertIn("plugins: missing or not a symlink", out)
        (self.repo / "configs" / "plugins" / "discord-notify.ts").write_text(
            "plugin v2\n", encoding="utf-8"
        )
        self.zb_ok("install", "--repo", str(self.repo), "--allow-dirty")
        self.assertTrue(plugins.is_symlink())
        current = self.root / "configs" / "current"
        self.assertEqual(plugins.resolve(), (current / "plugins").resolve())
        self.zb_ok("workspace", "check", "--repo", str(self.repo))

    def test_move_relinks_and_updates_pointer(self):
        old = self.workspace
        target = self.tmp / "moved"
        out = self.zb_ok("workspace", "move", str(target))
        self.assertIn(str(old.resolve()), out)
        config = self.read_json(self.root / "config.json")
        self.assertEqual(config["workspace"], str(target.resolve()))
        self.assertTrue((target / "AGENTS.md").is_symlink())
        self.assertTrue((old / "AGENTS.md").is_symlink())
        self.zb_ok("workspace", "check", "--repo", str(self.repo))

    def test_move_rerenders_workspace_placeholder(self):
        old = self.workspace.resolve()
        target = self.tmp / "moved"
        self.zb_ok("workspace", "move", str(target))
        rendered = (self.root / "configs" / "current" / "AGENTS.md").read_text()
        self.assertIn(str(target.resolve()), rendered)
        self.assertNotIn(str(old), rendered)

    def test_rollback_after_move_keeps_workspace_check_green(self):
        repo = self.repo
        (repo / "configs" / "AGENTS.md").write_text(
            "data={{ZUBUG_DATA}} cache={{ZUBUG_CACHE}} ws={{ZUBUG_WORKSPACE}}\nsecond\n",
            encoding="utf-8",
        )
        self.zb_ok("install", "--repo", str(repo), "--allow-dirty")
        moved = self.tmp / "ws2"
        self.zb_ok("workspace", "move", str(moved))
        self.zb_ok("install", "--rollback")
        out = self.zb_ok("workspace", "check", "--repo", str(repo))
        self.assertIn("0 errors", out)

    def test_check_rejects_missing_repo(self):
        code, _out, err = self.run_zb("workspace", "check", "--repo", str(self.tmp / "nope"))
        self.assertEqual(code, 1)
        self.assertIn("no repo", err)

    def test_move_refuses_non_empty_dir(self):
        target = self.tmp / "busy"
        target.mkdir()
        (target / "file.txt").write_text("x", encoding="utf-8")
        code, _out, err = self.run_zb("workspace", "move", str(target))
        self.assertEqual(code, 1)
        self.assertIn("must be empty", err)


class StatusTests(ZbTestCase):
    def test_status_lists_hunts_findings_and_attention(self):
        self.init()
        self.program("hackerone/acme", state="open")
        self.zb_ok("hunt", "add", "lane1", "--program", "acme", "--batch", "batch-a")
        self.zb_ok("hunt", "add", "lane2", "--program", "acme", "--state", "blocked")
        self.zb_ok("finding", "new", "hackerone/acme/x", "--title", "X", "--state", "submitted")
        self.zb_ok("finding", "set", "x", "submitted=2026-01-02T00:00:00Z")
        out = self.zb_ok("status", "--since", "2026-01-01")
        self.assertIn("hunts: 1 open, 1 blocked", out)
        self.assertIn("submitted: 1", out)
        self.assertIn("hackerone/acme: no gate check", out)
        payload = json.loads(self.zb_ok("status", "--since", "2026-01-01", "--json"))
        self.assertEqual([hunt["id"] for hunt in payload["hunts"]["open"]], ["lane1"])
        self.assertEqual(payload["findings"]["by_state"], {"submitted": 1})
        self.assertEqual(len(payload["submitted"]), 1)
        self.assertEqual(payload["programs_needing_attention"][0]["program"], "hackerone/acme")
        self.zb_ok("config", "set", "payout_gate=1000")
        self.assertEqual(json.loads(self.zb_ok("status", "--json"))["payout_gate"], "1000")
        listed = json.loads(self.zb_ok("hunt", "list", "--batch", "batch-a", "--json"))
        self.assertEqual([hunt["id"] for hunt in listed], ["lane1"])

    def test_hunt_refs_resolve_by_slug_and_reject_ambiguity(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("hunt", "add", "lane", "--program", "acme", "--date", "2026-01-01")
        self.assertEqual(json.loads(self.zb_ok("hunt", "show", "lane"))["id"], "lane")
        self.assertEqual(json.loads(self.zb_ok("hunt", "show", "2026-01-01-lane"))["id"], "lane")
        self.zb_ok("hunt", "add", "lane", "--program", "acme", "--date", "2026-02-01")
        code, _out, err = self.run_zb("hunt", "show", "lane")
        self.assertEqual(code, 1)
        self.assertIn("ambiguous", err)


class IneligibleTests(ZbTestCase):
    def test_set_requires_reason_and_records_ruled_out(self):
        self.init()
        self.program("hackerone/acme", state="open")
        path = self.root / "programs/hackerone/acme/program.json"
        code, _out, err = self.run_zb("program", "set", "acme", "state=ineligible")
        self.assertEqual(code, 1)
        self.assertIn("requires --reason", err)
        self.assertEqual(self.read_json(path)["state"], "open")
        self.zb_ok("program", "set", "acme", "state=ineligible", "--reason", "team rejects all")
        self.assertEqual(self.read_json(path)["state"], "ineligible")
        events = [
            json.loads(line) for line in (path.parent / "events.jsonl").read_text().splitlines()
        ]
        self.assertEqual(events[-1]["event"], "ruled_out")
        self.assertEqual(events[-1]["data"]["reason"], "team rejects all")
        listed = json.loads(self.zb_ok("program", "list", "--state", "ineligible", "--json"))
        self.assertEqual([row["handle"] for row in listed], ["acme"])

    def test_reason_without_ineligible_is_refused(self):
        self.init()
        self.program("hackerone/acme")
        code, _out, err = self.run_zb("program", "set", "acme", "state=open", "--reason", "x")
        self.assertEqual(code, 1)
        self.assertIn("only valid with state=ineligible", err)

    def test_gate_returns_ruled_out_with_reason(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("program", "set", "acme", "state=ineligible", "--reason", "no public program")
        code, out, err = self.run_zb("gate", "check", "acme", "--json")
        self.assertEqual(code, 3, err)
        payload = json.loads(out)
        self.assertEqual(payload["result"], "RULED_OUT")
        self.assertEqual(payload["reason"], "no public program")
        record = self.read_json(self.root / "programs/hackerone/acme/program.json")
        self.assertEqual(record["gate"]["state"], "ruled_out")
        code, out, _err = self.run_zb("gate", "check", "acme")
        self.assertEqual(code, 3)
        self.assertIn("RULED_OUT", out)
        self.assertIn("no public program", out)

    def test_ruled_out_gate_record_stores_asset(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("program", "set", "acme", "state=ineligible", "--reason", "no public program")
        code, out, err = self.run_zb("gate", "check", "acme", "--asset", "org-alpha/sub-repo", "--json")
        self.assertEqual(code, 3, err)
        record = self.read_json(self.root / "programs/hackerone/acme/program.json")
        self.assertEqual(record["gate"]["state"], "ruled_out")
        self.assertEqual(record["gate"]["asset"], "org-alpha/sub-repo")

    def test_status_counts_ineligible_without_attention(self):
        self.init()
        self.program("hackerone/acme", state="ineligible")
        self.program("hackerone/bravo", state="open")
        out = self.zb_ok("status")
        self.assertIn("ineligible programs: 1", out)
        self.assertNotIn("hackerone/acme:", out)
        self.assertIn("hackerone/bravo: no gate check", out)
        payload = json.loads(self.zb_ok("status", "--json"))
        self.assertEqual(payload["ineligible_programs"], 1)
        self.assertEqual(
            [item["program"] for item in payload["programs_needing_attention"]],
            ["hackerone/bravo"],
        )


class LegacyTests(ZbTestCase):
    def legacy(self, **overrides):
        value = {
            "path": "old/acme",
            "state": "open",
            "date_source": "mtime",
            "batch": None,
            "notes": "old notes",
        }
        value.update(overrides)
        return json.dumps(value)

    def test_program_legacy_good_and_bad(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("program", "set", "acme", "legacy=" + self.legacy())
        record = self.read_json(self.root / "programs/hackerone/acme/program.json")
        self.assertEqual(record["legacy"]["date_source"], "mtime")
        cases = [
            (self.legacy(bogus=1), "unknown legacy key"),
            (self.legacy(date_source="guess"), "bad legacy.date_source"),
            (json.dumps({"state": None}), "legacy.path"),
            (json.dumps({"path": "p", "notes": 3}), "legacy.notes"),
            (json.dumps([]), "must be an object"),
        ]
        for value, needle in cases:
            with self.subTest(needle=needle):
                code, _out, err = self.run_zb("program", "set", "acme", "legacy=" + value)
                self.assertEqual(code, 1)
                self.assertIn(needle, err)

    def test_hunt_and_finding_legacy(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("hunt", "add", "lane1", "--program", "acme")
        self.zb_ok("hunt", "set", "lane1", "legacy=" + self.legacy(state="closed-positive"))
        hunt = next((self.root / "hunts").iterdir()) / "hunt.json"
        self.assertEqual(self.read_json(hunt)["legacy"]["state"], "closed-positive")
        self.zb_ok("finding", "new", "hackerone/acme/x", "--title", "X")
        self.zb_ok("finding", "set", "x", "legacy=" + self.legacy(path="old/x"))
        finding = self.root / "findings/hackerone/acme/x/finding.json"
        self.assertEqual(self.read_json(finding)["legacy"]["path"], "old/x")
        code, _out, err = self.run_zb("finding", "set", "x", "legacy=" + self.legacy(wave=1))
        self.assertEqual(code, 1)
        self.assertIn("unknown legacy key", err)

    def test_hunt_started_and_closed_accept_date_datetime_and_null(self):
        self.init()
        self.program("hackerone/acme")
        self.zb_ok("hunt", "add", "lane1", "--program", "acme")
        for started, closed in (
            ("2026-01-02", "2026-01-03"),
            ("2026-01-02T03:04:05Z", "2026-01-03T04:05:06+00:00"),
            ("null", "null"),
        ):
            with self.subTest(started=started, closed=closed):
                self.zb_ok("hunt", "set", "lane1", f"started={started}", f"closed={closed}")
        for bad in ("nope", "2026-13-40", "2026-01-02T25:00:00Z"):
            with self.subTest(bad=bad):
                code, _out, err = self.run_zb("hunt", "set", "lane1", f"started={bad}")
                self.assertEqual(code, 1)
                self.assertIn("ISO date, datetime or null", err)


class ImportRecordsTests(ZbTestCase):
    def make_src(self) -> Path:
        src = self.tmp / "src"
        (src / "acme").mkdir(parents=True)
        (src / "acme" / "policy.md").write_text("# Acme policy\n", encoding="utf-8")
        (src / "acme" / "FORM.md").write_text("form text\n", encoding="utf-8")
        (src / "acme" / "NOTES.md").write_text("# Notes\n", encoding="utf-8")
        (src / "acme" / "poc.txt").write_text("poc output\n", encoding="utf-8")
        (src / "acme" / "old-report.md").write_text("old report\n", encoding="utf-8")
        return src

    def legacy(self, path: str, state: str | None = None) -> dict:
        return {
            "path": path,
            "state": state,
            "date_source": "written",
            "batch": None,
            "notes": None,
        }

    def entries(self) -> list[dict]:
        return [
            {"kind": "platform", "record": {"id": "hackerone", "name": "HackerOne"}},
            {
                "kind": "vendor",
                "record": {
                    "id": "acme",
                    "name": "Acme",
                    "domains": ["acme.com"],
                    "programs": ["hackerone/acme"],
                },
            },
            {
                "kind": "program",
                "record": {
                    "platform": "hackerone",
                    "handle": "acme",
                    "name": "Acme",
                    "vendor": "acme",
                    "state": "open",
                    "legacy": self.legacy("h1/acme", "open"),
                },
                "events": [{"ts": "2025-01-01T00:00:00Z", "event": "import"}],
                "files": {"policy.md": "acme/policy.md"},
            },
            {
                "kind": "hunt",
                "record": {
                    "id": "lane1",
                    "date": "2025-01-02",
                    "program": "hackerone/acme",
                    "state": "closed-positive",
                    "started": "2025-01-02",
                    "closed": "2025-01-03T10:00:00Z",
                    "legacy": self.legacy("h1/acme/hunts/lane1", "closed-positive"),
                },
            },
            {
                "kind": "finding",
                "record": {
                    "id": "cache-poison",
                    "program": "hackerone/acme",
                    "title": "Cache poisoning",
                    "state": "verified",
                    "hunt": "lane1",
                    "legacy": self.legacy("h1/acme/findings/cache-poison", "verified"),
                },
                "files": {
                    "FORM.md": "acme/FORM.md",
                    "NOTES.md": "acme/NOTES.md",
                    ".scratch/poc.txt": "acme/poc.txt",
                },
            },
            {
                "kind": "ledger",
                "record": {
                    "ts": "2025-01-04T00:00:00Z",
                    "target": "acme/api",
                    "verdict": "finding",
                    "fingerprint": "TGT|COMP",
                    "ref": "hackerone/acme/cache-poison",
                },
            },
            {"kind": "archive", "files": {"old/report.md": "acme/old-report.md"}},
        ]

    def write_lines(self, entries: list[dict], name: str = "records.jsonl") -> Path:
        path = self.tmp / name
        path.write_text(
            "\n".join(json.dumps(entry) for entry in entries) + "\n", encoding="utf-8"
        )
        return path

    def import_records(self, entries, *args, **kwargs):
        path = self.write_lines(entries)
        return self.run_zb("import", "records", str(path), *args, **kwargs)

    def test_import_cross_program_hunt_drops_stamped_asset(self):
        self.init()
        entries = [
            {"kind": "platform", "record": {"id": "hackerone", "name": "HackerOne"}},
            {
                "kind": "program",
                "record": {"platform": "hackerone", "handle": "org-alpha", "state": "open"},
            },
            {
                "kind": "program",
                "record": {"platform": "hackerone", "handle": "org-beta", "state": "open"},
            },
            {
                "kind": "hunt",
                "record": {
                    "id": "lane1",
                    "date": "2025-01-02",
                    "program": "hackerone/org-beta",
                    "asset": "org-beta/sub-repo",
                    "state": "open",
                },
            },
            {
                "kind": "finding",
                "record": {
                    "id": "x",
                    "program": "hackerone/org-alpha",
                    "title": "X",
                    "state": "provisional",
                    "hunt": "lane1",
                    "asset": "org-beta/sub-repo",
                },
            },
        ]
        code, out, err = self.import_records(entries, "--json")
        self.assertEqual(code, 0, err)
        payload = json.loads(out)
        self.assertTrue(
            any("asset dropped" in w for w in payload.get("warnings", [])), payload
        )
        finding = self.read_json(self.root / "findings/hackerone/org-alpha/x/finding.json")
        self.assertIsNone(finding["asset"])

    def test_happy_path_every_kind_with_files(self):
        self.init()
        src = self.make_src()
        code, out, err = self.import_records(self.entries(), "--src-root", str(src))
        self.assertEqual(code, 0, err)
        self.assertIn("program: 1 created", out)
        self.assertIn("files: 5 copied", out)
        self.assertIn("events: 1 appended", out)
        self.assertTrue((self.root / "platforms/hackerone.json").is_file())
        self.assertTrue((self.root / "vendors/acme.json").is_file())
        program_dir = self.root / "programs/hackerone/acme"
        self.assertTrue((program_dir / "policy.md").is_file())
        events = (program_dir / "events.jsonl").read_text().splitlines()
        self.assertEqual([json.loads(line)["event"] for line in events], ["import"])
        hunt = self.read_json(self.root / "hunts/2025-01-02-lane1/hunt.json")
        self.assertEqual(hunt["findings"], ["hackerone/acme/cache-poison"])
        finding_dir = self.root / "findings/hackerone/acme/cache-poison"
        finding = self.read_json(finding_dir / "finding.json")
        self.assertEqual(finding["hunt"], "2025-01-02-lane1")
        self.assertEqual((finding_dir / "FORM.md").read_text(), "form text\n")
        self.assertEqual((finding_dir / ".scratch" / "poc.txt").read_text(), "poc output\n")
        self.assertEqual(
            (finding_dir / "FORM.md").stat().st_mtime_ns,
            (src / "acme" / "FORM.md").stat().st_mtime_ns,
        )
        self.assertEqual((self.root / "archive/old/report.md").read_text(), "old report\n")
        self.assertEqual(len((self.root / "ledger.jsonl").read_text().splitlines()), 1)
        code, out, _err = self.run_zb("doctor")
        self.assertEqual(code, 0, out)
        self.assertIn("doctor: 0 errors", out)

    def test_rerun_is_unchanged(self):
        self.init()
        src = self.make_src()
        self.import_records(self.entries(), "--src-root", str(src))
        before = tree_snapshot(self.root)
        code, out, err = self.import_records(self.entries(), "--src-root", str(src))
        self.assertEqual(code, 0, err)
        self.assertIn("0 created", out)
        self.assertIn("files: 0 copied", out)
        self.assertIn("events: 0 appended, 1 unchanged", out)
        self.assertEqual(tree_snapshot(self.root), before)

    def test_dry_run_writes_nothing(self):
        self.init()
        src = self.make_src()
        before = tree_snapshot(self.root)
        code, out, err = self.import_records(self.entries(), "--src-root", str(src), "--dry-run")
        self.assertEqual(code, 0, err)
        self.assertIn("program: 1 created", out)
        self.assertIn("dry run: nothing written", out)
        self.assertEqual(tree_snapshot(self.root), before)

    def test_invalid_lines_abort_with_all_errors_and_no_writes(self):
        self.init()
        before = tree_snapshot(self.root)
        entries = [
            {"kind": "platform", "record": {"id": "hackerone", "name": "HackerOne"}},
            {"kind": "program", "record": {"platform": "hackerone", "handle": "acme"}},
            {"kind": "hunt", "record": {"id": "lane1", "date": "2025-01-02", "state": "bogus"}},
            {"kind": "nope", "record": {}},
        ]
        code, _out, err = self.import_records(entries)
        self.assertEqual(code, 1)
        self.assertIn("line 2: program: missing required key 'state'", err)
        self.assertIn("line 3: hunt: bad enum for state", err)
        self.assertIn("line 4: invalid kind", err)
        self.assertIn("nothing written", err)
        self.assertEqual(tree_snapshot(self.root), before)

    def test_conflict_then_update(self):
        self.init()
        src = self.make_src()
        self.import_records(self.entries(), "--src-root", str(src))
        self.zb_ok("program", "set", "acme", "name=Changed")
        code, out, err = self.import_records(self.entries(), "--src-root", str(src))
        self.assertEqual(code, 1)
        self.assertIn("1 conflict", out)
        self.assertIn("differs from the store", err)
        self.assertIn("use --update", err)
        program = self.root / "programs/hackerone/acme/program.json"
        self.assertEqual(self.read_json(program)["name"], "Changed")
        code, out, err = self.import_records(self.entries(), "--src-root", str(src), "--update")
        self.assertEqual(code, 0, err)
        self.assertIn("program: 0 created, 1 updated", out)
        self.assertEqual(self.read_json(program)["name"], "Acme")

    def test_file_conflict_then_update(self):
        self.init()
        src = self.make_src()
        self.import_records(self.entries(), "--src-root", str(src))
        form = self.root / "findings/hackerone/acme/cache-poison/FORM.md"
        form.write_text("edited\n", encoding="utf-8")
        code, _out, err = self.import_records(self.entries(), "--src-root", str(src))
        self.assertEqual(code, 1)
        self.assertIn("file", err)
        self.assertEqual(form.read_text(), "edited\n")
        code, out, err = self.import_records(self.entries(), "--src-root", str(src), "--update")
        self.assertEqual(code, 0, err)
        self.assertIn("files: 1 copied", out)
        self.assertEqual(form.read_text(), "form text\n")

    def test_forward_ref_within_file(self):
        self.init()
        program = {
            "kind": "program",
            "record": {"platform": "hackerone", "handle": "acme", "state": "open"},
        }
        hunt = {
            "kind": "hunt",
            "record": {"id": "lane1", "date": "2025-01-02", "program": "acme", "state": "open"},
        }
        code, _out, err = self.import_records([hunt, program])
        self.assertEqual(code, 1)
        self.assertIn("line 1: hunt.program not found", err)
        code, _out, err = self.import_records([program, hunt])
        self.assertEqual(code, 0, err)
        self.assertTrue((self.root / "hunts/2025-01-02-lane1/hunt.json").is_file())

    def test_path_escape_absolute_dest_and_bad_dest_are_refused(self):
        self.init()
        src = self.make_src()
        base = {
            "kind": "program",
            "record": {"platform": "hackerone", "handle": "acme", "state": "open"},
        }
        for dest in ("../escape.md", "/etc/passwd", "FORM.md"):
            with self.subTest(dest=dest):
                self.setUp()
                self.init()
                code, _out, err = self.import_records(
                    [{**base, "files": {dest: "acme/policy.md"}}], "--src-root", str(src)
                )
                self.assertEqual(code, 1)
                self.assertIn("line 1", err)
        code, _out, err = self.import_records(
            [{**base, "files": {"policy.md": "../../outside.md"}}], "--src-root", str(src)
        )
        self.assertEqual(code, 1)
        self.assertIn("source", err)

    def test_symlink_source_is_refused(self):
        self.init()
        src = self.make_src()
        link = src / "acme" / "link.md"
        link.symlink_to(src / "acme" / "policy.md")
        entries = [
            {
                "kind": "program",
                "record": {"platform": "hackerone", "handle": "acme", "state": "open"},
                "files": {"policy.md": "acme/link.md"},
            }
        ]
        code, _out, err = self.import_records(entries, "--src-root", str(src))
        self.assertEqual(code, 1)
        self.assertIn("symlink source", err)

    def test_oversize_binary_and_secret_sources_are_refused(self):
        self.init()
        src = self.make_src()
        (src / "acme" / "big.md").write_text("a" * (2 * 1024 * 1024 + 1), encoding="utf-8")
        (src / "acme" / "binary.bin").write_bytes(b"text\0more")
        (src / "acme" / "latin1.bin").write_bytes(b"\xff\xfe\x00")
        (src / "acme" / "secret.md").write_text("token: ghp_" + "a" * 36 + "\n", encoding="utf-8")
        entries = [
            {
                "kind": "program",
                "record": {"platform": "hackerone", "handle": "acme", "state": "open"},
                "files": {"policy.md": "acme/policy.md"},
            }
        ]
        for source, needle in (
            ("acme/big.md", "larger than 2 MB"),
            ("acme/binary.bin", "binary source"),
            ("acme/latin1.bin", "binary source"),
            ("acme/secret.md", "secret-looking value"),
        ):
            with self.subTest(source=source):
                code, _out, err = self.import_records(
                    [{**entries[0], "files": {"policy.md": source}}], "--src-root", str(src)
                )
                self.assertEqual(code, 1)
                self.assertIn(needle, err)
                self.assertFalse((self.root / "programs/hackerone/acme/policy.md").exists())

    def test_ledger_dedup_on_fingerprint_and_ref(self):
        self.init()
        row = {
            "ts": "2025-01-04T00:00:00Z",
            "target": "acme/api",
            "verdict": "finding",
            "fingerprint": "TGT|COMP",
            "ref": "hackerone/acme/x",
        }
        self.import_records([{"kind": "ledger", "record": row}])
        self.assertEqual(len((self.root / "ledger.jsonl").read_text().splitlines()), 1)
        out = self.zb_ok("import", "records", str(self.write_lines([{"kind": "ledger", "record": row}])))
        self.assertIn("ledger: 0 created, 0 updated, 1 unchanged", out)
        changed = {**row, "verdict": "duplicate"}
        code, _out, err = self.import_records([{"kind": "ledger", "record": changed}])
        self.assertEqual(code, 1)
        self.assertIn("ledger row", err)
        code, out, err = self.import_records([{"kind": "ledger", "record": changed}], "--update")
        self.assertEqual(code, 0, err)
        self.assertEqual(len((self.root / "ledger.jsonl").read_text().splitlines()), 2)
        out = self.zb_ok(
            "import", "records", str(self.write_lines([{"kind": "ledger", "record": changed}]))
        )
        self.assertIn("ledger: 0 created, 0 updated, 1 unchanged", out)

    def test_program_events_are_deduped(self):
        self.init()
        entry = {
            "kind": "program",
            "record": {"platform": "hackerone", "handle": "acme", "state": "open"},
            "events": [{"ts": "2025-01-01T00:00:00Z", "event": "import"}],
        }
        self.import_records([entry])
        out = self.zb_ok("import", "records", str(self.write_lines([entry])))
        self.assertIn("events: 0 appended, 1 unchanged", out)
        events = (self.root / "programs/hackerone/acme/events.jsonl").read_text().splitlines()
        self.assertEqual(len(events), 1)

    def test_json_summary(self):
        self.init()
        src = self.make_src()
        path = self.write_lines(self.entries())
        out = self.zb_ok("import", "records", str(path), "--src-root", str(src), "--json")
        payload = json.loads(out)
        self.assertFalse(payload["dry_run"])
        self.assertEqual(payload["kinds"]["program"]["created"], 1)
        self.assertEqual(payload["files"]["copied"], 5)
        self.assertEqual(payload["conflicts"], [])

    def test_absolute_source_path_and_missing_src_root(self):
        self.init()
        src = self.make_src()
        program = {
            "kind": "program",
            "record": {"platform": "hackerone", "handle": "acme", "state": "open"},
            "files": {"policy.md": str(src / "acme/policy.md")},
        }
        code, _out, err = self.import_records([program])
        self.assertEqual(code, 0, err)
        self.assertTrue((self.root / "programs/hackerone/acme/policy.md").is_file())
        self.setUp()
        self.init()
        program["files"] = {"policy.md": "acme/policy.md"}
        code, _out, err = self.import_records([program])
        self.assertEqual(code, 1)
        self.assertIn("needs --src-root", err)

    def test_bad_line_shape(self):
        self.init()
        entries = [
            {"kind": "archive", "record": {"id": "x"}},
            {"kind": "platform", "record": {"id": "hackerone", "name": "H1"}, "bogus": 1},
            {"kind": "platform", "record": {"id": "hackerone", "name": "H1"}, "events": []},
        ]
        code, _out, err = self.import_records(entries)
        self.assertEqual(code, 1)
        self.assertIn("archive entries take no record", err)
        self.assertIn("unknown key(s): bogus", err)
        self.assertIn("events are only allowed on program entries", err)


if __name__ == "__main__":
    unittest.main()