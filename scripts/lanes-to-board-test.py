#!/usr/bin/env python3
"""Tests for lanes-to-board.py against a fake zb and board server.

Run with:
    python3 scripts/lanes-to-board-test.py
"""

import http.server
import json
import os
import re
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("lanes-to-board.py")
TOKEN = "made-up-token"
HUNT = "2026-12-20-madeup-web"
ENDED = ("completed", "failed", "canceled")


def lane_id(kind):
    return f"{HUNT}/{kind}"


class Fake:
    """The few zb tools and board routes the script uses, in memory."""

    def __init__(self):
        self.lanes = {}
        self.tasks = []
        self.replies = []
        self.writes = []
        self.ttls = []
        self.refuse_claim = set()
        self.refuse_release = set()
        self.stop_at = None  # the answer to this write is lost

    def lane(self, kind, state="open", requires=(), parent=None, **more):
        name = lane_id(kind)
        self.lanes[name] = {
            "lane": name, "hunt": HUNT, "kind": kind, "state": state, "priority": "normal",
            "created_at": f"2026-12-20T00:00:{len(self.lanes):02}Z", "title": f"made-up {kind}",
            "requires": [lane_id(r) for r in requires], "parent": parent, "part": None, "parts": None,
            "claim": None, "result": None, "handoff": None, "focus": None, "program": "testplat/madeup-co",
            **more,
        }
        return name

    def task_of(self, kind):
        found = [t for t in self.tasks if t["labels"].get("kind") == kind]
        assert len(found) <= 1, f"{kind}: {len(found)} tasks"
        return found[0] if found else None

    def add_task(self, kind, by="hunter-1", state="ready", text=None, needs=(), labels=None, ident=None):
        task = {
            "id": str(len(self.tasks) + 1), "key_id": ident, "text": text or f"made-up {kind}",
            "labels": labels or {"hunt": HUNT, "kind": kind},
            "task": {"state": state, "by": {"id": f"agent+{by}"}, "needs": list(needs)},
        }
        self.tasks.append(task)
        return task

    def state(self, needs):
        states = {t["id"]: t["task"]["state"] for t in self.tasks}
        return "ready" if all(states[n] == "completed" for n in needs) else "waiting"

    # ---- zb

    def tool(self, name, args):
        if name == "list_lanes":
            return {"items": list(self.lanes.values()), "next_offset": None}
        if name == "get_record":
            return self.lanes[args["ref"]]
        card = self.lanes[args["lane"]]
        self.writes.append(name)
        if name == "claim_lane":
            if card["lane"] in self.refuse_claim:
                raise ValueError("lane claimed by somebody")
            self.ttls.append(args["ttl"])
            card["claim"] = {"agent": args["agent"], "nonce": "n", "session": args["session"]}
            card["state"] = "claimed"
            card["expires_in_seconds"] = 100
            return {"nonce": "n"}
        if name == "release_lane":
            if card["lane"] in self.refuse_release:
                raise ValueError("release refused")
            card.update(state=args["outcome"], claim=None,
                        result={"outcome": args["outcome"], "note": args["note"]})
        return {}

    # ---- board

    def board(self, method, path, body):
        if method == "GET":
            if path == "/me":
                return 200, {"profile": "switch"}
            after = re.search(r"after=(\d+)", path)
            found = self.tasks[int(after[1]) if after else 0:]
            return 200, {"tasks": [{"message": t} for t in found], "cursor": str(len(self.tasks))}
        self.writes.append(f"{method} {path}")
        if path == "/tasks":
            if any(t["key_id"] == body["id"] for t in self.tasks):
                return 409, {"error": {"code": "duplicate_id", "message": "taken"}}
            needs = [str(n) for n in body.get("needs", [])]
            if len(needs) > 20 or any(n not in {t["id"] for t in self.tasks} for n in needs):
                return 400, {"error": {"code": "invalid_needs", "message": "not a task"}}
            task = self.add_task(None, by="switch", state=self.state(needs), text=body["text"],
                                 needs=needs, labels=body["labels"], ident=body["id"])
            return 201, {"task": task}
        if path == "/messages":
            self.replies.append(body)
            return 201, {"message": {"id": "r"}}
        number, action = re.fullmatch(r"(?:/tasks|/messages)/(\d+)/(\w+)", path).groups()
        task = self.tasks[int(number) - 1]
        if action == "needs":
            task["task"].update(needs=body["needs"], state=self.state(body["needs"]))
        elif action == "block":
            task["task"]["state"] = "blocked"
        else:
            task["labels"].update(body["set"])
        return 200, {"message": task}


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def answer(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def handle_one(self):
        if self.headers["Authorization"] != f"Bearer {TOKEN}":
            return self.answer(401, {})
        length = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(length)) if length else None
        fake = self.server.fake
        writes = len(fake.writes)

        def reply(status, value):
            if len(fake.writes) > writes and len(fake.writes) == fake.stop_at:
                self.close_connection = True
            else:
                self.answer(status, value)

        if self.path != "/mcp":
            return reply(*fake.board(self.command, self.path.removeprefix("/board/api"), body))
        result = {}
        if body["method"] == "tools/call":
            try:
                value = fake.tool(body["params"]["name"], body["params"]["arguments"])
                result = {"content": [{"type": "text", "text": json.dumps(value)}]}
            except ValueError as error:
                result = {"content": [{"type": "text", "text": str(error)}], "isError": True}
        reply(200, {"jsonrpc": "2.0", "id": body["id"], "result": result})

    do_GET = do_POST = handle_one


