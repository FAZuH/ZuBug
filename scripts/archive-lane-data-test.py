#!/usr/bin/env python3
"""Tests for archive-lane-data.py on throwaway stores.

Run with:
    python3 scripts/archive-lane-data-test.py
"""

import hashlib
import importlib.util
import json
import os
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).with_name("archive-lane-data.py")
spec = importlib.util.spec_from_file_location("archive_lane_data", SCRIPT)
tool = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tool)

SCHEMA = """
CREATE TABLE agent_presence (agent TEXT PRIMARY KEY, data TEXT NOT NULL);
CREATE TABLE agent_events (seq INTEGER PRIMARY KEY AUTOINCREMENT, agent TEXT NOT NULL,
  kind TEXT NOT NULL, dedupe_key TEXT, payload TEXT NOT NULL, created_at TEXT NOT NULL, acked_at TEXT);
CREATE TABLE agent_control_audit (seq INTEGER PRIMARY KEY AUTOINCREMENT, agent TEXT NOT NULL,
  command_id TEXT NOT NULL, action TEXT NOT NULL, actor TEXT NOT NULL, payload TEXT NOT NULL,
  event_seq INTEGER NOT NULL, created_at TEXT NOT NULL);
CREATE TABLE events (seq INTEGER PRIMARY KEY AUTOINCREMENT, program TEXT NOT NULL, data TEXT NOT NULL);
"""

RECORD = '{"lane": "2026-12-20-madeup-web/video", "state": "done"}\n'
NOW = "2026-12-20T00:00:00Z"


class Case(unittest.TestCase):
    def setUp(self):
        base = os.environ.get("CARGO_TARGET_TMPDIR") or str(SCRIPT.parent.parent / "target" / "tmp")
        Path(base).mkdir(parents=True, exist_ok=True)
        tmp = tempfile.TemporaryDirectory(dir=base)
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name).resolve()
        # The test folder sits in this checkout; stop the git search below it.
        env = mock.patch.dict(os.environ, {"GIT_CEILING_DIRECTORIES": str(self.tmp)})
        env.start()
        self.addCleanup(env.stop)
        self.root = self.tmp / "store"
        self.out = self.tmp / "archives"
        self.root.mkdir()
        self.out.mkdir()
        self.db = self.root / "store.db"
        with closing(sqlite3.connect(self.db)) as db, db:
            db.executescript(SCHEMA)

    def sql(self, statement, *args):
        with closing(sqlite3.connect(self.db)) as db, db:
            return db.execute(statement, args).fetchall()

    def seed(self):
        lane_dir = self.root / "lanes" / "2026-12-20-madeup-web"
        (lane_dir / "video").mkdir(parents=True)
        (lane_dir / "video.json").write_text(RECORD)
        (lane_dir / "video" / "handoff.md").write_text("# Handoff\n")
        (self.root / "lanes" / "events.jsonl").write_text('{"ts": "x", "action": "claim"}\n')
        self.presence("old", {"agent": "old", "lanes": ["a/b"], "state": "idle",
                              "last_control": {"action": "focus_lane"}})
        self.presence("new", {"agent": "new", "state": "idle", "last_control": {"action": "pause"}})
        self.event("claim_expiring", {"lane": "a/b"})
        self.event("assignment", {"lane": "a/b"})
        self.event("control", {"action": "focus_lane", "lane": "a/b"})
        self.event("control", {"action": "message", "text": "kept"})
        for action in ("focus_lane", "pause"):
            self.sql("INSERT INTO agent_control_audit (agent, command_id, action, actor, payload,"
                     " event_seq, created_at) VALUES ('old', ?, ?, 'op', '{}', 1, ?)", action, action, NOW)
        for name in ("lane_claimed", "lane_done", "lane_blocked", "finding_set"):
            self.sql("INSERT INTO events (program, data) VALUES ('p/h', ?)", json.dumps({"event": name}))

    def presence(self, agent, data):
        self.sql("INSERT INTO agent_presence VALUES (?, ?)", agent, json.dumps(data))

    def event(self, kind, payload):
        self.sql("INSERT INTO agent_events (agent, kind, payload, created_at) VALUES ('old', ?, ?, ?)",
                 kind, json.dumps(payload), NOW)

    def snapshot(self):
        files = {
            str(p.relative_to(self.root)): hashlib.sha256(p.read_bytes()).hexdigest()
            for p in (self.root / "lanes").rglob("*") if p.is_file()
        }
        rows = {
            table: self.sql(f"SELECT * FROM {table} ORDER BY 1")
            for table in ("agent_presence", "agent_events", "agent_control_audit", "events")
        }
        return files, rows

    def run_tool(self, *extra, out=None):
        return subprocess.run(
            [sys.executable, "-B", str(SCRIPT), "--root", str(self.root),
             "--out", str(out or self.out), *extra],
            capture_output=True, text=True)

    def archives(self):
        return sorted(self.out.iterdir())


