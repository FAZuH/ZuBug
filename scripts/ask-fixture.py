#!/usr/bin/env python3
"""Build the committed Ask AI exchange fixture from a raw recording.

The raw recording stays outside the repository. This script keeps only the
allowlisted shape, replaces volatile values, and fails on data that must never
be committed. Never calls a model.
"""

from __future__ import annotations

import argparse
import getpass
import hashlib
import json
import re
import socket
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_RAW = Path.home() / ".local/state/zubug-recordings/ask-ai/raw.json"
DEFAULT_OUT = REPO_ROOT / "testdata/ask-ai/exchange.json"

TIMESTAMP = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z$")
DATE = re.compile(r"^\d{4}-\d{2}-\d{2}$")
THREAD = re.compile(r"^(ask|look)-\d+-[0-9a-z]+$")
ZB_HASH = re.compile(r"zb-([0-9a-f]{8})_")
ASSISTANT_HASH = re.compile(r"review-assistant-([0-9a-f]{8})")
ASK = re.compile(r"(```zb-ask\n)(.*?)(\n```)", re.S)
TOKEN_PATTERNS = [
    (re.compile(r"(?<![A-Za-z0-9])sk-[A-Za-z0-9_-]{10,}"), "API key"),
    (re.compile(r"(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}"), "GitHub token"),
    (re.compile(r"github_pat_[A-Za-z0-9_]{20,}"), "GitHub token"),
    (re.compile(r"(?i)Bearer\s+[A-Za-z0-9._-]{8,}"), "bearer token"),
    (re.compile(r"eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}"), "JWT"),
    (
        re.compile(r"(?i)(?:api[_-]?key|token|secret|password)\s*[:=]\s*[\"']?[A-Za-z0-9_.-]{12,}"),
        "secret-like assignment",
    ),
    (re.compile(r"\b[0-9a-f]{32,}\b"), "token-like hex"),
    (re.compile(r"\b[A-Za-z0-9_+/=-]{40,}\b"), "token-like string"),
]


def fail(message: str) -> None:
    print(f"ask-fixture: {message}", file=sys.stderr)
    sys.exit(2)


def load_json(path: Path):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except OSError as error:
        fail(f"cannot read {path}: {error}")
    except json.JSONDecodeError as error:
        fail(f"invalid JSON in {path}: {error}")


def format_time(moment: datetime) -> str:
    return moment.strftime("%Y-%m-%dT%H:%M:%S.") + f"{moment.microsecond // 1000:03d}Z"


def parse_ask_blocks(text: str) -> list[dict]:
    found = []
    for match in ASK.finditer(text):
        try:
            meta = json.loads(match.group(2))
        except json.JSONDecodeError:
            continue
        if isinstance(meta, dict):
            found.append(meta)
    return found


def find_finding_ref(raw: dict) -> str:
    for item in raw.get("board", []):
        if item.get("request") != "create":
            continue
        task = (item.get("body") or {}).get("task") or {}
        if not isinstance(task, dict) or not isinstance(task.get("text"), str):
            continue
        for meta in parse_ask_blocks(task["text"]):
            ref = meta.get("finding")
            if isinstance(ref, str) and len(ref.split("/")) == 3:
                return ref
    fail("no zb-ask finding reference found in the raw board task texts")
    raise AssertionError("unreachable")