class SwitchTest(unittest.TestCase):
    def setUp(self):
        self.fake = Fake()
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.fake = self.fake
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        folder = tempfile.TemporaryDirectory(dir=os.environ.get("CARGO_TARGET_TMPDIR") or SCRIPT.parent)
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def script(self, *args, code=0):
        url = f"http://127.0.0.1:{self.server.server_address[1]}"
        if "--apply" in args:
            args = (*args, "--save", str(self.folder / "save.jsonl"))
        done = subprocess.run(
            [sys.executable, "-B", str(SCRIPT), url, *args],
            env={"PATH": os.environ["PATH"], "ZUBUG_TOKEN": TOKEN},
            capture_output=True, text=True, timeout=60,
        )
        out = done.stdout + done.stderr
        self.assertEqual(done.returncode, code, out)
        self.assertNotIn("Traceback", out)
        return out

    # ---- dry run, apply, rerun

    def test_dry_run_changes_nothing(self):
        self.fake.lane("recon")
        out = self.script()
        self.assertIn(f"would move: {lane_id('recon')}", out)
        self.assertEqual(self.fake.writes, [])
        self.assertEqual(list(self.folder.iterdir()), [])

    def test_apply_moves_open_lanes_and_a_rerun_changes_nothing(self):
        self.fake.lane("recon")
        self.fake.lane("review", state="blocked", result={"note": "need an account", "by": "orch"})
        out = self.script("--apply")
        self.assertIn("2 moved, 0 moved already, 0 left alone, 0 failed", out)
        self.assertEqual(self.fake.task_of("recon")["task"]["state"], "ready")
        self.assertEqual(self.fake.task_of("review")["task"]["state"], "blocked")
        self.assertEqual(self.fake.lanes[lane_id("recon")]["result"]["note"], "moved to board task #1")
        self.assertEqual(self.fake.lanes[lane_id("review")]["state"], "blocked")
        self.script("--apply")
        self.assertEqual(len(self.fake.tasks), 2)

    def test_the_claim_outlasts_a_stopped_run(self):
        self.fake.lane("recon")
        self.script("--apply")
        self.assertEqual(self.fake.ttls, ["7d"])

    def test_split_lanes_are_left_alone(self):
        self.fake.lane("split", parts={"done": 0, "total": 2})
        out = self.script("--apply", code=1)
        self.assertIn("left alone", out)
        self.assertEqual(self.fake.tasks, [])

    # ---- requires

    def test_requires_becomes_needs_and_is_moved_first(self):
        # The lane that waits is the older one.
        self.fake.lane("poc", requires=["recon"])
        self.fake.lane("recon")
        dry = self.script()
        self.assertLess(dry.index(f"move: {lane_id('recon')}"), dry.index(f"move: {lane_id('poc')}"))
        self.assertIn(f"needs {lane_id('recon')}", dry)
        out = self.script("--apply")
        first, then = self.fake.task_of("recon"), self.fake.task_of("poc")
        self.assertEqual(then["task"]["needs"], [first["id"]])
        self.assertEqual(then["task"]["state"], "waiting")
        self.assertNotIn("kept as text", out)

    def test_a_blocked_lane_keeps_its_needs(self):
        self.fake.lane("recon")
        self.fake.lane("poc", state="blocked", requires=["recon"])
        self.script("--apply")
        self.assertEqual(self.fake.task_of("poc")["task"]["needs"], [self.fake.task_of("recon")["id"]])
        self.assertEqual(self.fake.task_of("poc")["task"]["state"], "blocked")

    def test_requires_a_lane_that_was_moved_earlier(self):
        task = self.fake.add_task("recon", by="switch")
        self.fake.lane("recon", state="done", result={"note": f"moved to board task #{task['id']}"})
        self.fake.lane("poc", requires=["recon"])
        self.script("--apply")
        self.assertEqual(self.fake.task_of("poc")["task"]["needs"], [task["id"]])

    def test_requires_without_a_task_stays_text_and_is_reported(self):
        self.fake.lane("finished", state="done")
        self.fake.lane("split", parts={"done": 0, "total": 2})
        self.fake.lane("poc", requires=["finished", "split", "gone"])
        for args, code in (((), 1), (("--apply",), 1)):
            out = self.script(*args, code=code)
            self.assertIn(f"requires {lane_id('finished')} kept as text: finished in lanes (done)", out)
            self.assertIn(f"requires {lane_id('split')} kept as text: it has parts", out)
            self.assertIn(f"requires {lane_id('gone')} kept as text: no such lane", out)
        task = self.fake.task_of("poc")
        self.assertEqual(task["task"]["needs"], [])
        self.assertIn(f"- {lane_id('gone')}", task["text"])

    def test_a_task_that_was_there_already_gets_the_needs(self):
        labels = {"hunt": HUNT, "kind": "poc", "key": f"{HUNT}/poc"}
        task = self.fake.add_task("poc", labels=labels)
        self.fake.lane("recon")
        self.fake.lane("poc", requires=["recon"])
        self.script("--apply")
        self.assertEqual(task["task"]["needs"], [self.fake.task_of("recon")["id"]])

    def test_lanes_that_require_each_other_are_moved_and_reported(self):
        self.fake.lane("one", requires=["two"])
        self.fake.lane("two", requires=["one"])
        out = self.script("--apply")
        self.assertIn("require each other", out)
        self.assertEqual(self.fake.task_of("one")["task"]["needs"], [self.fake.task_of("two")["id"]])

    def test_a_lane_waits_in_lanes_while_a_required_one_cannot_move(self):
        self.fake.lane("recon")
        self.fake.lane("poc", requires=["recon"])
        self.fake.refuse_claim.add(lane_id("recon"))
        out = self.script("--apply", code=1)
        self.assertIn(f"requires {lane_id('recon')}, which was not moved", out)
        self.assertIsNone(self.fake.task_of("poc"))
        self.assertEqual(self.fake.lanes[lane_id("poc")]["state"], "open")
        self.fake.refuse_claim.clear()
        self.script("--apply")
        self.assertEqual(self.fake.task_of("poc")["task"]["needs"], [self.fake.task_of("recon")["id"]])

    # ---- --ended

    def test_ended_lists_the_open_tasks_it_made(self):
        self.fake.lane("recon")
        self.script("--apply")
        out = self.script("--ended")
        self.assertIn("1 open task(s) came from a lane this script closed", out)
        self.assertIn(f"recon\tready\tmade-up recon", out)

    def test_ended_tells_closed_lanes_from_open_ones(self):
        self.fake.lane("recon")
        self.fake.lane("review", state="blocked")
        self.script("--apply")
        for kind in ("recon", "review"):
            self.fake.task_of(kind)["task"].update(state="completed", result=f"{kind} result")
        out = self.script("--ended")
        closed, rest = out.split("ended task(s) came from a lane this script closed", 1)
        self.assertIn("1 ended task(s) came from a lane that is still open", closed)
        self.assertIn("review result", closed)
        self.assertNotIn("recon result", closed)
        self.assertIn("recon result", rest)
        self.assertIn("0 open task(s) came from a lane", out)

    def test_ended_names_a_lane_the_script_still_holds(self):
        self.fake.lane("recon")
        # A task somebody else made for the lane, found by its key.
        self.fake.add_task("poc", labels={"hunt": HUNT, "kind": "poc", "key": f"{HUNT}/poc"})
        self.fake.lane("poc")
        self.fake.refuse_release.update({lane_id("recon"), lane_id("poc")})
        self.script("--apply", code=1)
        out = self.script("--ended")
        held = out.split("open task(s) came from a lane the script still holds", 1)
        self.assertEqual(len(held), 2, out)
        self.assertIn("recon\tready\tmade-up recon", held[1].split("open task(s)")[0])
        self.assertIn("poc\tready\tmade-up poc", held[1].split("open task(s)")[0])
        self.assertTrue(held[0].endswith("\n2 "), out)
        self.assertIn("0 open task(s) were made on the board", out)

    def test_ended_names_every_lane_a_run_touched_wherever_it_stops(self):
        stop, stops = 1, []
        while True:
            self.fake.__init__()
            (self.folder / "save.jsonl").unlink(missing_ok=True)
            self.fake.lane("recon", handoff={"by": "orch", "at": "then", "note": "half done"})
            self.fake.lane("review", state="blocked", result={"note": "need an account", "by": "orch"})
            self.fake.add_task("poc", labels={"hunt": HUNT, "kind": "poc", "key": f"{HUNT}/poc"})
            self.fake.lane("poc", state="blocked")
            before = {name: dict(card) for name, card in self.fake.lanes.items()}
            self.fake.stop_at = stop
            url = f"http://127.0.0.1:{self.server.server_address[1]}"
            done = subprocess.run(
                [sys.executable, "-B", str(SCRIPT), url, "--apply", "--save", str(self.folder / "save.jsonl")],
                env={"PATH": os.environ["PATH"], "ZUBUG_TOKEN": TOKEN}, capture_output=True, text=True, timeout=60,
            )
            if len(self.fake.writes) < stop:
                self.assertEqual(done.returncode, 0, done.stdout)
                break
            self.fake.stop_at = None
            stopped = self.fake.writes[-1]
            stops.append(stopped)
            out = self.script("--ended")
            for name, card in self.fake.lanes.items():
                kind = card["kind"]
                changed = card != before[name]
                made = any(t["labels"]["kind"] == kind and t["key_id"] for t in self.fake.tasks)
                if changed or made:
                    with self.subTest(stop=stop, after=stopped, lane=kind):
                        self.assertIn(f"{HUNT}\t{kind}\t", out)
            self.assertIn("0 open task(s) were made on the board", out, f"after {stopped}")
            stop += 1
        for call in ("claim_lane", "release_lane", "POST /tasks", "POST /messages", "/block", "/labels"):
            self.assertTrue(any(call in write for write in stops), f"never stopped after {call}: {stops}")

    def test_ended_names_a_held_lane_without_a_task(self):
        self.fake.lane("recon")
        self.fake.stop_at = 1
        self.script("--apply", code=1)
        out = self.script("--ended")
        self.assertIn("1 lane(s) the script still holds have no task", out)
        self.assertIn(f"{HUNT}\trecon\tclaimed\tmade-up recon", out)
        self.assertIn("same --save file", out)

    def test_ended_knows_a_task_somebody_else_made_for_a_moved_lane(self):
        task = self.fake.add_task("recon")
        self.fake.lane("recon", state="done", result={"note": f"moved to board task #{task['id']}"})
        out = self.script("--ended")
        self.assertIn("1 open task(s) came from a lane this script closed", out)
        self.assertIn("0 open task(s) were made on the board", out)

    def test_ended_lists_tasks_made_on_the_board(self):
        self.fake.add_task("poc-video", text="made after the switch\nmore")
        out = self.script("--ended")
        self.assertIn("1 open task(s) were made on the board", out)
        self.assertIn("poc-video\tready\tmade after the switch", out)


if __name__ == "__main__":
    unittest.main()