class DryRun(Case):
    def test_changes_nothing_and_writes_nothing(self):
        self.seed()
        before = self.snapshot()

        done = self.run_tool()

        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(self.snapshot(), before)
        self.assertEqual(self.archives(), [])
        self.assertIn("Dry run", done.stdout)
        self.assertIn("3 files", done.stdout)


class Apply(Case):
    def test_archives_every_lane_file_and_row_as_it_was(self):
        self.seed()

        done = self.run_tool("--apply")

        self.assertEqual(done.returncode, 0, done.stderr)
        [archive] = self.archives()
        self.assertRegex(archive.name, r"^zubug-lanes-\d{4}-\d\d-\d\dT\d{6}Z\.tar\.gz$")
        self.assertEqual(archive.stat().st_mode & 0o777, 0o600)
        with tarfile.open(archive) as tar:
            record = tar.extractfile("lanes/2026-12-20-madeup-web/video.json").read()
            rows = {
                table: [json.loads(line) for line in tar.extractfile(f"db/{table}.jsonl").read().splitlines()]
                for table in ("agent_presence", "agent_events", "agent_control_audit", "events")
            }
            names = tar.getnames()
        self.assertEqual(record.decode(), RECORD)
        self.assertIn("lanes/events.jsonl", names)
        self.assertIn("lanes/2026-12-20-madeup-web/video/handoff.md", names)
        self.assertEqual([r["agent"] for r in rows["agent_presence"]], ["old"])
        self.assertIn('"lanes"', rows["agent_presence"][0]["data"])
        self.assertEqual([r["kind"] for r in rows["agent_events"]], ["claim_expiring", "assignment", "control"])
        self.assertEqual([r["action"] for r in rows["agent_control_audit"]], ["focus_lane"])
        self.assertEqual(len(rows["events"]), 3)

    def test_deletes_only_the_lane_data(self):
        self.seed()

        done = self.run_tool("--apply")

        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertFalse((self.root / "lanes").exists())
        presence = {agent: json.loads(data) for agent, data in self.sql("SELECT * FROM agent_presence")}
        self.assertEqual(presence["old"], {"agent": "old", "state": "idle"})
        self.assertEqual(presence["new"]["last_control"], {"action": "pause"})
        self.assertEqual(self.sql("SELECT kind, payload FROM agent_events"),
                         [("control", json.dumps({"action": "message", "text": "kept"}))])
        self.assertEqual(self.sql("SELECT action FROM agent_control_audit"), [("pause",)])
        self.assertEqual(self.sql("SELECT data FROM events"), [(json.dumps({"event": "finding_set"}),)])

    def test_a_second_run_finds_nothing(self):
        self.seed()
        self.run_tool("--apply")

        done = self.run_tool("--apply")

        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("Nothing to archive", done.stdout)
        self.assertEqual(len(self.archives()), 1)

    def test_a_symlink_is_archived_as_a_link_and_its_target_kept(self):
        self.seed()
        sentinel = self.tmp / "outside.txt"
        sentinel.write_text("keep me")
        (self.root / "lanes" / "link").symlink_to(sentinel)

        done = self.run_tool("--apply")

        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(sentinel.read_text(), "keep me")
        with tarfile.open(self.archives()[0]) as tar:
            self.assertEqual(tar.getmember("lanes/link").linkname, str(sentinel))


class Refusals(Case):
    def assert_refused(self, done, words):
        self.assertEqual(done.returncode, 1, done.stdout)
        self.assertIn(words, done.stderr)

    def test_an_archive_inside_the_store_is_refused(self):
        self.seed()
        before = self.snapshot()

        done = self.run_tool("--apply", out=self.root)

        self.assert_refused(done, "inside the store")
        self.assertEqual(self.snapshot(), before)

    def test_an_archive_inside_a_git_work_tree_is_refused(self):
        self.seed()
        (self.out / ".git").mkdir()
        before = self.snapshot()

        done = self.run_tool("--apply")

        self.assert_refused(done, "git")
        self.assertEqual(self.snapshot(), before)

    def test_a_folder_without_a_database_is_refused(self):
        self.db.unlink()

        done = self.run_tool("--apply")

        self.assert_refused(done, "not a zb store")

    def test_a_lanes_symlink_is_refused(self):
        other = self.tmp / "other"
        other.mkdir()
        (other / "keep").write_text("keep")
        (self.root / "lanes").symlink_to(other)

        done = self.run_tool("--apply")

        self.assert_refused(done, "symlink")
        self.assertEqual((other / "keep").read_text(), "keep")


