#!/usr/bin/env python3
"""Move the open lanes of a ZuBug server to tasks on its board, once (stdlib only).

  lanes-to-board.py SERVER [--save FILE]          show what would happen
  lanes-to-board.py SERVER --apply --save FILE    do it
  lanes-to-board.py SERVER --ended                what to fix by hand when going back

A lane's "requires" becomes the task's "needs", so required lanes go first. A
split lane and its parts are left alone, and the exit code is then 1.

The token is read from ZUBUG_TOKEN or ZUBUG_TOKEN_FILE. --save keeps every lane
as it was before it was touched: claiming and closing erase text in the lane.
The run can be stopped at any point and started again with the same FILE.
"""

from __future__ import annotations

import argparse
import hashlib
import http.client
import json
import os
import re
import secrets
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

NAME = "switch"
MOVED = "moved to board task #"
FINISHED = ("done", "cancelled")
ENDED = ("completed", "failed", "canceled")
TEXT_MAX = 10_000
REASON_MAX = 1_000
LABEL_MAX = 256
# Long, so a stopped run does not free a half-moved lane before somebody reruns.
CLAIM_TTL = "7d"
NEEDS_MAX = 20


class SwitchError(Exception):
    """Nothing more can be done: stop the run."""


class Refused(Exception):
    """One request was refused: give up on this lane, go on with the next."""


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    # A followed redirect would carry the token to wherever it points.
    def redirect_request(self, *args, **kwargs):
        return None


class Server:
    def __init__(self, url: str, token: str):
        self.url = url.rstrip("/")
        self._token = token
        self._opener = urllib.request.build_opener(_NoRedirect)
        self._session = None
        self._next_id = 0

    def clean(self, text: str) -> str:
        return text.replace(self._token, "***")

    def send(self, method: str, path: str, body=None, headers=None):
        """Return (status, headers, text). Raises SwitchError if nothing answers."""
        request = urllib.request.Request(
            self.url + path,
            method=method,
            data=None if body is None else json.dumps(body).encode(),
            headers={
                "Authorization": f"Bearer {self._token}",
                "Content-Type": "application/json",
                "Accept": "application/json",
                **(headers or {}),
            },
        )
        try:
            try:
                response = self._opener.open(request, timeout=60)
            except urllib.error.HTTPError as error:
                response = error
            with response:
                return response.status, response.headers, response.read().decode("utf-8", "replace")
        except (OSError, http.client.HTTPException, ValueError) as error:
            reason = getattr(error, "reason", error)
            raise SwitchError(self.clean(f"no answer from {self.url}: {reason}")) from None

    # ---- zb (POST /mcp)

    def _rpc(self, method: str, params: dict) -> dict:
        self._next_id += 1
        session = {"Mcp-Session-Id": self._session} if self._session else {}
        message = {"jsonrpc": "2.0", "id": self._next_id, "method": method, "params": params}
        status, headers, text = self.send("POST", "/mcp", message, session)
        if status == 401:
            raise SwitchError("the server refused the token (401): check ZUBUG_TOKEN or ZUBUG_TOKEN_FILE")
        try:
            reply = json.loads(text)
            if status != 200:
                raise ValueError
            if "error" in reply:
                raise SwitchError(self.clean(f"zb: {reply['error'].get('message')}"))
            self._session = headers.get("Mcp-Session-Id") or self._session
            return reply["result"]
        except (ValueError, KeyError, TypeError):
            raise SwitchError(f"zb does not answer at {self.url}/mcp (status {status})") from None

    def connect_zb(self) -> None:
        self._rpc(
            "initialize",
            {
                "protocolVersion": "2025-11-25",
                "capabilities": {"zb_api": {"protocol": 1}},
                "clientInfo": {"name": "lanes-to-board", "version": "1"},
            },
        )

    def tool(self, name: str, arguments: dict) -> list[str]:
        """The text blocks of one tool call."""
        result = self._rpc("tools/call", {"name": name, "arguments": arguments})
        texts = [block.get("text", "") for block in result.get("content", [])]
        if result.get("isError"):
            raise Refused(self.clean(f"zb {name}: {' '.join(texts).strip()}"))
        return texts

    # ---- board (/board/api)

    def board(self, method: str, path: str, body=None) -> dict:
        status, _, text = self.send(method, "/board/api" + path, body, {"x-board-profile": NAME})
        try:
            reply = json.loads(text)
        except ValueError:
            reply = None
        if status in (200, 201) and isinstance(reply, dict):
            return reply
        if status in (200, 404) and reply is None:
            raise SwitchError(f"this server has no board: {self.url}/board/ is not there. Deploy it first.")
        if status == 401:
            raise SwitchError("the board refused the token (401)")
        if status >= 500 or reply is None:
            raise SwitchError(f"the board at {self.url}/board/ does not answer (status {status})")
        error = reply.get("error") or {}
        raise Refused(self.clean(f"board {status} {error.get('code', '')}: {error.get('message', '')}"))