def collect_maps(raw: dict) -> dict:
    board = raw.get("board") or []
    ids: list[str] = []
    threads: list[str] = []
    names: set[str] = set()

    def note_message(message: object) -> None:
        if not isinstance(message, dict):
            return
        if isinstance(message.get("id"), (str, int)) and str(message["id"]).isdigit():
            ids.append(str(message["id"]))
        if isinstance(message.get("re"), (str, int)) and str(message["re"]).isdigit():
            ids.append(str(message["re"]))
        if isinstance(message.get("thread"), str):
            threads.append(message["thread"])
        by = message.get("by") or {}
        if isinstance(by, dict):
            for value in (by.get("actor"), by.get("profile")):
                if isinstance(value, str):
                    names.update(ASSISTANT_HASH.findall(value))

    for item in board:
        body = item.get("body") or {}
        if item.get("request") == "create":
            note_message(body.get("task"))
        elif item.get("request") == "thread":
            note_message(body.get("message"))
            for reply in body.get("replies") or []:
                note_message(reply)

    for message in (raw.get("session") or {}).get("messages") or []:
        if not isinstance(message, dict) or message.get("type") != "assistant":
            continue
        for part in message.get("content") or []:
            if isinstance(part, dict) and part.get("type") == "tool":
                name = part.get("name")
                if isinstance(name, str):
                    for value in ZB_HASH.findall(name):
                        names.add(value)

    id_map: dict[str, str] = {}
    for value in ids:
        if value not in id_map:
            id_map[value] = str(101 + len(id_map))

    thread_map: dict[str, str] = {}
    for value in threads:
        if THREAD.match(value) and value not in thread_map:
            prefix = value.split("-", 1)[0]
            thread_map[value] = f"{prefix}-0000000000000-{len(thread_map) + 1:06d}"

    name_map = {value: f"{index + 1:08x}" for index, value in enumerate(sorted(names))}

    times: set[str] = set()
    dates: set[str] = set()

    def scan(value: object) -> None:
        if isinstance(value, dict):
            for child in value.values():
                scan(child)
        elif isinstance(value, list):
            for child in value:
                scan(child)
        elif isinstance(value, str):
            if TIMESTAMP.match(value):
                times.add(value)
            elif DATE.match(value):
                dates.add(value)

    scan(board)
    ordered_times = sorted(times, key=lambda value: datetime.fromisoformat(value.replace("Z", "+00:00")))
    base = datetime(2026, 1, 1, tzinfo=timezone.utc)
    time_map = {value: format_time(base + timedelta(seconds=index)) for index, value in enumerate(ordered_times)}
    date_map = {value: format_time(base)[:10] for value in sorted(dates)}

    return {
        "id": id_map,
        "thread": thread_map,
        "name": name_map,
        "time": time_map,
        "date": date_map,
        "machine": raw.get("machine") if isinstance(raw.get("machine"), str) else None,
    }


def make_remapper(maps: dict) -> dict:
    def text(value: str) -> str:
        value = ASSISTANT_HASH.sub(
            lambda match: f"review-assistant-{maps['name'].get(match.group(1), match.group(1))}", value
        )
        machine = maps["machine"]
        if machine:
            value = value.replace(machine, "invented-machine")
        value = ZB_HASH.sub(
            lambda match: f"zb-{maps['name'].get(match.group(1), '00000000')}_", value
        )
        value = re.sub(r"#(\d+)", lambda match: "#" + maps["id"].get(match.group(1), match.group(1)), value)
        for old, new in maps["thread"].items():
            value = value.replace(old, new)
        return value

    def arguments(value: object, key: str | None = None) -> object:
        if isinstance(value, dict):
            return {name: arguments(child, name) for name, child in value.items()}
        if isinstance(value, list):
            return [arguments(child) for child in value]
        if isinstance(value, str):
            if key in ("id", "reply_to") and value.isdigit():
                return maps["id"].get(value, value)
            if value in maps["thread"]:
                return maps["thread"][value]
            return text(value)
        return value

    def message_text(value: str, sha: str) -> str:
        def rewrite(match: re.Match) -> str:
            try:
                meta = json.loads(match.group(2))
            except json.JSONDecodeError:
                return match.group(0)
            if not isinstance(meta, dict):
                return match.group(0)
            if "sha" in meta:
                meta["sha"] = sha
            if isinstance(meta.get("follows"), str):
                meta["follows"] = maps["id"].get(meta["follows"], meta["follows"])
            return match.group(1) + json.dumps(meta, separators=(",", ":"), ensure_ascii=False) + match.group(3)

        return text(ASK.sub(rewrite, value))

    return {"text": text, "arguments": arguments, "message_text": message_text}