class Verification(Case):
    """Nothing is deleted unless the archive reads back complete."""

    def apply(self):
        return tool.main(["--root", str(self.root), "--out", str(self.out), "--apply"])

    def assert_nothing_deleted(self, damage):
        self.seed()
        before = self.snapshot()
        real = tool.write_archive

        def damaged(path, members):
            real(path, damage(members) if callable(damage) else members)

        with mock.patch.object(tool, "write_archive", damaged), mock.patch("sys.stderr"):
            code = self.apply()

        self.assertEqual(code, 1)
        self.assertEqual(self.snapshot(), before)
        self.assertEqual(self.archives(), [])

    def test_a_missing_member_stops_the_delete(self):
        self.assert_nothing_deleted(lambda members: members[1:])

    def test_a_changed_member_stops_the_delete(self):
        self.assert_nothing_deleted(lambda members: [members[0]._replace(data=b"x"), *members[1:]])

    def test_a_cut_off_archive_stops_the_delete(self):
        self.seed()
        before = self.snapshot()
        real = tool.write_archive

        def cut(path, members):
            real(path, members)
            os.truncate(path, os.path.getsize(path) // 2)

        with mock.patch.object(tool, "write_archive", cut), mock.patch("sys.stderr"):
            code = self.apply()

        self.assertEqual(code, 1)
        self.assertEqual(self.snapshot(), before)
        self.assertEqual(self.archives(), [])

    def test_a_file_written_during_the_run_is_kept(self):
        self.seed()
        real = tool.verify_archive
        late = self.root / "lanes" / "late.json"

        def write_late(path, members):
            real(path, members)
            late.write_text("late")

        with mock.patch.object(tool, "verify_archive", write_late), mock.patch("sys.stderr"), \
                mock.patch("sys.stdout"):
            code = self.apply()

        self.assertEqual(code, 1)
        self.assertEqual(late.read_text(), "late")

    def lane_texts(self):
        return [p.read_text() for p in (self.root / "lanes").rglob("*") if p.is_file()]

    def test_a_write_after_the_last_compare_is_kept(self):
        self.seed()
        record = self.root / "lanes" / "2026-12-20-madeup-web" / "video.json"
        real = tool.delete_rows

        def write_late(db, rows):
            real(db, rows)
            record.write_text("late")

        with mock.patch.object(tool, "delete_rows", write_late), mock.patch("sys.stderr"), \
                mock.patch("sys.stdout"):
            code = self.apply()

        self.assertEqual(code, 1)
        self.assertEqual(record.read_text(), "late")

    def apply_writing_before_the_delete(self, write):
        real = tool.delete_rows

        def write_late(db, rows):
            real(db, rows)
            write()

        with mock.patch.object(tool, "delete_rows", write_late), mock.patch("sys.stderr"), \
                mock.patch("sys.stdout"):
            return self.apply()

    def test_a_newer_file_at_the_name_does_not_replace_the_kept_one(self):
        self.seed()
        record = self.root / "lanes" / "2026-12-20-madeup-web" / "video.json"
        real = os.link

        def write_then_link(source, name, **kwargs):
            record.write_text("newer")
            real(source, name, **kwargs)

        with mock.patch.object(os, "link", write_then_link):
            code = self.apply_writing_before_the_delete(lambda: record.write_text("late"))

        self.assertEqual(code, 1)
        self.assertEqual(record.read_text(), "newer")
        [kept] = record.parent.glob("video.json.archiving-*")
        self.assertEqual(kept.read_text(), "late")

    def test_a_link_pointed_elsewhere_after_the_last_compare_is_kept(self):
        self.seed()
        link = self.root / "lanes" / "link"
        link.symlink_to("first")

        def retarget():
            link.unlink()
            link.symlink_to("second")

        code = self.apply_writing_before_the_delete(retarget)

        self.assertEqual(code, 1)
        self.assertEqual(os.readlink(link), "second")

    def test_a_file_that_replaced_a_link_after_the_last_compare_is_kept(self):
        self.seed()
        link = self.root / "lanes" / "link"
        link.symlink_to("first")

        def replace():
            link.unlink()
            link.write_text("late")

        code = self.apply_writing_before_the_delete(replace)

        self.assertEqual(code, 1)
        self.assertEqual(link.read_text(), "late")

    def test_a_file_written_anew_while_it_is_deleted_is_kept(self):
        self.seed()
        lanes = self.root / "lanes"
        record = lanes / "2026-12-20-madeup-web" / "video.json"
        real = Path.unlink
        written = []

        def write_then_unlink(path, *args, **kwargs):
            if lanes in path.parents and not written:
                written.append(record.write_text("late"))
            real(path, *args, **kwargs)

        with mock.patch.object(Path, "unlink", write_then_unlink), mock.patch("sys.stderr"), \
                mock.patch("sys.stdout"):
            code = self.apply()

        self.assertEqual(code, 1)
        self.assertEqual(record.read_text(), "late")


if __name__ == "__main__":
    unittest.main()