# ---- reading lanes


def read_lanes(server: Server) -> tuple[list[dict], str]:
    """Every lane row, and what zb complained about (records it could not read)."""
    lanes, offset, warnings = [], 0, ""
    while offset is not None:
        texts = server.tool("list_lanes", {"limit": 1000, "offset": offset})
        page = json.loads(texts[0])
        lanes += page["items"]
        offset = page.get("next_offset")
        warnings = "".join(t.removeprefix("[stderr]\n") for t in texts[1:] if t.startswith("[stderr]"))
    return lanes, warnings.strip()


def read_card(server: Server, lane: str) -> dict:
    text, offset = "", 0
    while True:
        texts = server.tool("get_record", {"kind": "lane", "ref": lane, "offset": offset})
        text += texts[0]
        more = [m for t in texts[1:] if (m := re.search(r"pass offset=(\d+) for more\]$", t))]
        if not more:
            return json.loads(text)
        offset = int(more[0][1])


def claim_running(lane: dict) -> bool:
    return (
        bool(lane.get("claim"))
        and lane["state"] not in FINISHED
        and lane.get("expires_in_seconds", 0) > 0
    )


def has_parts(lane: dict) -> bool:
    return bool(lane.get("part") or lane.get("parent") or lane.get("parts"))


def held_by_us(card: dict) -> bool:
    """An earlier run claimed it and stopped, so the lane has lost some text."""
    claim = card.get("claim")
    return bool(claim) and claim.get("agent") == NAME and card["state"] not in FINISHED


# ---- the save file


class Save:
    """One JSON line for each lane as read before it was claimed. Only appended to."""

    def __init__(self, path: str | None, server: str):
        self.path = Path(path) if path else None
        self.server = server
        self.lanes: dict[str, list[tuple[str, dict]]] = {}
        self._torn = False
        if not self.path or not self.path.exists():
            return
        try:
            text = self.path.read_text(encoding="utf-8", errors="replace")
        except OSError as error:
            raise SwitchError(f"cannot read the save file {self.path}: {error.strerror}") from None
        self._torn = bool(text) and not text.endswith("\n")
        for line in text.split("\n"):
            try:
                entry = json.loads(line)
                url, ident, card = entry["server"], entry["id"], entry["card"]
                lane = card["lane"]
            except (ValueError, KeyError, TypeError):
                continue  # a line cut off by a kill: its lane was not claimed yet
            if url != server:
                raise SwitchError(f"the save file {self.path} is from {url}, not from {server}")
            self.lanes.setdefault(lane, []).append((ident, card))

    def open(self) -> None:
        """Fail before the first change if the file cannot be written."""
        self._write("")

    def add(self, card: dict) -> str:
        """Keep a reading. Its id goes on the claim, as the claim's session."""
        readings = self.lanes.setdefault(card["lane"], [])
        if readings and readings[-1][1] == card:
            return readings[-1][0]
        ident = f"{self.path.name}:{secrets.token_hex(8)}"
        self._write(json.dumps({"server": self.server, "id": ident, "card": card}) + "\n")
        readings.append((ident, card))
        return ident

    def find(self, lane: str, ident: str | None) -> dict | None:
        """The reading a claim was made after, or None if this file does not have it."""
        return next((card for known, card in self.lanes.get(lane, []) if known == ident), None)

    def _write(self, text: str) -> None:
        if self._torn:
            text = "\n" + text
        try:
            descriptor = os.open(self.path, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o600)
            with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
                handle.write(text)
                handle.flush()
                os.fsync(handle.fileno())
        except OSError as error:
            raise SwitchError(f"cannot write the save file {self.path}: {error.strerror}") from None
        self._torn = False


# ---- what a task says