def extract_session(raw: dict, remap: dict) -> tuple[dict, dict[str, str], dict | None]:
    messages = (raw.get("session") or {}).get("messages") or []
    files: dict[str, str] = {}
    record: dict | None = None
    calls: list[dict] = []
    assistant_texts: list[str] = []
    for message in messages:
        if not isinstance(message, dict) or message.get("type") != "assistant":
            continue
        for part in message.get("content") or []:
            if not isinstance(part, dict):
                continue
            if part.get("type") == "text" and isinstance(part.get("text"), str) and part["text"]:
                assistant_texts.append(remap["text"](part["text"]))
            if part.get("type") != "tool":
                continue
            name = part.get("name")
            if not isinstance(name, str):
                continue
            state = part.get("state") or {}
            arguments = state.get("input") if isinstance(state.get("input"), dict) else {}
            calls.append({"name": remap["text"](name), "arguments": remap["arguments"](arguments)})
            if state.get("status") != "completed":
                continue
            content = "\n".join(
                item.get("text", "")
                for item in state.get("content") or []
                if isinstance(item, dict) and item.get("type") == "text" and isinstance(item.get("text"), str)
            )
            if name.endswith("_read_artifact"):
                path = arguments.get("path")
                if path in ("FORM.md", "NOTES.md"):
                    if path in files and files[path] != content:
                        fail(f"conflicting read_artifact contents for {path}")
                    files[path] = content
            elif name.endswith("_get_record"):
                try:
                    parsed = json.loads(content)
                except json.JSONDecodeError:
                    pass
                else:
                    if isinstance(parsed, dict):
                        record = parsed
    tools = [
        remap["text"](name)
        for name in (raw.get("session") or {}).get("tools") or []
        if isinstance(name, str)
    ]
    return {"tools": tools, "toolCalls": calls, "assistantTexts": assistant_texts}, files, record


def main() -> int:
    parser = argparse.ArgumentParser(description="Build the Ask AI exchange fixture from a raw recording")
    parser.add_argument("raw", nargs="?", type=Path, default=DEFAULT_RAW, help=f"raw recording (default: {DEFAULT_RAW})")
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT, help=f"fixture path (default: {DEFAULT_OUT})")
    args = parser.parse_args()

    raw_path: Path = args.raw.expanduser()
    out_path: Path = args.out
    denylist_path = raw_path.with_name("denylist.txt")
    if not denylist_path.is_file():
        fail(f"missing denylist beside the raw recording: {denylist_path}")
    denylist = [
        line.strip()
        for line in denylist_path.read_text(encoding="utf-8").splitlines()
        if line.strip() and not line.strip().startswith("#")
    ]
    if not denylist:
        fail(f"denylist {denylist_path} is empty")

    raw = load_json(raw_path)
    if not isinstance(raw, dict):
        fail("raw recording must be a JSON object")
    maps = collect_maps(raw)
    remap = make_remapper(maps)

    finding_ref = find_finding_ref(raw)
    platform, handle, slug = finding_ref.split("/")
    session, files, record = extract_session(raw, remap)
    for required in ("FORM.md", "NOTES.md"):
        if required not in files:
            fail(f"raw session tool results do not include {required}")
    sha = hashlib.sha256(files["FORM.md"].encode("utf-8")).hexdigest()
    if record is not None:
        if record.get("program") != f"{platform}/{handle}" or record.get("id") != slug:
            fail("get_record result does not match the ask's finding")
    finding: dict = {"ref": finding_ref, "platform": platform, "handle": handle, "slug": slug, "sha": sha}
    if isinstance(record, dict):
        for key in ("asset", "title"):
            if isinstance(record.get(key), str):
                finding[key] = record[key]
    finding["files"] = {"FORM.md": files["FORM.md"], "NOTES.md": files["NOTES.md"]}

    def sanitize_labels(labels: object) -> dict:
        if not isinstance(labels, dict):
            return {}
        out: dict = {}
        for key, value in labels.items():
            if not isinstance(value, str):
                continue
            if key == "ended-day":
                out[key] = maps["date"].get(value, value)
            elif key in ("claimed-at", "ended-at"):
                out[key] = maps["time"].get(value, value)
            else:
                out[key] = remap["text"](value)
        return out

    def sanitize_task(task: object) -> dict:
        if not isinstance(task, dict):
            return {}
        out: dict = {}
        for key in ("state", "result", "reason"):
            if key in task:
                value = task[key]
                out[key] = remap["text"](value) if isinstance(value, str) else value
        return out

    def sanitize_message(message: object) -> dict:
        if not isinstance(message, dict):
            return {}
        out: dict = {}
        if "id" in message:
            out["id"] = maps["id"].get(str(message["id"]), str(message["id"]))
        if "channel" in message:
            out["channel"] = message["channel"]
        if "text" in message and isinstance(message["text"], str):
            out["text"] = remap["message_text"](message["text"], sha)
        if "thread" in message and isinstance(message["thread"], str):
            out["thread"] = maps["thread"].get(message["thread"], message["thread"])
        if "re" in message and message["re"] is not None:
            out["re"] = maps["id"].get(str(message["re"]), str(message["re"]))
        if "labels" in message:
            out["labels"] = sanitize_labels(message["labels"])
        if "by" in message and isinstance(message["by"], dict):
            by = message["by"]
            out["by"] = {
                "actor": remap["text"](str(by.get("actor", ""))),
                "profile": remap["text"](by["profile"]) if isinstance(by.get("profile"), str) else None,
            }
        if "task" in message:
            out["task"] = sanitize_task(message["task"])
        if "createdAt" in message and isinstance(message["createdAt"], str):
            out["createdAt"] = maps["time"].get(message["createdAt"], message["createdAt"])
        if "deleted" in message:
            out["deleted"] = bool(message["deleted"])
        return out

    board = raw.get("board") or []
    roles: list[str] = []
    for item in board:
        role = item.get("role")
        if isinstance(role, str) and role not in roles:
            roles.append(role)
    asks = []
    for role in roles:
        entries = {item.get("request"): item for item in board if item.get("role") == role}
        create = entries.get("create")
        thread = entries.get("thread")
        if not isinstance(create, dict) or not isinstance(thread, dict):
            fail(f"raw board responses for {role} need both create and thread")
        asks.append(
            {
                "role": role,
                "create": {
                    "status": create.get("status"),
                    "body": {"task": sanitize_message((create.get("body") or {}).get("task"))},
                },
                "thread": {
                    "status": thread.get("status"),
                    "body": {
                        "message": sanitize_message((thread.get("body") or {}).get("message")),
                        "replies": [
                            sanitize_message(reply)
                            for reply in (thread.get("body") or {}).get("replies") or []
                        ],
                    },
                },
            }
        )

    fixture = {
        "version": 1,
        "finding": finding,
        "asks": asks,
        "session": session,
    }
    text = json.dumps(fixture, indent=2, ensure_ascii=False) + "\n"
    validate(text, fixture, raw, denylist)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(text, encoding="utf-8")
    print(f"ask-fixture: wrote {out_path} ({len(asks)} asks, {len(session['toolCalls'])} tool calls)")
    return 0


def validate(text: str, fixture: dict, raw: dict, denylist: list[str]) -> None:
    problems: list[str] = []

    def contains(value: str, label: str) -> None:
        if value and value in text:
            problems.append(f"contains the {label}")

    contains(str(Path.home()), "home path")
    contains(getpass.getuser(), "user name")
    contains(socket.gethostname(), "host name")
    if isinstance(raw.get("machine"), str):
        contains(raw["machine"], "machine name")
    if isinstance(raw.get("workspace"), str):
        contains(raw["workspace"], "workspace path")
    session_id = (raw.get("session") or {}).get("id")
    if isinstance(session_id, str):
        contains(session_id, "session id")
    if re.search(r"/home/[A-Za-z0-9_.-]+", text):
        problems.append("contains a home path")
    lower = text.lower()
    for entry in denylist:
        if entry.lower() in lower:
            problems.append(f"contains denylisted name {entry!r}")

    sha = fixture["finding"]["sha"]
    scan = text.replace(sha, "<sha>")
    for pattern, label in TOKEN_PATTERNS:
        match = pattern.search(scan)
        if match:
            problems.append(f"contains a token-like string ({label}): {match.group(0)[:12]}...")

    if problems:
        fail("fixture check failed:\n" + "\n".join(f"  - {problem}" for problem in problems))


if __name__ == "__main__":
    sys.exit(main())