def key_of(card: dict) -> str:
    key = f"{card['hunt']}/{card['kind']}"
    finding = finding_of(card)
    if finding:
        key += f"/finding={finding.rsplit('/', 1)[1]}"
    if card.get("focus"):
        key += f"/focus={card['focus']}"
    return key


def finding_of(card: dict) -> str | None:
    finding = (card.get("source_event") or {}).get("finding") or ""
    parts = finding.split("/")
    return finding if len(parts) == 3 and all(parts) else None


def channel_of(hunt: str) -> str:
    name = hunt.lower().replace(".", "-")
    if not re.fullmatch(r"[a-z0-9][a-z0-9_-]*", name):
        raise Refused(f"the board cannot name a channel after the hunt {hunt}")
    return "hunts/" + name


def digest(prefix: str, key: str) -> str:
    return prefix + hashlib.sha256(key.encode()).hexdigest()


def units(text: str) -> int:
    """The length the board counts: UTF-16 units."""
    return len(text.encode("utf-16-le", "surrogatepass")) // 2


def pieces(text: str, limit: int = TEXT_MAX) -> list[str]:
    """Split a text for several posts, at a line break where one is near. Nothing is dropped."""
    found = []
    while units(text) > limit:
        end = used = 0
        while used + units(text[end]) <= limit:
            used += units(text[end])
            end += 1
        line = text.rfind("\n", end // 2, end)
        end = line + 1 if line >= 0 else end
        found.append(text[:end])
        text = text[end:]
    return found + [text]


def task_text(card: dict) -> str:
    rest = [f"Moved from lane {card['lane']}."]
    source = card.get("source_event")
    if source:
        rest.append("Source: " + ", ".join(f"{name} {value}" for name, value in source.items()))
    for field in ("inputs", "outputs"):
        if card.get(field):
            rest.append(f"{field.capitalize()}:")
            for entry in card[field]:
                detail = ", ".join(f"{n} {v}" for n, v in entry.items() if n != "path")
                rest.append(f"- {entry.get('path')}" + (f" ({detail})" if detail else ""))
    if card.get("requires"):
        rest.append("Requires:")
        rest += [f"- {lane}" for lane in card["requires"]]
    return f"{card.get('title') or card['lane']}\n\n" + "\n".join(rest)


def block_reason(card: dict) -> str:
    return (card.get("result") or {}).get("note") or "blocked in lanes, no reason given"


def sections_of(card: dict) -> list[str]:
    """What the next holder should read from one reading of a lane."""
    sections = []
    claim = card.get("claim")
    if claim and claim.get("agent") != NAME:
        sections.append(
            f"Claimed by {claim.get('agent')} at {claim.get('claimed_at')}, until {claim.get('lease_until')}."
        )
    handoff = card.get("handoff")
    if handoff:
        sections.append(f"Handoff by {handoff['by']} at {handoff['at']}:\n{handoff['note']}")
    progress = card.get("progress") or {}
    known = [f"{n} {progress[n]}" for n in ("phase", "percent") if progress.get(n) is not None]
    if known or progress.get("note"):
        head = "Last progress" + (f" ({', '.join(known)})" if known else "")
        sections.append(head + (f":\n{progress['note']}" if progress.get("note") else "."))
    result = card.get("result") or {}
    if result.get("note") and (card["state"] != "blocked" or units(result["note"]) > REASON_MAX):
        what = "Why it is blocked" if card["state"] == "blocked" else f"Outcome {result.get('outcome')}"
        sections.append(f"{what}, by {result.get('by')} at {result.get('at')}:\n{result['note']}")
    return sections


def labels_of(card: dict, program: str, key: str) -> dict:
    labels = {
        "hunt": card["hunt"],
        "program": program,
        "kind": card["kind"],
        "priority": card.get("priority") or "normal",
        "focus": card.get("focus"),
        "finding": finding_of(card),
        "key": key,
    }
    long = [name for name, value in labels.items() if value and units(value) > LABEL_MAX]
    if long:
        raise Refused(f"label too long for the board (over {LABEL_MAX}): {', '.join(long)}")
    return {name: value for name, value in labels.items() if value}


# ---- moving one lane


def all_tasks(server: Server) -> list[dict]:
    """Every task in the hunt channels, all pages."""
    found, after = [], None
    while True:
        query = {"channel": "hunts/", "state": "all", "limit": 500}
        if after:
            query["after"] = after
        reply = server.board("GET", f"/tasks?{urllib.parse.urlencode(query)}")
        found += [item["message"] for item in reply["tasks"]]
        if not reply["tasks"] or reply["cursor"] == after:
            return found
        after = reply["cursor"]


def is_ours(task: dict) -> bool:
    by = task["task"]["by"]
    by = by["id"] if isinstance(by, dict) else by
    return by.endswith(f"+{NAME}")


def find_task(tasks: list[dict], hunt: str, kind: str, key: str | None = None) -> dict | None:
    """The task this script made for the lane (its focus may have changed since), else one with its key."""
    labelled = [(task, task.get("labels", {})) for task in tasks]
    for task, labels in labelled:
        if is_ours(task) and labels.get("hunt") == hunt and labels.get("kind") == kind:
            return task
    return next((task for task, labels in labelled if key and labels.get("key") == key), None)


def moved_to(lane: dict) -> str | None:
    """The task number on a lane this script closed."""
    note = (lane.get("result") or {}).get("note") or ""
    return note.removeprefix(MOVED) if lane["state"] in FINISHED and note.startswith(MOVED) else None


def in_order(lanes: list[dict]) -> list[dict]:
    """The same lanes, each after those of them it requires, so their tasks exist."""
    by_name = {lane["lane"]: lane for lane in lanes}
    seen, order = set(), []

    def visit(lane):
        if lane["lane"] in seen:
            return
        seen.add(lane["lane"])
        for name in lane.get("requires") or []:
            if name in by_name:
                visit(by_name[name])
        order.append(lane)

    for lane in lanes:
        visit(lane)
    return order


def needs_of(lane: dict, lanes: dict, numbers: dict, failed: set) -> tuple[dict, list[str]]:
    """The required lanes that have a task ({lane: number, None in a dry run}), and why others have none."""
    needs, text = {}, []
    for name in lane.get("requires") or []:
        other = lanes.get(name)
        if name in numbers:
            needs[name] = numbers[name]
        elif other is None:
            text.append(f"requires {name} kept as text: no such lane")
        elif moved_to(other):
            needs[name] = moved_to(other)
        elif other["state"] in FINISHED:
            text.append(f"requires {name} kept as text: finished in lanes ({other['state']}), it has no task")
        elif has_parts(other):
            text.append(f"requires {name} kept as text: it has parts and was left alone")
        elif name in failed:
            # Once this lane is closed, no later run would add the need.
            raise Refused(f"requires {name}, which was not moved; move that one first")
        else:
            text.append(f"requires {name} kept as text: the lanes require each other")
    for name in list(needs)[NEEDS_MAX:]:
        del needs[name]
        text.append(f"requires {name} kept as text: a task may need at most {NEEDS_MAX} others")
    return needs, text


def plan(server: Server, lane: dict, tasks: list[dict], save: Save) -> dict:
    """Everything that can be known before anything is changed, for both runs."""
    card = read_card(server, lane["lane"])
    original = card
    if held_by_us(card):
        ident = card["claim"].get("session")
        original = save.find(card["lane"], ident)
        if original is None:
            needed = f"--save {ident.rsplit(':', 1)[0]}" if ident else "a save file, which its claim does not name"
            raise Refused(f"an earlier run claimed it: this needs {needed}; the text of the lane is only there")
    program = lane.get("program")
    if not program:
        raise Refused(f"zb has no hunt {card['hunt']}, or it names no program")
    key = key_of(original)
    channel_of(card["hunt"])
    labels = labels_of(original, program, key)
    task = find_task(tasks, card["hunt"], card["kind"], key)
    blocked = original["state"] == "blocked" and not card.get("claim")
    if task and task["task"]["state"] in ENDED and not blocked:
        raise Refused(
            f"task #{task['id']} has already ended ({task['task']['state']}): check and close the lane by hand"
        )
    return {"card": card, "labels": labels, "key": key, "task": task, "blocked": blocked}


def claim(server: Server, card: dict, ident: str) -> str:
    """Take the lane, or keep what an earlier run took. Returns the nonce."""
    held = card.get("claim")
    if held_by_us(card) and card.get("expires_in_seconds", 0) > 0:
        server.tool("heartbeat_lane", {"lane": card["lane"], "nonce": held["nonce"], "ttl": CLAIM_TTL})
        return held["nonce"]
    arguments = {"lane": card["lane"], "agent": NAME, "ttl": CLAIM_TTL, "session": ident}
    return json.loads(server.tool("claim_lane", arguments)[0])["nonce"]


def post_task(server: Server, what: dict, current: dict, original: dict, saved: list[dict]) -> str:
    """Post the task and every reply it needs. Returns its number once all are confirmed."""
    # A claim keeps the handoff, the focus and the files, so those are read again;
    # state, progress and result are as they were before it.
    card = dict(current)
    for field in ("state", "progress", "result"):
        card[field] = original.get(field)
    text, *more = pieces(task_text(card))
    task = what["task"]
    if task is None:
        body = {"channel": channel_of(card["hunt"]), "id": digest("zb-", what["key"]), "text": text,
                "labels": what["labels"], "needs": list(what["needs"].values())}
        what["number"] = "?"
        try:
            task = server.board("POST", "/tasks", body)["task"]
        except Refused:
            what["number"] = None
            raise
        what["number"] = task["id"]
    elif task["text"].strip() != text.strip():
        more.insert(0, text)  # the lane changed since the task was made, or someone else made it
    number = task["id"]
    had = [str(n) for n in task.get("task", {}).get("needs") or []]
    missing = [n for n in what["needs"].values() if str(n) not in had]
    if what["task"] and missing:
        # The task was there before this run, without them.
        server.board("POST", f"/tasks/{number}/needs", {"needs": [*had, *missing]})
    sections = []
    for reading in (*saved, card):
        sections += [s for s in sections_of(reading) if s not in sections]
    if sections:
        more += pieces("\n\n".join(sections))
    sent: dict[str, int] = {}
    for piece in more:
        sent[piece] = sent.get(piece, 0) + 1
        body = {"re": number, "id": digest("zb-note-", f"{number}\n{sent[piece]}\n{piece}"), "text": piece}
        if not server.board("POST", "/messages", body).get("message", {}).get("id"):
            raise Refused(f"task #{number}: the board did not confirm a reply")
    return number


def move(server: Server, what: dict, save: Save) -> str:
    """Claim the lane, post the task, close the lane: work is never in two places."""
    card = what["card"]
    what["number"] = what["task"]["id"] if what["task"] else None
    what["held"] = "is" if held_by_us(card) else None
    ident = card["claim"]["session"] if held_by_us(card) else save.add(card)
    original = save.find(card["lane"], ident)
    saved = [reading for _, reading in save.lanes[card["lane"]]]
    if what["blocked"]:
        # zb gives no claim on a blocked lane, and only a claim holder can close one.
        number = post_task(server, what, card, original, saved)
        task = what["task"]
        # The label follows the block, so a label that is there means: done once.
        if not task or "blocked-by" not in task.get("labels", {}):
            if not task or task["task"]["state"] in ("ready", "waiting"):
                reason = block_reason(card)
                if units(reason) > REASON_MAX:
                    reason = "The full reason is in the thread."
                server.board("POST", f"/tasks/{number}/block", {"reason": reason})
            by = (card.get("result") or {}).get("by") or NAME
            server.board("POST", f"/messages/{number}/labels", {"set": {"blocked-by": by}})
        return f"task #{number}, blocked; the lane stays blocked"
    held, what["held"] = what["held"], what["held"] or "may be"
    try:
        nonce = claim(server, card, ident)
    except Refused:
        what["held"] = held
        raise
    what["held"] = "is"
    number = post_task(server, what, read_card(server, card["lane"]), original, saved)
    server.tool(
        "release_lane",
        {"lane": card["lane"], "nonce": nonce, "outcome": "done", "note": f"{MOVED}{number}"},
    )
    return f"task #{number}, lane closed"


# ---- the runs


def left_behind(what: dict | None, save: Save) -> str:
    """What a move that did not finish has already changed."""
    if not what or "held" not in what:
        return ""
    found = []
    if what["number"] == "?":
        found.append("a task may have been made")
    elif what["number"]:
        found.append(f"task #{what['number']} exists, can be claimed and may miss text")
    if what["held"]:
        found.append(
            f"the lane {what['held']} held by this script, with progress and result erased: "
            f"that text is only in {save.path}"
        )
    if not found:
        return ""
    return f"  left behind: {'; '.join(found)}. Keep the hunts stopped and run again with the same --save file."


def switch(server: Server, apply: bool, save: Save) -> int:
    lanes, warnings = read_lanes(server)
    running = [l for l in lanes if claim_running(l) and l["claim"]["agent"] != NAME]
    if running:
        print("Claims are still running. Stop the hunts first; nothing was changed.")
        for lane in running:
            print(f"  {lane['lane']}: {lane['claim']['agent']} until {lane['claim']['lease_until']}")
        return 1
    tasks = all_tasks(server)
    if apply:
        save.open()
    count = {"moved": 0, "already": 0, "alone": 0, "failed": 0}
    if warnings:
        print(f"failed: zb could not read these lanes:\n{server.clean(warnings)}")
        count["failed"] += warnings.count("\n") + 1
    for lane in (l for l in lanes if l["state"] in FINISHED):
        if (lane.get("result") or {}).get("note", "").startswith(MOVED):
            count["already"] += 1
            continue
        task = None if has_parts(lane) else find_task(tasks, lane["hunt"], lane["kind"])
        if task and task["task"]["state"] not in ENDED:
            print(f"failed: {lane['lane']}: finished, but task #{task['id']} is open: close the task by hand")
            count["failed"] += 1
    open_lanes = sorted(
        (l for l in lanes if l["state"] not in FINISHED),
        key=lambda l: (l.get("created_at", ""), l["lane"]),
    )
    by_name = {l["lane"]: l for l in lanes}
    numbers, failed = {}, set()
    for lane in in_order(open_lanes):
        name = lane["lane"]
        if has_parts(lane):
            print(f"left alone: {name} ({lane['state']}): it has parts; finish or move it by hand")
            count["alone"] += 1
            continue
        what = None
        try:
            needs, as_text = needs_of(lane, by_name, numbers, failed)
            what = plan(server, lane, tasks, save)
            what["needs"] = needs
            outcome = "already" if what["task"] else "moved"
            if apply:
                detail = move(server, what, save)
                numbers[name] = what["number"]
                if needs:
                    detail += f", needs {', '.join(f'#{n}' for n in needs.values())}"
                head = "moved" if outcome == "moved" else "was moved already"
            else:
                task = what["task"]
                detail = f"task #{task['id']}" if task else f"new task in {channel_of(lane['hunt'])}"
                detail += ", blocked; the lane stays blocked" if what["blocked"] else ", then the lane is closed"
                numbers[name] = task["id"] if task else None
                if needs:
                    detail += f", needs {', '.join(needs)}"
                head = "would move" if outcome == "moved" else "was moved already"
            print(f"{head}: {name}: {detail}", flush=True)
            for line in as_text:
                print(f"  {line}", flush=True)
            count[outcome] += 1
        except Refused as error:
            print(f"failed: {name}: {error}", flush=True)
            if left := left_behind(what, save):
                print(left, flush=True)
            count["failed"] += 1
            failed.add(name)
        except (SwitchError, KeyboardInterrupt):
            advice = " Run it again with the same --save file." if apply else ""
            print(f"stopped at {name}. So far: {summary(count)}.{advice}")
            if left := left_behind(what, save):
                print(left, flush=True)
            raise
    if apply:
        # Somebody may have opened or changed a lane meanwhile.
        seen = {l["lane"] for l in open_lanes}
        for lane in read_lanes(server)[0]:
            if lane["state"] not in FINISHED and lane["lane"] not in seen:
                print(f"failed: {lane['lane']}: opened during the run; run it again")
                count["failed"] += 1
        print(f"Done: {summary(count)}.")
    else:
        print(f"Dry run, nothing changed. --apply would give: {summary(count)}.")
    return 1 if count["failed"] or count["alone"] else 0


def summary(count: dict) -> str:
    return (
        f"{count['moved']} moved, {count['already']} moved already, "
        f"{count['alone']} left alone, {count['failed']} failed"
    )


def ended(server: Server) -> int:
    """What going back has to fix by hand, by the state each lane is in now."""
    lanes, warnings = read_lanes(server)
    tasks = all_tasks(server)
    if warnings:
        print(f"zb could not read these lanes; check them by hand:\n{server.clean(warnings)}")
    open_now = {l["lane"]: l for l in lanes if l["state"] not in FINISHED}
    moved = {moved_to(l): l["lane"] for l in lanes if moved_to(l)}
    # Lanes a run claimed and did not get to close.
    held = {name for name, lane in open_now.items() if (lane.get("claim") or {}).get("agent") == NAME}
    open_keys = {key_of(lane): name for name, lane in open_now.items() if not has_parts(lane)}
    still_open, closed, half_moved, beside, only_board, new = [], [], [], [], [], []
    with_task = set()
    for message in tasks:
        labels = message.get("labels", {})
        by_key = open_keys.get(labels.get("key"))
        lane = moved.get(str(message["id"])) or by_key or f"{labels.get('hunt')}/{labels.get('kind')}"
        from_lane = is_ours(message) or str(message["id"]) in moved or by_key is not None
        if from_lane:
            with_task.add(lane)
        if message["task"]["state"] in ENDED:
            if from_lane:
                (still_open if lane in open_now else closed).append(message)
        elif not from_lane:
            new.append(message)
        elif lane in held:
            half_moved.append(message)
        elif lane in open_now:
            beside.append(message)
        else:
            only_board.append(message)
    for found, heading in (
        (still_open, "ended task(s) came from a lane that is still open. Close these lanes by hand."),
        (closed, "ended task(s) came from a lane this script closed. Once the copy of lanes/ is back, close these by hand."),
        (half_moved, "open task(s) came from a lane the script still holds: a run stopped half way. "
                     "Put the copy of lanes/ back, or finish with --apply and the same --save file."),
        (beside, "open task(s) came from a lane that is still open. Carry over what was added on the board."),
        (only_board, "open task(s) came from a lane this script closed: that work is only on the board. "
                     "Put the copy of lanes/ back and carry over what was added since."),
        (new, "open task(s) were made on the board and have no lane. Open one for each by hand."),
    ):
        print(f"{len(found)} {heading}")
        for message in found:
            task, labels = message["task"], message.get("labels", {})
            if task["state"] in ENDED:
                about = task.get("result") or task.get("reason") or "-"
            else:
                about = (message.get("text") or "-").split("\n")[0]
            print(f"  {labels.get('hunt')}\t{labels.get('kind')}\t{task['state']}\t{server.clean(' '.join(about.split()))}")
    bare = sorted(held - with_task)
    print(f"{len(bare)} lane(s) the script still holds have no task: their text may be only in the --save file. "
          "Put the copy of lanes/ back, or finish with --apply and the same --save file.")
    for name in bare:
        lane = open_now[name]
        print(f"  {lane['hunt']}\t{lane['kind']}\t{lane['state']}\t{server.clean(' '.join((lane.get('title') or '-').split()))}")
    return 0


# ---- main


def server_at(url: str) -> Server:
    token = os.environ.get("ZUBUG_TOKEN", "").strip()
    path = os.environ.get("ZUBUG_TOKEN_FILE", "").strip()
    if not token and path:
        try:
            token = Path(path).read_text(encoding="utf-8").strip()
        except (OSError, UnicodeError):
            raise SwitchError(f"cannot read the token file {path}") from None
    if not token or not token.isascii() or not token.isprintable() or " " in token:
        raise SwitchError("set ZUBUG_TOKEN or ZUBUG_TOKEN_FILE to the server token (one word)")
    return Server(url, token)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("server", help="such as http://127.0.0.1:7700")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--apply", action="store_true", help="move the lanes (default: only show)")
    mode.add_argument("--ended", action="store_true", help="list what going back has to fix by hand")
    parser.add_argument("--save", metavar="FILE", help="where lanes are kept as read; needed with --apply")
    args = parser.parse_args(argv)
    if args.apply and not args.save:
        parser.error("--apply needs --save FILE")
    url = args.server.rstrip("/")
    parts = urllib.parse.urlsplit(url)
    if parts.scheme not in ("http", "https") or not parts.netloc or "@" in parts.netloc:
        parser.error("the server is an address such as http://127.0.0.1:7700, without a name or password")
    print(f"server: {url}", flush=True)
    try:
        server = server_at(url)
        server.connect_zb()
        server.board("GET", "/me")
        return ended(server) if args.ended else switch(server, args.apply, Save(args.save, url))
    except (SwitchError, Refused) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        advice = " Run it again with the same --save file." if args.apply else ""
        print(f"interrupted.{advice}", file=sys.stderr)
        return 130


if __name__ == "__main__":
    sys.exit(main())
