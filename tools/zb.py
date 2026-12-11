#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""zb: write, validate and locate records in a plain-file bug-bounty store."""

from __future__ import annotations

import argparse
import fcntl
import hashlib
import json
import os
import re
import secrets
import shutil
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
from datetime import UTC, date, datetime, timedelta
from html.parser import HTMLParser
from pathlib import Path, PurePosixPath

MARKER = ".zubug"
STORE_MARKER = {"version": 1, "role": "store"}
WORKSPACE_ROLE = "workspace"
DATE_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")
HUNT_DIR_RE = re.compile(r"^(\d{4}-\d{2}-\d{2})-(.+)$")
USER_AGENT = "zb/1"
H1_GRAPHQL = "https://hackerone.com/graphql"
SCOPE_MAX_SEVERITIES = {"critical", "high", "medium", "low", "informational", "none"}
FLAG_MAX_CHARS = 160
FLAGS_MAX_TOTAL_CHARS = 2000
POLICY_MAX_AGE_DAYS = 30

PROGRAM_STATES = {"open", "paused", "closed", "unknown", "ineligible"}
HUNT_STATES = {"open", "blocked", "closed-positive", "closed-negative", "closed-duplicate"}
FINDING_STATES = {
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
}
LEDGER_VERDICTS = {"finding", "rejected", "duplicate", "provisional"}
H1_STATES = {"open": "open", "paused": "paused", "disabled": "closed", "closed": "closed"}
GATE_EXIT_CODES = {"PASS": 0, "BLOCKED": 2, "RULED_OUT": 3}

LEGACY_KEYS = ("path", "state", "date_source", "batch", "notes")
SCAN_EXEMPT_KEYS = ("path", "sha256", "reason")
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
SAFE_NAME_RE = re.compile(r"[A-Za-z0-9._@/:$-]{1,100}")
LEGACY_DATE_SOURCES = {"written", "mtime", "wave"}

IMPORT_KINDS = ("platform", "vendor", "program", "hunt", "finding", "ledger", "archive")
IMPORT_LINE_KEYS = {"kind", "record", "events", "files"}
FILE_MAX_BYTES = 2 * 1024 * 1024

COMPONENT_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*$")


class ZbError(Exception):
    """A user-facing error."""


# --- time -----------------------------------------------------------------


def utc_now() -> str:
    return datetime.now(UTC).strftime("%Y-%m-%dT%H:%M:%SZ")


def parse_ts(value: str) -> datetime:
    text = str(value).strip()
    if text.endswith("Z"):
        text = text[:-1] + "+00:00"
    parsed = datetime.fromisoformat(text)
    if parsed.tzinfo is None:
        parsed = parsed.replace(tzinfo=UTC)
    return parsed.astimezone(UTC)


# --- io -------------------------------------------------------------------


def json_dumps(data) -> str:
    return json.dumps(data, indent=2, ensure_ascii=False) + "\n"


def atomic_write(path: Path, text: str) -> None:
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.parent / f".zb-tmp-{secrets.token_hex(8)}"
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o644)
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="") as handle:
            handle.write(text)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(tmp, path)
    except BaseException:
        try:
            tmp.unlink()
        except FileNotFoundError:
            pass
        raise


def append_jsonl(path: Path, record: dict) -> None:
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    line = (json.dumps(record, ensure_ascii=False) + "\n").encode("utf-8")
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o644)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        os.write(fd, line)
    finally:
        fcntl.flock(fd, fcntl.LOCK_UN)
        os.close(fd)


def read_json(path: Path):
    try:
        with open(path, "r", encoding="utf-8") as handle:
            return json.load(handle)
    except FileNotFoundError:
        raise ZbError(f"not found: {path}")
    except json.JSONDecodeError as exc:
        raise ZbError(f"{path}: invalid JSON: {exc}")
    except RecursionError:
        raise ZbError(f"{path}: JSON too deeply nested")
    except OSError as exc:
        raise ZbError(f"{path}: {os_error_text(exc)}")


def read_jsonl(path: Path) -> list[dict]:
    records: list[dict] = []
    try:
        with open(path, "r", encoding="utf-8") as handle:
            for number, line in enumerate(handle, 1):
                if not line.strip():
                    continue
                try:
                    record = json.loads(line)
                except json.JSONDecodeError as exc:
                    raise ZbError(f"{path}:{number}: invalid JSONL line: {exc}")
                if not isinstance(record, dict):
                    raise ZbError(f"{path}:{number}: JSONL line is not an object")
                records.append(record)
    except FileNotFoundError:
        return []
    return records


# --- secret scanning ------------------------------------------------------

SECRET_KEY_PARTS = (
    "password",
    "passwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "cookie",
    "session_id",
    "authorization",
    "bearer",
    "private_key",
    "otp",
)

TOKEN_START = r"(?:(?<![A-Za-z0-9])|(?<=%[0-9A-Fa-f]{2})|(?<=\\[nrt])|(?<=\\u[0-9A-Fa-f]{4}))"

SECRET_VALUE_PATTERNS = (
    re.compile(TOKEN_START + r"github_pat_[A-Za-z0-9_]{8,}"),
    re.compile(TOKEN_START + r"gh[pousr]_[A-Za-z0-9]{8,}"),
    re.compile(TOKEN_START + r"sk-[A-Za-z0-9_-]{8,}"),
    re.compile(TOKEN_START + r"sk_(?:live|test)_[A-Za-z0-9]{8,}"),
    re.compile(TOKEN_START + r"AKIA[0-9A-Z]{16}"),
    re.compile(TOKEN_START + r"xox[baprs]-[A-Za-z0-9-]{4,}"),
    re.compile(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----"),
    re.compile(r"eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}"),
)


def key_looks_secret(key) -> bool:
    normalized = re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", str(key))
    normalized = normalized.lower().replace("-", "_")
    parts = normalized.split("_")
    for pattern in SECRET_KEY_PARTS:
        if pattern in parts:
            return True
        if "_" in pattern and pattern in normalized:
            return True
    return False


def value_looks_secret(value: str) -> str | None:
    for pattern in SECRET_VALUE_PATTERNS:
        match = pattern.search(value)
        if match:
            return match.group(0)
    return None


def mask_value(value) -> str:
    text = value if isinstance(value, str) else json.dumps(value, default=str)
    return f"{repr(text[:4])[1:-1]}... ({len(text)} chars)"


def name_text(value) -> str:
    """A record ref, field name or enum name, masked when it is not shaped like one."""
    if isinstance(value, str) and SAFE_NAME_RE.fullmatch(value):
        return value
    return mask_value(value)


def path_text(value) -> str:
    text = str(value)
    return text if len(text) <= 300 and text.isprintable() else mask_value(text)


def url_text(url) -> str:
    try:
        parts = urllib.parse.urlsplit(url)
    except ValueError:
        return mask_value(url)
    if parts.scheme not in ("http", "https") or not parts.netloc:
        return mask_value(url)
    host = parts.netloc.rpartition("@")[2]
    return path_text(f"{parts.scheme}://{host}{parts.path}")


def os_error_text(exc: OSError) -> str:
    return exc.strerror or type(exc).__name__


def redact(text: str) -> str:
    for pattern in SECRET_VALUE_PATTERNS:
        text = pattern.sub(lambda match: mask_value(match.group(0)), text)
    return text


SCAN_MAX_DEPTH = 100
_NO_KEY = object()


def scan_secrets(value, location: str = "", keys: bool = True) -> list[str]:
    hits: list[str] = []
    stack: list[tuple[object, str, int, object]] = [(value, location, 0, _NO_KEY)]
    while stack:
        current, where, depth, key = stack.pop()
        if key is not _NO_KEY and keys and key_looks_secret(key):
            hits.append(f"secret-looking key: {where}")
        if depth >= SCAN_MAX_DEPTH:
            continue
        if isinstance(current, dict):
            for entry in sorted(current, key=str, reverse=True):
                child = f"{where}.{name_text(entry)}" if where else name_text(entry)
                stack.append((current[entry], child, depth + 1, entry))
        elif isinstance(current, list):
            for index in range(len(current) - 1, -1, -1):
                stack.append((current[index], f"{where}[{index}]", depth + 1, _NO_KEY))
        elif isinstance(current, str):
            found = value_looks_secret(current)
            if found:
                hits.append(
                    f"secret-looking value at {where or '<value>'}: {mask_value(found)}"
                )
    return hits


def unparsed_detail(text: str, suffix: str) -> str | None:
    def parses(chunk: str) -> bool:
        try:
            json.loads(chunk)
        except (json.JSONDecodeError, RecursionError):
            return False
        return True

    if suffix == ".json":
        return None if parses(text) else "not valid JSON; scanned as text"
    bad = [
        number
        for number, line in enumerate(text.splitlines(), 1)
        if line.strip() and not parses(line)
    ]
    if not bad:
        return None
    named = ", ".join(str(number) for number in bad[:20])
    if len(bad) > 20:
        named += f" and {len(bad) - 20} more"
    return f"invalid JSONL line(s) {named}; scanned as text"


def refuse_secrets(data) -> None:
    hits = scan_secrets(data)
    if hits:
        raise ZbError("refusing to write secret-looking data: " + "; ".join(hits[:5]))


# --- record validation ----------------------------------------------------


def check_component(kind: str, value) -> str:
    if not isinstance(value, str) or not COMPONENT_RE.match(value):
        raise ZbError(f"invalid {kind}: {mask_value(value)} (allowed: letters, digits, '.', '_', '-')")
    return value


def split_program_ref(ref) -> tuple[str, str]:
    parts = str(ref).split("/")
    if len(parts) != 2 or not all(parts):
        raise ZbError(f"invalid program ref: {mask_value(ref)} (expected platform/handle)")
    return check_component("platform", parts[0]), check_component("handle", parts[1])


def check_hunt_ref(ref) -> str:
    text = str(ref)
    if not text or "/" in text:
        raise ZbError(f"invalid hunt ref: {mask_value(ref)} (expected <date>-<slug> or a unique slug)")
    return check_component("hunt", text)


def split_finding_path(ref) -> tuple[str, str, str]:
    parts = str(ref).split("/")
    if len(parts) != 3 or not all(parts):
        raise ZbError(f"invalid finding ref: {mask_value(ref)} (expected platform/handle/slug)")
    return (
        check_component("platform", parts[0]),
        check_component("handle", parts[1]),
        check_component("slug", parts[2]),
    )


REQUIRED_KEYS = {
    "platform": ("id", "name"),
    "vendor": ("id", "name"),
    "program": ("platform", "handle", "state"),
    "hunt": ("id", "date", "state"),
    "finding": ("id", "program", "title", "state"),
}

ENUM_FIELDS = {
    "program": {"state": PROGRAM_STATES},
    "hunt": {"state": HUNT_STATES},
    "finding": {"state": FINDING_STATES},
}


def _string(value) -> bool:
    return isinstance(value, str)


def _optional_string(value) -> bool:
    return value is None or isinstance(value, str)


def _bool_or_null(value) -> bool:
    return value is None or isinstance(value, bool)


def _number_or_null(value) -> bool:
    return value is None or (isinstance(value, (int, float)) and not isinstance(value, bool))


def _list(value) -> bool:
    return isinstance(value, list)


def _dict(value) -> bool:
    return isinstance(value, dict)


def _dict_or_null(value) -> bool:
    return value is None or isinstance(value, dict)


def _string_list(value) -> bool:
    return isinstance(value, list) and all(isinstance(item, str) for item in value)


def _date_string(value) -> bool:
    return isinstance(value, str) and bool(DATE_RE.match(value))


def _date_or_datetime_or_null(value) -> bool:
    if value is None:
        return True
    if not isinstance(value, str) or not value.strip():
        return False
    text = value.strip()
    try:
        date.fromisoformat(text)
        return True
    except ValueError:
        pass
    try:
        parse_ts(text)
    except ValueError:
        return False
    return True


def validate_legacy(kind: str, legacy: dict) -> None:
    unknown = sorted(set(legacy) - set(LEGACY_KEYS))
    if unknown:
        raise ZbError(f"{kind}: unknown legacy key(s): {', '.join(map(name_text, unknown))}")
    if not isinstance(legacy.get("path"), str) or not legacy["path"]:
        raise ZbError(f"{kind}: legacy.path must be a non-empty string")
    for key in ("state", "batch", "notes"):
        if key in legacy and not _optional_string(legacy[key]):
            raise ZbError(f"{kind}: legacy.{key} must be a string or null")
    source = legacy.get("date_source")
    if source is not None and source not in LEGACY_DATE_SOURCES:
        raise ZbError(
            f"{kind}: bad legacy.date_source: {mask_value(source)} "
            f"(allowed: {', '.join(sorted(LEGACY_DATE_SOURCES))})"
        )


FIELD_TYPES = {
    "platform": {
        "url": (_optional_string, "a string or null"),
        "notes": (_optional_string, "a string or null"),
    },
    "vendor": {
        "domains": (_string_list, "a list of strings"),
        "programs": (_string_list, "a list of strings"),
    },
    "program": {
        "platform": (_string, "a string"),
        "handle": (_string, "a string"),
        "name": (_optional_string, "a string or null"),
        "vendor": (_optional_string, "a string or null"),
        "url": (_optional_string, "a string or null"),
        "policy_url": (_optional_string, "a string or null"),
        "offers_bounties": (_bool_or_null, "a boolean or null"),
        "idv_required": (_bool_or_null, "a boolean or null"),
        "paid_90d": (_number_or_null, "a number or null"),
        "scope": (_list, "a list"),
        "payout": (_dict, "an object"),
        "gate": (_dict, "an object"),
        "policy": (_dict_or_null, "an object or null"),
        "tags": (_string_list, "a list of strings"),
        "legacy": (_dict_or_null, "an object or null"),
    },
    "hunt": {
        "id": (_string, "a string"),
        "date": (_date_string, "a YYYY-MM-DD date"),
        "program": (_optional_string, "a string or null"),
        "asset": (_optional_string, "a string or null"),
        "pin": (_optional_string, "a string or null"),
        "batch": (_optional_string, "a string or null"),
        "started": (_date_or_datetime_or_null, "an ISO date, datetime or null"),
        "closed": (_date_or_datetime_or_null, "an ISO date, datetime or null"),
        "findings": (_string_list, "a list of strings"),
        "summary": (_optional_string, "a string or null"),
        "legacy": (_dict_or_null, "an object or null"),
    },
    "finding": {
        "id": (_string, "a string"),
        "program": (_string, "a string"),
        "title": (_string, "a string"),
        "hunt": (_optional_string, "a string or null"),
        "asset": (_optional_string, "a string or null"),
        "flags": (_list, "a list"),
        "legacy": (_dict_or_null, "an object or null"),
    },
}


def validate_finding_flags(entries) -> None:
    if not isinstance(entries, list):
        raise ZbError("finding: flags must be a list")
    total = 0
    for index, entry in enumerate(entries):
        if not isinstance(entry, str):
            raise ZbError(f"finding: flags[{index}] must be a string")
        if len(entry) > FLAG_MAX_CHARS:
            raise ZbError(f"finding: flags[{index}] exceeds {FLAG_MAX_CHARS} characters")
        total += len(entry)
    if total > FLAGS_MAX_TOTAL_CHARS:
        raise ZbError(f"finding: flags exceed {FLAGS_MAX_TOTAL_CHARS} characters in total")


def validate_scan_exempt(entries) -> None:
    if not isinstance(entries, list):
        raise ZbError("finding: scan_exempt must be a list")
    seen: set[str] = set()
    for index, entry in enumerate(entries):
        name = f"finding: scan_exempt[{index}]"
        if not isinstance(entry, dict) or set(entry) != set(SCAN_EXEMPT_KEYS):
            raise ZbError(f"{name} must be an object with exactly {', '.join(SCAN_EXEMPT_KEYS)}")
        if not all(isinstance(entry[key], str) and entry[key].strip() for key in SCAN_EXEMPT_KEYS):
            raise ZbError(f"{name}: {', '.join(SCAN_EXEMPT_KEYS)} must be non-empty strings")
        pure = PurePosixPath(entry["path"])
        if (
            pure.as_posix() != entry["path"]
            or len(pure.parts) < 2
            or pure.parts[0] != ".scratch"
            or ".." in pure.parts
        ):
            raise ZbError(f"{name}.path must be a normalized file path under .scratch/")
        if not SHA256_RE.match(entry["sha256"]):
            raise ZbError(f"{name}.sha256 must be 64 lowercase hex characters")
        if entry["path"] in seen:
            raise ZbError(f"{name}.path is listed twice")
        seen.add(entry["path"])


def validate_record(kind: str, data) -> None:
    if not isinstance(data, dict):
        raise ZbError(f"{kind}: record must be a JSON object")
    for key in REQUIRED_KEYS[kind]:
        value = data.get(key)
        if value is None or value == "":
            raise ZbError(f"{kind}: missing required key {key!r}")
    for field, allowed in ENUM_FIELDS.get(kind, {}).items():
        value = data.get(field)
        if value is not None and value not in allowed:
            raise ZbError(
                f"{kind}: bad enum for {field}: {mask_value(value)} (allowed: {', '.join(sorted(allowed))})"
            )
    for field, (check, expected) in FIELD_TYPES.get(kind, {}).items():
        if field in data and not check(data[field]):
            raise ZbError(f"{kind}: field {field!r} must be {expected}")
    if kind in ("program", "hunt", "finding") and isinstance(data.get("legacy"), dict):
        validate_legacy(kind, data["legacy"])
    if kind == "finding" and "scan_exempt" in data:
        validate_scan_exempt(data["scan_exempt"])
    if kind == "finding" and "flags" in data:
        validate_finding_flags(data["flags"])
    if kind == "program" and isinstance(data.get("scope"), list):
        for index, row in enumerate(data["scope"]):
            if not isinstance(row, dict):
                raise ZbError(f"program: scope[{index}] must be an object")
            if not isinstance(row.get("asset"), str) or not row.get("asset"):
                raise ZbError(f"program: scope[{index}] missing required key 'asset'")
            if "bounty" in row and row["bounty"] is not None and not isinstance(row["bounty"], bool):
                raise ZbError(f"program: scope[{index}].bounty must be a boolean or null")
            if "submission" in row and row["submission"] is not None and not isinstance(row["submission"], bool):
                raise ZbError(f"program: scope[{index}].submission must be a boolean or null")
            if "max_severity" in row and row["max_severity"] is not None and row["max_severity"] not in SCOPE_MAX_SEVERITIES:
                raise ZbError(f"program: scope[{index}].max_severity must be one of {sorted(SCOPE_MAX_SEVERITIES)} or null")
            if "payout_row" in row and row["payout_row"] is not None and not isinstance(row["payout_row"], str):
                raise ZbError(f"program: scope[{index}].payout_row must be a string or null")


def validate_ledger(record: dict) -> None:
    for key in ("ts", "target", "verdict"):
        if not record.get(key):
            raise ZbError(f"ledger: missing required key {key!r}")
    if record["verdict"] not in LEDGER_VERDICTS:
        raise ZbError(
            f"ledger: bad enum for verdict: {mask_value(record['verdict'])} "
            f"(allowed: {', '.join(sorted(LEDGER_VERDICTS))})"
        )


# --- store ----------------------------------------------------------------


def marker_data(path: Path) -> dict:
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return {}
    return data if isinstance(data, dict) else {}


def resolve_root(root_arg: str | None = None) -> Path:
    if root_arg:
        return Path(root_arg).expanduser().resolve()
    env_root = os.environ.get("ZUBUG_DATA")
    if env_root:
        return Path(env_root).expanduser().resolve()
    cwd = Path.cwd().resolve()
    for candidate in (cwd, *cwd.parents):
        marker = candidate / MARKER
        if not marker.is_file():
            continue
        data = marker_data(marker)
        if data.get("role") == WORKSPACE_ROLE:
            store = data.get("store")
            if store:
                store_path = Path(str(store)).expanduser()
                if not store_path.is_absolute():
                    store_path = candidate / store_path
                return store_path.resolve()
            continue
        return candidate
    return (Path.home() / ".local/share/zubug").resolve()


class Store:
    def __init__(self, root: Path):
        self.root = Path(root)

    def init(self) -> Path:
        self.root.mkdir(parents=True, exist_ok=True)
        marker = self.root / MARKER
        if marker.exists() and marker_data(marker).get("role") == WORKSPACE_ROLE:
            raise ZbError(f"{self.root} is a workspace, not a store")
        if not marker.exists():
            atomic_write(marker, json_dumps(STORE_MARKER))
        for name in ("platforms", "vendors", "programs", "hunts", "findings", "archive"):
            (self.root / name).mkdir(exist_ok=True)
        ledger = self.root / "ledger.jsonl"
        if not ledger.exists():
            ledger.touch()
        return self.root

    def platform_file(self, platform: str) -> Path:
        return self.root / "platforms" / f"{check_component('platform', platform)}.json"

    def vendor_file(self, vendor: str) -> Path:
        return self.root / "vendors" / f"{check_component('vendor', vendor)}.json"

    def program_dir(self, platform: str, handle: str) -> Path:
        return self.root / "programs" / check_component("platform", platform) / check_component(
            "handle", handle
        )

    def program_file(self, platform: str, handle: str) -> Path:
        return self.program_dir(platform, handle) / "program.json"

    def finding_dir(self, platform: str, handle: str, slug: str) -> Path:
        return (
            self.root
            / "findings"
            / check_component("platform", platform)
            / check_component("handle", handle)
            / check_component("slug", slug)
        )

    def ledger_file(self) -> Path:
        return self.root / "ledger.jsonl"

    def program_candidates(self, ref) -> list[Path]:
        text = str(ref)
        if "/" in text:
            platform, handle = split_program_ref(text)
            path = self.program_file(platform, handle)
            return [path] if path.is_file() else []
        handle = check_component("handle", text)
        return sorted(self.root.glob(f"programs/*/{handle}/program.json"))

    def resolve_program(self, ref) -> Path:
        candidates = self.program_candidates(ref)
        if not candidates:
            raise ZbError(f"program not found: {name_text(ref)}")
        if len(candidates) > 1:
            names = ", ".join(f"{p.parent.parent.name}/{p.parent.name}" for p in candidates)
            raise ZbError(f"ambiguous program ref '{name_text(ref)}': {names}")
        return candidates[0]

    def load_program(self, ref) -> tuple[Path, dict]:
        path = self.resolve_program(ref)
        return path, read_json(path)

    def finding_candidates(self, ref) -> list[Path]:
        text = str(ref)
        if "/" in text:
            platform, handle, slug = split_finding_path(text)
            path = self.finding_dir(platform, handle, slug) / "finding.json"
            return [path] if path.is_file() else []
        slug = check_component("slug", text)
        return sorted(self.root.glob(f"findings/*/*/{slug}/finding.json"))

    def resolve_finding(self, ref) -> Path:
        candidates = self.finding_candidates(ref)
        if not candidates:
            raise ZbError(f"finding not found: {name_text(ref)}")
        if len(candidates) > 1:
            names = ", ".join("/".join(p.parent.parts[-3:]) for p in candidates)
            raise ZbError(f"ambiguous finding ref '{name_text(ref)}': {names}")
        return candidates[0]

    def load_finding(self, ref) -> tuple[Path, dict]:
        path = self.resolve_finding(ref)
        return path, read_json(path)

    def hunt_candidates(self, ref) -> list[Path]:
        text = check_hunt_ref(ref)
        exact = self.root / "hunts" / text / "hunt.json"
        if exact.is_file():
            return [exact]
        matches: list[Path] = []
        for path in sorted((self.root / "hunts").glob("*/hunt.json")):
            match = HUNT_DIR_RE.match(path.parent.name)
            if path.parent.name == text or (match and match.group(2) == text):
                matches.append(path)
        return matches

    def resolve_hunt(self, ref) -> Path:
        candidates = self.hunt_candidates(ref)
        if not candidates:
            raise ZbError(f"hunt not found: {name_text(ref)}")
        if len(candidates) > 1:
            names = ", ".join(path.parent.name for path in candidates)
            raise ZbError(f"ambiguous hunt ref '{name_text(ref)}': {names}")
        return candidates[0]

    def hunt_path(self, ref) -> Path:
        return self.resolve_hunt(ref)

    def load_hunt(self, ref) -> tuple[Path, dict]:
        path = self.hunt_path(ref)
        return path, read_json(path)


def actor_name() -> str:
    return os.environ.get("USER") or "zb"


def append_event(
    store: Store,
    program: str | None,
    event: str,
    data: dict | None = None,
    finding: str | None = None,
) -> None:
    if not program:
        return
    platform, handle = split_program_ref(program)
    if not store.program_file(platform, handle).is_file():
        return
    record = {"ts": utc_now(), "event": event, "actor": actor_name(), "data": data or {}}
    if finding:
        record["finding"] = finding
    refuse_secrets(record)
    append_jsonl(store.program_dir(platform, handle) / "events.jsonl", record)


# --- records and assignments ---------------------------------------------


def new_program(platform: str, handle: str, **fields) -> dict:
    record = {
        "platform": platform,
        "handle": handle,
        "name": None,
        "vendor": None,
        "url": None,
        "policy_url": None,
        "state": "unknown",
        "offers_bounties": None,
        "idv_required": None,
        "paid_90d": None,
        "scope": [],
        "payout": {},
        "gate": {},
        "policy": None,
        "tags": [],
    }
    record.update(fields)
    return record


def parse_value(text: str):
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        return text


def parse_assignments(pairs) -> dict:
    result: dict = {}
    for pair in pairs:
        key, separator, raw = str(pair).partition("=")
        if not separator or not key:
            raise ZbError(f"expected key=value: {mask_value(pair)}")
        result[key] = parse_value(raw)
    return result


def apply_assignments(record: dict, assignments: dict) -> None:
    for key, value in assignments.items():
        parts = key.split(".")
        if any(not part for part in parts):
            raise ZbError(f"invalid key: {mask_value(key)}")
        target = record
        for part in parts[:-1]:
            child = target.get(part)
            if not isinstance(child, dict):
                child = {}
                target[part] = child
            target = child
        target[parts[-1]] = value


def save_json(path: Path, data: dict) -> None:
    refuse_secrets(data)
    atomic_write(path, json_dumps(data))


def print_json(data) -> None:
    print(json.dumps(data, indent=2, ensure_ascii=False))


def print_records(records: list[dict], as_json: bool, row) -> None:
    if as_json:
        print_json(records)
        return
    for record in records:
        print(row(record))


# --- network --------------------------------------------------------------


def http_request(url: str, data: bytes | None = None, content_type: str | None = None) -> str:
    headers = {"User-Agent": USER_AGENT}
    if content_type:
        headers["Content-Type"] = content_type
    try:
        request = urllib.request.Request(
            url, data=data, headers=headers, method="POST" if data is not None else "GET"
        )
        with urllib.request.urlopen(request, timeout=30) as response:
            charset = response.headers.get_content_charset() or "utf-8"
            return response.read().decode(charset, errors="replace")
    except urllib.error.HTTPError as exc:
        raise ZbError(f"HTTP {exc.code} from {url_text(url)}")
    except urllib.error.URLError as exc:
        reason = exc.reason
        detail = os_error_text(reason) if isinstance(reason, OSError) else mask_value(str(reason))
        raise ZbError(f"cannot reach {url_text(url)}: {detail}")
    except OSError as exc:
        raise ZbError(f"request to {url_text(url)} failed: {os_error_text(exc)}")
    except ValueError:
        raise ZbError(f"invalid URL: {url_text(url)}")


def http_get(url: str) -> str:
    return http_request(url)


BLOCK_TAGS = {
    "p",
    "div",
    "br",
    "li",
    "ul",
    "ol",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "tr",
    "table",
    "section",
    "article",
    "header",
    "footer",
    "pre",
    "blockquote",
    "hr",
}


class _HTMLText(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.parts: list[str] = []
        self.skip = 0

    def handle_starttag(self, tag, attrs):
        if tag in ("script", "style"):
            self.skip += 1
        elif tag in BLOCK_TAGS:
            self.parts.append("\n")

    def handle_endtag(self, tag):
        if tag in ("script", "style"):
            self.skip = max(0, self.skip - 1)
        elif tag in BLOCK_TAGS:
            self.parts.append("\n")

    def handle_data(self, data):
        if not self.skip:
            self.parts.append(data)


def html_to_text(html: str) -> str:
    parser = _HTMLText()
    parser.feed(html)
    parser.close()
    lines = [line.strip() for line in "".join(parser.parts).splitlines()]
    out: list[str] = []
    for line in lines:
        if not line and (not out or not out[-1]):
            continue
        out.append(line)
    return "\n".join(out).strip()


def _band_value(node: dict, key: str, use_range) -> object:
    value = node.get(key)
    if value is None:
        return None
    if use_range:
        return [node.get(key + "_minimum"), value]
    return value


def map_h1_payout_rows(team: dict) -> list[dict]:
    table = team.get("bounty_table") or {}
    rows: list[dict] = []
    for edge in (table.get("bounty_table_rows") or {}).get("edges") or []:
        node = (edge or {}).get("node") or {}
        use_range = bool(node.get("use_range"))
        row = {
            "name": node.get("name"),
            "use_range": use_range,
            "low": _band_value(node, "low", use_range),
            "medium": _band_value(node, "medium", use_range),
            "high": _band_value(node, "high", use_range),
            "critical": _band_value(node, "critical", use_range),
        }
        if all(row[key] is None for key in ("low", "medium", "high", "critical")):
            continue
        scope_node = node.get("structured_scope") or {}
        if scope_node.get("asset_identifier"):
            row["_scope_asset"] = scope_node["asset_identifier"]
        rows.append(row)
    return rows


def payout_row_for_scope(node: dict, rows: list[dict]) -> str | None:
    # The public API exposes no reliable scope-to-row link for multi-row
    # tables: per-scope row edges and ASM tags come back empty on sampled
    # programs, while the program page groups scopes by row. Fall back in
    # order: API link, reverse scope link, the only row, an ASM tag shared
    # with a row, then a bracketed row-name token in the instruction text
    # (any row name, not just Core/Non-Core). None means unmapped.
    linked = (node.get("bounty_table_rows") or {}).get("edges") or []
    for edge in linked:
        name = ((edge or {}).get("node") or {}).get("name")
        if any(row.get("name") == name for row in rows):
            return name
    asset = node.get("asset_identifier")
    for row in rows:
        if row.get("_scope_asset") == asset:
            return row.get("name")
    if len(rows) == 1:
        return rows[0].get("name")
    instruction = node.get("instruction") or ""
    for row in rows:
        name = row.get("name")
        if name and re.search(r"\[" + re.escape(name) + r"\]", instruction, re.I):
            return name
    return None


def map_scopes(structured, payout_rows: list[dict] | None = None) -> list[dict]:
    scopes: list[dict] = []
    edges = (structured or {}).get("edges") or []
    for edge in edges:
        node = (edge or {}).get("node") or {}
        asset = node.get("asset_identifier")
        if not asset or node.get("archived_at"):
            continue
        bounty = node.get("eligible_for_bounty")
        submission = node.get("eligible_for_submission")
        max_severity = node.get("max_severity")
        scopes.append(
            {
                "asset": asset,
                "type": node.get("asset_type"),
                "bounty": bool(bounty) if bounty is not None else None,
                "submission": bool(submission) if submission is not None else None,
                "max_severity": str(max_severity).lower() if max_severity else None,
                "payout_row": payout_row_for_scope(node, payout_rows or []),
                "instruction": node.get("instruction") or "",
            }
        )
    return scopes


def apply_h1_team(record: dict, team: dict, fetched_at: str | None = None) -> None:
    state = H1_STATES.get(str(team.get("submission_state") or "").lower())
    if state:
        record["state"] = state
    if team.get("offers_bounties") is not None:
        record["offers_bounties"] = team["offers_bounties"]
    if team.get("i_must_verify_identity_to_submit") is not None:
        record["idv_required"] = team["i_must_verify_identity_to_submit"]
    if team.get("formatted_bounties_paid_last_90_days") is not None:
        record["paid_90d"] = team["formatted_bounties_paid_last_90_days"]
    payout_rows = map_h1_payout_rows(team)
    if payout_rows:
        handle = team.get("handle") or record.get("handle")
        record["payout"] = {
            "rows": [{k: v for k, v in row.items() if not k.startswith("_")} for row in payout_rows],
            "source": f"https://hackerone.com/{handle}",
            "fetched_at": fetched_at or utc_now(),
        }
    if isinstance(team.get("structured_scopes"), dict):
        record["scope"] = map_scopes(team["structured_scopes"], payout_rows)


def fetch_h1_team(handle: str) -> dict:
    query = (
        "query { team(handle: " + json.dumps(handle) + ") { handle name submission_state "
        "offers_bounties formatted_bounties_paid_last_90_days "
        "i_must_verify_identity_to_submit policy "
        "bounty_table { bounty_table_rows(first: 20) { edges { node { name use_range "
        "low low_minimum medium medium_minimum high high_minimum critical critical_minimum "
        "structured_scope { asset_identifier } } } } } "
        "structured_scopes(first: 500) { edges { node { asset_identifier asset_type "
        "eligible_for_bounty eligible_for_submission max_severity archived_at instruction "
        "bounty_table_rows(first: 5) { edges { node { name } } } } } } } }"
    )
    body = json.dumps({"query": query}).encode("utf-8")
    raw = http_request(H1_GRAPHQL, data=body, content_type="application/json")
    try:
        payload = json.loads(raw)
    except json.JSONDecodeError:
        raise ZbError("hackerone graphql returned invalid JSON")
    if payload.get("errors"):
        first = payload["errors"][0]
        message = first.get("message") if isinstance(first, dict) else first
        raise ZbError(f"hackerone graphql error: {message}")
    team = (payload.get("data") or {}).get("team")
    if not isinstance(team, dict):
        raise ZbError(f"hackerone team not found: {handle}")
    return team


# --- commands -------------------------------------------------------------


def cmd_platform(store: Store, args) -> int:
    sub = args.platform_command
    if sub == "add":
        path = store.platform_file(args.id)
        if path.exists():
            raise ZbError(f"platform already exists: {args.id}")
        record = {"id": args.id, "name": args.name}
        if args.url is not None:
            record["url"] = args.url
        validate_record("platform", record)
        save_json(path, record)
        print(path)
    elif sub == "show":
        path = store.platform_file(args.id)
        if not path.is_file():
            raise ZbError(f"platform not found: {args.id}")
        print_json(read_json(path))
    elif sub == "list":
        records = sorted(
            (read_json(path) for path in (store.root / "platforms").glob("*.json")),
            key=lambda record: str(record.get("id", "")),
        )
        print_records(
            records,
            args.json,
            lambda record: "\t".join([str(record.get("id", "")), str(record.get("name", ""))]),
        )
    return 0


def cmd_vendor(store: Store, args) -> int:
    sub = args.vendor_command
    if sub == "add":
        path = store.vendor_file(args.id)
        if path.exists():
            raise ZbError(f"vendor already exists: {args.id}")
        record = {"id": args.id, "name": args.name, "domains": list(args.domain or []), "programs": []}
        validate_record("vendor", record)
        save_json(path, record)
        print(path)
    elif sub == "show":
        path = store.vendor_file(args.id)
        if not path.is_file():
            raise ZbError(f"vendor not found: {args.id}")
        print_json(read_json(path))
    elif sub == "set":
        path = store.vendor_file(args.id)
        if not path.is_file():
            raise ZbError(f"vendor not found: {args.id}")
        record = read_json(path)
        assignments = parse_assignments(args.kv)
        if "id" in assignments:
            raise ZbError("cannot change vendor 'id'; create a new vendor instead")
        apply_assignments(record, assignments)
        validate_record("vendor", record)
        save_json(path, record)
    elif sub == "list":
        records = sorted(
            (read_json(path) for path in (store.root / "vendors").glob("*.json")),
            key=lambda record: str(record.get("id", "")),
        )
        print_records(
            records,
            args.json,
            lambda record: "\t".join(
                [
                    str(record.get("id", "")),
                    str(record.get("name", "")),
                    ",".join(record.get("domains") or []),
                ]
            ),
        )
    return 0


def cmd_program(store: Store, args) -> int:
    sub = args.program_command
    if sub == "add":
        platform, handle = split_program_ref(args.ref)
        path = store.program_file(platform, handle)
        if path.exists():
            raise ZbError(f"program already exists: {platform}/{handle}")
        fields = {"state": args.state or "unknown"}
        if args.name is not None:
            fields["name"] = args.name
        if args.vendor is not None:
            fields["vendor"] = args.vendor
        if args.url is not None:
            fields["url"] = args.url
        if args.policy_url is not None:
            fields["policy_url"] = args.policy_url
        record = new_program(platform, handle, **fields)
        validate_record("program", record)
        save_json(path, record)
        print(path)
    elif sub == "show":
        _, record = store.load_program(args.ref)
        print_json(record)
    elif sub == "set":
        path, record = store.load_program(args.ref)
        assignments = parse_assignments(args.kv)
        for key in ("platform", "handle"):
            if key in assignments:
                raise ZbError(f"cannot change program {key!r}; create a new program instead")
        old_state = record.get("state")
        apply_assignments(record, assignments)
        validate_record("program", record)
        new_state = record.get("state")
        reason = args.reason.strip() if args.reason is not None else None
        if args.reason is not None and not reason:
            raise ZbError("--reason must not be empty")
        if new_state == "ineligible":
            if reason is None and old_state != "ineligible":
                raise ZbError("state=ineligible requires --reason TEXT")
        elif reason is not None:
            raise ZbError("--reason is only valid with state=ineligible")
        save_json(path, record)
        data = {"fields": assignments}
        if new_state != old_state:
            data["state_from"] = old_state
            data["state_to"] = new_state
        append_event(store, f"{record['platform']}/{record['handle']}", "program_set", data)
        if new_state == "ineligible" and reason is not None:
            append_event(
                store, f"{record['platform']}/{record['handle']}", "ruled_out", {"reason": reason}
            )
    elif sub == "list":
        records = [
            read_json(path) for path in sorted((store.root / "programs").glob("*/*/program.json"))
        ]
        if args.platform:
            records = [record for record in records if record.get("platform") == args.platform]
        if args.state:
            records = [record for record in records if record.get("state") == args.state]
        print_records(
            records,
            args.json,
            lambda record: "\t".join(
                [
                    f"{record.get('platform', '')}/{record.get('handle', '')}",
                    str(record.get("state", "")),
                    str(record.get("name") or ""),
                    str(record.get("vendor") or ""),
                ]
            ),
        )
    return 0


def _program_ref_matches(record_ref, wanted: str) -> bool:
    if not record_ref:
        return False
    if "/" in wanted:
        return record_ref == wanted
    return record_ref.split("/")[-1] == wanted


def link_finding(store: Store, hunt_ref, finding_ref, strict: bool = False) -> bool:
    hunt_path, hunt = store.load_hunt(hunt_ref)
    finding_path, finding = store.load_finding(finding_ref)
    if strict and hunt.get("program") != finding.get("program"):
        raise ZbError(
            f"hunt {name_text(hunt_ref)} belongs to program {name_text(hunt.get('program'))}, finding belongs to {name_text(finding.get('program'))}; refusing cross-program link"
        )
    full_ref = f"{finding['program']}/{finding['id']}"
    hunt_name = hunt_path.parent.name
    changed = False
    findings = hunt.setdefault("findings", [])
    if full_ref not in findings:
        findings.append(full_ref)
        validate_record("hunt", hunt)
        save_json(hunt_path, hunt)
        changed = True
    previous = finding.get("hunt")
    if previous and previous != hunt_name:
        try:
            previous_path, previous_hunt = store.load_hunt(previous)
        except ZbError:
            previous_path = None
        if previous_path is not None and full_ref in previous_hunt.get("findings", []):
            previous_hunt["findings"].remove(full_ref)
            save_json(previous_path, previous_hunt)
            changed = True
    stamped = False
    if not finding.get("asset") and hunt.get("asset"):
        if finding.get("program") == hunt.get("program"):
            finding["asset"] = hunt["asset"]
            stamped = True
        else:
            print(
                f"zb: warning: not stamping asset on {full_ref}: hunt program differs from finding program",
                file=sys.stderr,
            )
    if previous != hunt_name:
        finding["hunt"] = hunt_name
        validate_record("finding", finding)
        save_json(finding_path, finding)
        changed = True
    elif stamped:
        validate_record("finding", finding)
        save_json(finding_path, finding)
        changed = True
    if changed:
        append_event(
            store,
            hunt.get("program") or finding.get("program"),
            "hunt_link",
            {"hunt": hunt_name, "finding": full_ref},
            finding=finding["id"],
        )
    return changed


def cmd_hunt(store: Store, args) -> int:
    sub = args.hunt_command
    if sub == "add":
        slug = check_component("hunt", args.slug)
        hunt_date = args.date or datetime.now(UTC).strftime("%Y-%m-%d")
        try:
            date.fromisoformat(hunt_date)
        except ValueError:
            raise ZbError(f"invalid --date: {mask_value(hunt_date)} (expected YYYY-MM-DD)")
        directory = store.root / "hunts" / f"{hunt_date}-{slug}"
        path = directory / "hunt.json"
        if path.exists():
            raise ZbError(f"hunt already exists: {directory.name}")
        program_path = store.resolve_program(args.program)
        platform = program_path.parent.parent.name
        handle = program_path.parent.name
        record = {
            "id": slug,
            "date": hunt_date,
            "program": f"{platform}/{handle}",
            "asset": args.asset,
            "pin": args.pin,
            "state": args.state or "open",
            "batch": args.batch,
            "started": utc_now(),
            "closed": None,
            "findings": [],
            "summary": None,
        }
        validate_record("hunt", record)
        save_json(path, record)
        print(directory)
    elif sub == "show":
        _, record = store.load_hunt(args.ref)
        print_json(record)
    elif sub == "set":
        path, record = store.load_hunt(args.ref)
        assignments = parse_assignments(args.kv)
        for key in ("id", "date"):
            if key in assignments:
                raise ZbError(f"cannot change hunt {key!r}; create a new hunt instead")
        if "asset" in assignments and not assignments["asset"]:
            raise ZbError("cannot clear hunt 'asset'; it is the hunt's tested-asset identity")
        old_state = record.get("state")
        apply_assignments(record, assignments)
        validate_record("hunt", record)
        save_json(path, record)
        if assignments.get("asset"):
            hunt_name = path.parent.name
            for finding_ref in record.get("findings") or []:
                try:
                    finding_path, finding = store.load_finding(finding_ref)
                except ZbError:
                    print(
                        f"zb: warning: hunt asset not backfilled to {name_text(finding_ref)}: finding not found (dangling hunt.findings ref)",
                        file=sys.stderr,
                    )
                    continue
                if finding.get("asset"):
                    continue
                if finding.get("program") != record.get("program") or finding.get("hunt") != hunt_name:
                    print(
                        f"zb: warning: hunt asset not backfilled to {name_text(finding_ref)}: finding program/hunt linkage does not match this hunt",
                        file=sys.stderr,
                    )
                    continue
                finding["asset"] = record["asset"]
                validate_record("finding", finding)
                save_json(finding_path, finding)
        data = {"hunt": path.parent.name, "fields": assignments}
        if record.get("state") != old_state:
            data["state_from"] = old_state
            data["state_to"] = record.get("state")
        append_event(store, record.get("program"), "hunt_set", data)
    elif sub == "link":
        link_finding(store, args.hunt, args.finding, strict=True)
    elif sub == "list":
        records = [read_json(path) for path in sorted((store.root / "hunts").glob("*/hunt.json"))]
        if args.state:
            records = [record for record in records if record.get("state") == args.state]
        if args.program:
            records = [
                record for record in records if _program_ref_matches(record.get("program"), args.program)
            ]
        if args.batch:
            records = [record for record in records if record.get("batch") == args.batch]
        print_records(
            records,
            args.json,
            lambda record: "\t".join(
                [
                    f"{record.get('date', '')}-{record.get('id', '')}",
                    str(record.get("state", "")),
                    str(record.get("program") or ""),
                    str(record.get("batch") or ""),
                ]
            ),
        )
    return 0


# Only the user-facing files are versioned; .scratch/ and finding.json are not.
FINDING_GITIGNORE = "/*\n!/.gitignore\n!/FORM.md\n!/NOTES.md\n!/POC.mp4\n"


def finding_git_init(directory: Path) -> list[str]:
    """Make a finding directory a git repo with the whitelist .gitignore.

    Idempotent and never commits. Returns notes for the caller to print.
    """
    notes = []
    ignore = directory / ".gitignore"
    if not ignore.exists():
        atomic_write(ignore, FINDING_GITIGNORE)
        notes.append("wrote .gitignore")
    elif ignore.read_text(encoding="utf-8") != FINDING_GITIGNORE:
        notes.append("warning: .gitignore differs from the zb whitelist; left as is")
    if not (directory / ".git").exists():
        git_line(directory, "-c", "init.defaultBranch=main", "init", "-q")
        notes.append("initialized git repo")
    return notes


def cmd_finding(store: Store, args) -> int:
    sub = args.finding_command
    if sub == "new":
        platform, handle, slug = split_finding_path(args.path)
        store.resolve_program(f"{platform}/{handle}")
        directory = store.finding_dir(platform, handle, slug)
        path = directory / "finding.json"
        if path.exists():
            raise ZbError(f"finding already exists: {platform}/{handle}/{slug}")
        hunt_path = None
        hunt = None
        if args.hunt:
            hunt_path, hunt = store.load_hunt(args.hunt)
            if hunt.get("program") != f"{platform}/{handle}":
                raise ZbError(
                    f"hunt {name_text(args.hunt)} belongs to program {name_text(hunt.get('program'))}, not {platform}/{handle}"
                )
        asset = hunt.get("asset") if hunt else None
        if getattr(args, "asset", None):
            if asset and asset != args.asset:
                raise ZbError(
                    f"--asset {args.asset} conflicts with hunt asset {asset}; "
                    "pass the hunt asset or omit --asset"
                )
            asset = args.asset
        record = {
            "id": slug,
            "program": f"{platform}/{handle}",
            "title": args.title,
            "state": args.state or "provisional",
            "hunt": hunt_path.parent.name if hunt_path else None,
            "asset": asset,
            "cwe": None,
            "severity": None,
            "report_id": None,
            "duplicate_of": None,
            "submitted": None,
            "closed": None,
            "payout": None,
            "fingerprint": None,
            "flags": [],
        }
        validate_record("finding", record)
        save_json(path, record)
        atomic_write(directory / "NOTES.md", f"# {args.title}\n")
        (directory / ".scratch").mkdir(exist_ok=True)
        try:
            finding_git_init(directory)
        except ZbError as exc:
            print(
                f"warning: {exc}; run 'zb finding git-init {platform}/{handle}/{slug}' later",
                file=sys.stderr,
            )
        if hunt_path is not None:
            full_ref = f"{platform}/{handle}/{slug}"
            if full_ref not in hunt["findings"]:
                hunt["findings"].append(full_ref)
                validate_record("hunt", hunt)
                save_json(hunt_path, hunt)
        print(directory)
    elif sub == "show":
        _, record = store.load_finding(args.ref)
        print_json(record)
    elif sub == "git-init":
        path, _record = store.load_finding(args.ref)
        notes = finding_git_init(path.parent)
        for note in notes:
            print(note, file=sys.stderr if note.startswith("warning:") else sys.stdout)
        if not notes:
            print("already initialized")
    elif sub == "set":
        path, record = store.load_finding(args.ref)
        assignments = parse_assignments(args.kv)
        if "id" in assignments:
            raise ZbError("cannot change finding 'id'; create a new finding instead")
        if "program" in assignments:
            raise ZbError("cannot change finding 'program'; create a new finding instead")
        if "hunt" in assignments and assignments["hunt"]:
            _hunt_path, hunt_record = store.load_hunt(assignments["hunt"])
            if hunt_record.get("program") != record.get("program"):
                raise ZbError(
                    f"hunt {name_text(assignments['hunt'])} belongs to program {name_text(hunt_record.get('program'))}, not {name_text(record.get('program'))}"
                )
        if "asset" in assignments:
            _program_path, program_record = store.load_program(record["program"])
            scope_assets = [
                row.get("asset")
                for row in program_record.get("scope") or []
                if isinstance(row, dict)
            ]
            if assignments["asset"] not in scope_assets:
                raise ZbError(
                    f"finding asset {name_text(assignments['asset'])} is not in scope for program {name_text(record.get('program'))}"
                )
        old_state = record.get("state")
        apply_assignments(record, assignments)
        validate_record("finding", record)
        save_json(path, record)
        data = {"fields": assignments}
        if record.get("state") != old_state:
            data["state_from"] = old_state
            data["state_to"] = record.get("state")
        append_event(store, record.get("program"), "finding_set", data, finding=record["id"])
    elif sub == "list":
        records = [
            read_json(path)
            for path in sorted((store.root / "findings").glob("*/*/*/finding.json"))
        ]
        if args.program:
            records = [
                record
                for record in records
                if _program_ref_matches(record.get("program"), args.program)
            ]
        if args.state:
            records = [record for record in records if record.get("state") == args.state]
        print_records(
            records,
            args.json,
            lambda record: "\t".join(
                [
                    f"{record.get('program', '')}/{record.get('id', '')}",
                    str(record.get("state", "")),
                    str(record.get("title", "")),
                ]
            ),
        )
    return 0


LEDGER_OPTIONAL_FIELDS = (
    "component",
    "entry",
    "sink",
    "root_cause",
    "cwe",
    "impact",
    "prereqs",
    "reason",
    "program",
    "finding",
    "hunt",
    "source",
)


def cmd_ledger(store: Store, args) -> int:
    sub = args.ledger_command
    if sub == "add":
        record = {"ts": utc_now(), "target": args.target, "verdict": args.verdict}
        for field in LEDGER_OPTIONAL_FIELDS:
            value = getattr(args, field)
            if value is not None:
                record[field] = value
        if args.json_data:
            try:
                extra = json.loads(args.json_data)
            except json.JSONDecodeError as exc:
                raise ZbError(f"--json: {exc}")
            if not isinstance(extra, dict):
                raise ZbError("--json must be a JSON object")
            record.update(extra)
        validate_ledger(record)
        refuse_secrets(record)
        append_jsonl(store.ledger_file(), record)
    elif sub == "search":
        needle = args.text.lower()
        matches = []
        for record in read_jsonl(store.ledger_file()):
            if args.field:
                if args.field not in record:
                    continue
                value = record.get(args.field)
                values = [value if isinstance(value, str) else json.dumps(value, ensure_ascii=False)]
            else:
                values = [
                    value if isinstance(value, str) else json.dumps(value, ensure_ascii=False)
                    for value in record.values()
                ]
            if any(needle in str(value).lower() for value in values):
                matches.append(record)
        if args.json:
            print_json(matches)
        else:
            for record in matches:
                print(json.dumps(record, ensure_ascii=False))
    return 0


def cmd_policy(store: Store, args) -> int:
    path, record = store.load_program(args.program)
    if args.policy_command == "show":
        policy_path = path.parent / "policy.md"
        if not policy_path.is_file():
            raise ZbError(f"no policy snapshot for {record['platform']}/{record['handle']}")
        meta = record.get("policy") or {}
        print(f"path: {policy_path}")
        print(f"source: {meta.get('source', '')}")
        print(f"fetched_at: {meta.get('fetched_at', '')}")
        print(f"sha256: {meta.get('sha256', '')}")
    elif args.policy_command == "fetch":
        fetch_policy(store, path, record, args.url)
    return 0


def fetch_policy(store: Store, path: Path, record: dict, url: str | None) -> None:
    platform = record.get("platform")
    handle = record.get("handle")
    ref = f"{platform}/{handle}"
    source = url or record.get("policy_url") or ""
    try:
        team = None
        if platform == "hackerone" and not url:
            team = fetch_h1_team(handle)
            policy_text = team.get("policy") or ""
            source = f"https://hackerone.com/{handle}"
        else:
            if not source:
                raise ZbError("no policy URL: pass --url or set policy_url")
            policy_text = html_to_text(http_get(source))
        sha256 = policy_text_sha256(policy_text)
        fetched_at = utc_now()
        previous = record.get("policy") or {}
        changed = previous.get("sha256") != sha256
        front_matter = (
            "---\n"
            f"source: {source}\n"
            f"fetched_at: {fetched_at}\n"
            f"sha256: {sha256}\n"
            "---\n\n"
            f"{policy_text}\n"
        )
        atomic_write(path.parent / "policy.md", front_matter)
        record["policy"] = {"fetched_at": fetched_at, "source": source, "sha256": sha256}
        if team is not None:
            apply_h1_team(record, team, fetched_at)
        validate_record("program", record)
        save_json(path, record)
        append_event(store, ref, "policy_fetch", {"sha256": sha256, "changed": changed, "source": source})
    except (ZbError, OSError, ValueError) as exc:
        message = str(exc) or exc.__class__.__name__
        append_event(store, ref, "policy_fetch_failed", {"source": source, "error": message})
        raise ZbError(f"policy fetch failed for {ref}: {message}")
    print(f"{ref}: policy fetched ({'changed' if changed else 'unchanged'})")


def ruled_out_reason(program_dir: Path) -> str | None:
    for event in reversed(read_jsonl(program_dir / "events.jsonl")):
        if event.get("event") != "ruled_out":
            continue
        data = event.get("data")
        reason = data.get("reason") if isinstance(data, dict) else None
        reason = reason or event.get("reason")
        if reason:
            return str(reason)
    return None


def policy_text_sha256(text: str) -> str:
    normalized = text.replace("\r\n", "\n").replace("\r", "\n")
    return hashlib.sha256(normalized.encode("utf-8")).hexdigest()


def policy_snapshot_hashes(policy_path: Path) -> tuple[str | None, str | None, str | None]:
    # Writers store policy.md as frontmatter, a blank line, the policy text,
    # and one trailing newline, and hash the policy text. Reconstruction
    # drops the frontmatter, the blank line, and exactly one trailing
    # newline, then hashes newline-normalized text (CRLF-safe, matching
    # policy_text_sha256 at write time). Without frontmatter the body is
    # the whole file minus a BOM and that one trailing newline. A leading
    # BOM is ignored. The third return value is None on success, "utf8"
    # when the file is not valid UTF-8, or "unreadable" on other OSError.
    try:
        text = policy_path.read_text(encoding="utf-8")
    except UnicodeDecodeError:
        return None, None, "utf8"
    except OSError:
        return None, None, "unreadable"
    if text.startswith("\ufeff"):
        text = text[1:]
    normalized = text.replace("\r\n", "\n").replace("\r", "\n")
    lines = normalized.split("\n")
    front_sha = None
    body_text = normalized
    if lines and lines[0] == "---":
        closing = next((i for i in range(1, len(lines)) if lines[i] == "---"), None)
        if closing is not None:
            for line in lines[1:closing]:
                if line.startswith("sha256:"):
                    front_sha = line.split(":", 1)[1].strip() or None
            body_text = "\n".join(lines[closing + 1 :])
            if body_text.startswith("\n"):
                body_text = body_text[1:]
    if body_text.endswith("\n"):
        body_text = body_text[:-1]
    return front_sha, policy_text_sha256(body_text), None


def cmd_gate(store: Store, args) -> int:
    path, record = store.load_program(args.program)
    ref = f"{record['platform']}/{record['handle']}"
    if record.get("state") == "ineligible":
        reason = ruled_out_reason(path.parent) or "(no reason recorded)"
        checked_at = utc_now()
        gate_record = {"state": "ruled_out", "checked_at": checked_at}
        if getattr(args, "asset", None) is not None:
            gate_record["asset"] = args.asset
        record["gate"] = gate_record
        validate_record("program", record)
        save_json(path, record)
        append_event(store, ref, "gate_check", {"result": "RULED_OUT", "reasons": [reason]})
        if args.json:
            print_json(
                {
                    "program": ref,
                    "result": "RULED_OUT",
                    "reason": reason,
                    "checked_at": checked_at,
                }
            )
        else:
            print(f"RULED_OUT: {ref}")
            print(f"  - {reason}")
        return GATE_EXIT_CODES["RULED_OUT"]
    reasons: list[str] = []
    if record.get("state") != "open":
        state = record.get("state")
        shown = f"'{state}'" if state in PROGRAM_STATES else mask_value(state)
        reasons.append(f"state is {shown}, not 'open'")
    if record.get("offers_bounties") is not True:
        reasons.append("offers_bounties is not true")
    scope = record.get("scope") or []
    tested_asset = getattr(args, "asset", None)
    if tested_asset is not None:
        rows = [
            row
            for row in scope
            if isinstance(row, dict) and row.get("asset") == tested_asset
        ]
        if not rows:
            reasons.append(f"no scope row with asset {tested_asset!r}")
        elif not any(row.get("bounty") is True for row in rows):
            reasons.append(f"scope row for asset {tested_asset!r} does not have bounty true")
    elif not any(isinstance(row, dict) and row.get("bounty") is True for row in scope):
        reasons.append("no scope row with bounty true")
    meta = record.get("policy") or {}
    policy_path = path.parent / "policy.md"
    if not policy_path.is_file() or not meta.get("fetched_at"):
        reasons.append("no policy snapshot")
    else:
        try:
            fetched = parse_ts(meta["fetched_at"])
        except ValueError:
            reasons.append(f"invalid policy fetched_at: {mask_value(meta['fetched_at'])}")
        else:
            age = datetime.now(UTC) - fetched
            if age > timedelta(days=args.max_age_days):
                reasons.append(f"policy snapshot is older than {args.max_age_days} days")
            meta_sha = meta.get("sha256")
            stored_sha = meta_sha if isinstance(meta_sha, str) and SHA256_RE.match(meta_sha) else None
            front_sha, body_sha, snapshot_error = policy_snapshot_hashes(policy_path)
            if snapshot_error == "utf8":
                reasons.append("policy snapshot is not valid UTF-8")
            elif snapshot_error == "unreadable":
                reasons.append("policy snapshot unreadable")
            elif stored_sha is None:
                reasons.append("no recorded policy hash; refetch policy snapshot")
            elif stored_sha and front_sha and stored_sha != front_sha:
                reasons.append(
                    "policy snapshot hash mismatch: recorded hash differs from snapshot frontmatter hash"
                )
            elif front_sha and body_sha != front_sha:
                reasons.append("policy snapshot body does not match its frontmatter hash")
            elif not front_sha and stored_sha and body_sha != stored_sha:
                reasons.append("policy snapshot body does not match the recorded hash")
    result = "PASS" if not reasons else "BLOCKED"
    checked_at = utc_now()
    gate_record = {"state": result.lower(), "checked_at": checked_at}
    if tested_asset is not None:
        gate_record["asset"] = tested_asset
    record["gate"] = gate_record
    validate_record("program", record)
    save_json(path, record)
    event_data = {"result": result, "reasons": reasons}
    if tested_asset is not None:
        event_data["asset"] = tested_asset
    append_event(store, ref, "gate_check", event_data)
    if args.json:
        payload = {"program": ref, "result": result, "reasons": reasons, "checked_at": checked_at}
        if tested_asset is not None:
            payload["asset"] = tested_asset
        print_json(payload)
    else:
        print(f"{result}: {ref}")
        for reason in reasons:
            print(f"  - {reason}")
    return GATE_EXIT_CODES[result]


def team_object(payload) -> dict:
    if not isinstance(payload, dict):
        raise ZbError("expected a JSON object")
    data = payload.get("data")
    if isinstance(data, dict) and "team" in data:
        team = data.get("team")
        if not isinstance(team, dict) or not team:
            raise ZbError("no team object in data")
        return team
    if "data" in payload:
        raise ZbError("no team object in data")
    if "team" in payload:
        team = payload.get("team")
        if not isinstance(team, dict) or not team:
            raise ZbError("no team object in team")
        return team
    if not payload:
        raise ZbError("empty payload")
    return payload


def import_policy_file(store: Store, file: Path, platform: str) -> str:
    try:
        payload = json.loads(file.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        raise ZbError(f"invalid JSON: {exc}")
    team = team_object(payload)
    handle = check_component("handle", str(team.get("handle") or file.stem))
    platform = check_component("platform", platform)
    path = store.program_file(platform, handle)
    created = not path.is_file()
    record = new_program(platform, handle) if created else read_json(path)

    fields: dict = {}
    submission = team.get("submission_state")
    if submission is not None:
        fields["state"] = H1_STATES.get(str(submission).lower(), "unknown")
    if team.get("name"):
        fields["name"] = team["name"]
    if team.get("offers_bounties") is not None:
        fields["offers_bounties"] = team["offers_bounties"]
    if team.get("i_must_verify_identity_to_submit") is not None:
        fields["idv_required"] = team["i_must_verify_identity_to_submit"]
    if team.get("formatted_bounties_paid_last_90_days") is not None:
        fields["paid_90d"] = team["formatted_bounties_paid_last_90_days"]
    if isinstance(team.get("structured_scopes"), dict):
        fields["scope"] = map_scopes(team["structured_scopes"])

    policy_text = team.get("policy")
    policy_content = None
    if isinstance(policy_text, str) and policy_text.strip():
        fetched_at = datetime.fromtimestamp(file.stat().st_mtime, tz=UTC).strftime(
            "%Y-%m-%dT%H:%M:%SZ"
        )
        sha256 = policy_text_sha256(policy_text)
        fields["policy"] = {
            "fetched_at": fetched_at,
            "source": f"import:{file.name}",
            "sha256": sha256,
        }
        policy_content = (
            "---\n"
            f"source: import:{file.name}\n"
            f"fetched_at: {fetched_at}\n"
            f"sha256: {sha256}\n"
            "---\n\n"
            f"{policy_text}\n"
        )

    changed = {}
    for key, value in fields.items():
        if record.get(key) != value:
            record[key] = value
            changed[key] = value
    policy_path = path.parent / "policy.md"
    policy_changed = policy_content is not None and (
        not policy_path.is_file()
        or policy_path.read_text(encoding="utf-8") != policy_content
    )
    if not created and not changed and not policy_changed:
        return "unchanged"
    validate_record("program", record)
    save_json(path, record)
    if policy_changed:
        atomic_write(policy_path, policy_content)
    event_data = {"source": f"import:{file.name}", "fields": sorted(changed)}
    if policy_changed:
        event_data["policy_sha256"] = fields["policy"]["sha256"]
    append_event(store, f"{platform}/{handle}", "import", event_data)
    return "created" if created else "updated"


def cmd_import(store: Store, args) -> int:
    if args.import_command == "records":
        return cmd_import_records(store, args)
    directory = Path(args.dir).expanduser()
    if not directory.is_dir():
        raise ZbError(f"not a directory: {directory}")
    files = sorted(directory.glob("*.json"))
    if not files:
        raise ZbError(f"no *.json files in {directory}")
    failed = False
    for file in files:
        try:
            outcome = import_policy_file(store, file, args.platform)
        except ZbError as exc:
            print(f"{file.name}: error: {redact(str(exc))}")
            failed = True
        else:
            print(f"{file.name}: {outcome}")
    return 1 if failed else 0


# --- import records -------------------------------------------------------


def canonical_json(value) -> str:
    return json.dumps(value, sort_keys=True, ensure_ascii=False)


def import_record_path(store: Store, kind: str, record: dict) -> Path | None:
    if kind == "platform":
        return store.platform_file(check_component("platform", record["id"]))
    if kind == "vendor":
        return store.vendor_file(check_component("vendor", record["id"]))
    if kind == "program":
        platform, handle = split_program_ref(f"{record['platform']}/{record['handle']}")
        return store.program_file(platform, handle)
    if kind == "hunt":
        slug = check_component("hunt", record["id"])
        try:
            date.fromisoformat(record["date"])
        except ValueError:
            raise ZbError(f"hunt: invalid date: {mask_value(record['date'])} (expected YYYY-MM-DD)")
        return store.root / "hunts" / f"{record['date']}-{slug}" / "hunt.json"
    if kind == "finding":
        platform, handle, slug = split_finding_path(f"{record['program']}/{record['id']}")
        return store.finding_dir(platform, handle, slug) / "finding.json"
    return None


def known_program_refs(store: Store) -> set[str]:
    return {
        f"{path.parent.parent.name}/{path.parent.name}"
        for path in (store.root / "programs").glob("*/*/program.json")
    }


def known_hunt_refs(store: Store) -> set[str]:
    return {path.parent.name for path in (store.root / "hunts").glob("*/hunt.json")}


def match_program_ref(ref, refs: set[str]) -> str | None:
    text = str(ref)
    if "/" in text:
        return text if text in refs else None
    matches = sorted(item for item in refs if item.split("/")[-1] == text)
    if len(matches) > 1:
        raise ZbError(f"ambiguous program ref '{name_text(text)}': {', '.join(matches)}")
    return matches[0] if matches else None


def match_hunt_ref(ref, refs: set[str]) -> str | None:
    text = str(ref)
    if text in refs:
        return text
    matches: list[str] = []
    for item in sorted(refs):
        match = HUNT_DIR_RE.match(item)
        if match and match.group(2) == text:
            matches.append(item)
    if len(matches) > 1:
        raise ZbError(f"ambiguous hunt ref '{name_text(text)}': {', '.join(matches)}")
    return matches[0] if matches else None


def import_dest(kind: str, dest, base: Path) -> str:
    if not isinstance(dest, str) or not dest:
        raise ZbError("file destination must be a non-empty string")
    pure = PurePosixPath(dest)
    if pure.is_absolute():
        raise ZbError(f"file destination must be relative: '{path_text(dest)}'")
    if any(part in ("", ".", "..") for part in pure.parts):
        raise ZbError(f"file destination must be normalized and stay inside: '{path_text(dest)}'")
    normalized = pure.as_posix()
    if kind == "finding":
        allowed = normalized in ("FORM.md", "NOTES.md") or normalized.startswith(".scratch/")
    elif kind == "program":
        allowed = normalized in ("policy.md", "notes.md") or normalized.startswith("archive/")
    elif kind == "archive":
        allowed = True
    else:
        allowed = False
    if not allowed:
        raise ZbError(f"file destination not allowed for {kind}: '{path_text(dest)}'")
    target = base / pure
    resolved_base = base.resolve()
    for candidate in (target, target.parent):
        if candidate.exists() and not candidate.resolve().is_relative_to(resolved_base):
            raise ZbError(f"file destination escapes the record directory: '{path_text(dest)}'")
    return normalized


def import_source(raw, src_root: Path | None) -> Path:
    if not isinstance(raw, str) or not raw:
        raise ZbError("file source must be a non-empty string")
    candidate = Path(raw).expanduser()
    if candidate.is_absolute():
        source = candidate
    else:
        if src_root is None:
            raise ZbError(f"relative source '{path_text(raw)}' needs --src-root")
        source = src_root / candidate
        if not source.resolve().is_relative_to(src_root.resolve()):
            raise ZbError(f"source escapes --src-root: '{path_text(raw)}'")
    if source.is_symlink():
        raise ZbError(f"symlink source refused: '{path_text(raw)}'")
    if not source.is_file():
        raise ZbError(f"source not found or not a file: '{path_text(raw)}'")
    return source


def read_import_source(source: Path) -> dict:
    try:
        stat = source.stat()
        if stat.st_size > FILE_MAX_BYTES:
            raise ZbError(f"source larger than 2 MB: {source}")
        data = source.read_bytes()
    except OSError as exc:
        raise ZbError(f"cannot read {path_text(source)}: {os_error_text(exc)}")
    if b"\0" in data:
        raise ZbError(f"binary source refused: {source}")
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        raise ZbError(f"binary source refused: {source}")
    found = value_looks_secret(text)
    if found:
        raise ZbError(f"secret-looking value in {source}: {mask_value(found)}")
    return {
        "source": source,
        "data": data,
        "atime_ns": stat.st_atime_ns,
        "mtime_ns": stat.st_mtime_ns,
    }


def import_evidence_warnings(record, dest_rel: str, data: bytes) -> list[str]:
    if not dest_rel.startswith(".scratch/"):
        return []
    messages: list[str] = []
    suffix = PurePosixPath(dest_rel).suffix
    if suffix in (".json", ".jsonl"):
        detail = unparsed_detail(data.decode("utf-8"), suffix)
        if detail:
            messages.append(f"{path_text(dest_rel)}: {detail}")
    entries = record.get("scan_exempt") if isinstance(record, dict) else None
    for entry in entries or []:
        if entry["path"] == dest_rel and entry["sha256"] != hashlib.sha256(data).hexdigest():
            messages.append(f"stale scan_exempt: sha256 does not match {dest_rel}")
    return messages


def atomic_copy(dest: Path, data: bytes, atime_ns: int, mtime_ns: int) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.parent / f".zb-tmp-{secrets.token_hex(8)}"
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o644)
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        os.utime(tmp, ns=(atime_ns, mtime_ns))
        os.replace(tmp, dest)
    except BaseException:
        try:
            tmp.unlink()
        except FileNotFoundError:
            pass
        raise


def load_import_entries(path: Path) -> tuple[list[tuple[int, dict]], list[str]]:
    entries: list[tuple[int, dict]] = []
    errors: list[str] = []
    try:
        text = path.read_text(encoding="utf-8")
    except FileNotFoundError:
        raise ZbError(f"not found: {path}")
    except OSError as exc:
        raise ZbError(f"{path}: {os_error_text(exc)}")
    for number, line in enumerate(text.splitlines(), 1):
        if not line.strip():
            continue
        try:
            entry = json.loads(line)
        except json.JSONDecodeError as exc:
            errors.append(f"line {number}: invalid JSON: {exc}")
            continue
        if not isinstance(entry, dict):
            errors.append(f"line {number}: line is not a JSON object")
            continue
        entries.append((number, entry))
    return entries, errors


def prepare_import_entries(
    store: Store, entries: list[tuple[int, dict]], src_root: Path | None
) -> tuple[list[str], list[dict]]:
    errors: list[str] = []
    prepared: list[dict] = []
    programs = known_program_refs(store)
    hunts = known_hunt_refs(store)
    hunt_programs: dict[str, str] = {}
    seen_paths: dict[Path, int] = {}
    seen_dests: dict[Path, int] = {}
    for number, entry in entries:
        prefix = f"line {number}: "
        unknown = sorted(set(entry) - IMPORT_LINE_KEYS)
        if unknown:
            errors.append(prefix + f"unknown key(s): {', '.join(map(name_text, unknown))}")
            continue
        kind = entry.get("kind")
        if kind not in IMPORT_KINDS:
            errors.append(
                prefix + f"invalid kind: {mask_value(kind)} (allowed: {', '.join(IMPORT_KINDS)})"
            )
            continue
        item = {
            "line": number,
            "kind": kind,
            "record": None,
            "events": [],
            "files": [],
            "warnings": [],
            "path": None,
        }
        record = entry.get("record")
        if kind == "archive":
            if record is not None:
                errors.append(prefix + "archive entries take no record")
        else:
            if not isinstance(record, dict):
                errors.append(prefix + f"{kind}: record must be a JSON object")
                record = None
            else:
                try:
                    if kind == "ledger":
                        validate_ledger(record)
                    else:
                        validate_record(kind, record)
                except ZbError as exc:
                    errors.append(prefix + str(exc))
                    record = None
            if record is not None:
                for hit in scan_secrets(record):
                    errors.append(prefix + f"{kind}: {hit}")
                try:
                    item["path"] = import_record_path(store, kind, record)
                except ZbError as exc:
                    errors.append(prefix + str(exc))
                    record = None
        if record is not None and kind in ("hunt", "finding"):
            program_ref = record.get("program")
            if kind == "hunt" and program_ref:
                try:
                    found = match_program_ref(program_ref, programs)
                except ZbError as exc:
                    errors.append(prefix + f"hunt.program: {exc}")
                else:
                    if found is None:
                        errors.append(prefix + f"hunt.program not found: '{name_text(program_ref)}'")
                    elif item["path"] is not None:
                        hunt_programs[item["path"].parent.name] = found
            elif kind == "finding":
                found = None
                try:
                    found = match_program_ref(program_ref, programs)
                except ZbError as exc:
                    errors.append(prefix + f"finding.program: {exc}")
                else:
                    if found is None:
                        errors.append(prefix + f"finding.program not found: '{name_text(program_ref)}'")
                hunt_field = record.get("hunt")
                if hunt_field:
                    try:
                        hunt_found = match_hunt_ref(hunt_field, hunts)
                    except ZbError as exc:
                        errors.append(prefix + f"finding.hunt: {exc}")
                    else:
                        if hunt_found is None:
                            errors.append(prefix + f"finding.hunt not found: '{name_text(hunt_field)}'")
                        else:
                            record["hunt"] = hunt_found
                            hunt_program = hunt_programs.get(hunt_found)
                            if hunt_program is None:
                                try:
                                    _hunt_path, hunt_record = store.load_hunt(hunt_found)
                                    hunt_program = hunt_record.get("program")
                                except ZbError:
                                    hunt_program = None
                            if hunt_program and found is not None and hunt_program != found:
                                item["warnings"].append(
                                    prefix
                                    + f"finding.hunt belongs to program {hunt_program}, not {found}; imported asset dropped"
                                )
                                if record.get("asset"):
                                    record["asset"] = None
        if item["path"] is not None:
            first = seen_paths.get(item["path"])
            if first is not None:
                errors.append(
                    prefix
                    + f"duplicate record for {item['path'].relative_to(store.root)} "
                    + f"(first on line {first})"
                )
            else:
                seen_paths[item["path"]] = number
        events = entry.get("events")
        if events is not None:
            if kind != "program":
                errors.append(prefix + "events are only allowed on program entries")
            elif not isinstance(events, list):
                errors.append(prefix + "events must be a list")
            else:
                for index, event in enumerate(events):
                    if not isinstance(event, dict):
                        errors.append(prefix + f"events[{index}] must be an object")
                        continue
                    for key in ("ts", "event"):
                        if not event.get(key):
                            errors.append(
                                prefix + f"events[{index}]: missing required key {key!r}"
                            )
                    for hit in scan_secrets(event):
                        errors.append(prefix + f"events[{index}]: {hit}")
                    item["events"].append(event)
        files = entry.get("files")
        if files is not None:
            if kind == "archive":
                base = store.root / "archive"
            elif item["path"] is not None:
                base = item["path"].parent
            else:
                base = None
            if not isinstance(files, dict):
                errors.append(prefix + "files must be an object")
            elif base is None:
                errors.append(prefix + f"files are not allowed for {kind}")
            else:
                for dest, source in files.items():
                    try:
                        normalized = import_dest(kind, dest, base)
                        destination = base / PurePosixPath(normalized)
                        first = seen_dests.get(destination)
                        if first is not None:
                            raise ZbError(
                                f"duplicate file destination '{path_text(normalized)}' "
                                f"(first on line {first})"
                            )
                        if destination.exists() and not destination.is_file():
                            raise ZbError(
                                f"file destination is not a file: {destination}"
                            )
                        if destination.parent.exists() and not destination.parent.is_dir():
                            raise ZbError(
                                f"file destination parent is not a directory: {destination}"
                            )
                        info = read_import_source(import_source(source, src_root))
                    except ZbError as exc:
                        errors.append(prefix + str(exc))
                        continue
                    if kind == "finding":
                        item["warnings"].extend(
                            f"line {number}: {message}"
                            for message in import_evidence_warnings(record, normalized, info["data"])
                        )
                    seen_dests[destination] = number
                    item["files"].append(
                        {"dest": destination, "dest_rel": normalized, **info}
                    )
        item["record"] = record
        if isinstance(record, dict):
            if kind == "program" and record.get("platform") and record.get("handle"):
                programs.add(f"{record['platform']}/{record['handle']}")
            elif kind == "hunt" and item["path"] is not None:
                hunts.add(item["path"].parent.name)
        prepared.append(item)
    return errors, prepared


def ledger_identity(record: dict) -> tuple:
    if "fingerprint" in record or "ref" in record:
        return (
            "fingerprint-ref",
            canonical_json(record.get("fingerprint")),
            canonical_json(record.get("ref")),
        )
    return ("record", canonical_json(record))


def plan_events(path: Path, events: list[dict]) -> tuple[list[dict], int]:
    seen: set[str] = set()
    if path.is_file():
        for line in path.read_text(encoding="utf-8").splitlines():
            if not line.strip():
                continue
            try:
                seen.add(canonical_json(json.loads(line)))
            except json.JSONDecodeError:
                continue
    appended: list[dict] = []
    unchanged = 0
    for event in events:
        key = canonical_json(event)
        if key in seen:
            unchanged += 1
            continue
        seen.add(key)
        appended.append(event)
    return appended, unchanged


def plan_import(store: Store, prepared: list[dict], update: bool) -> dict:
    plan = {
        "kinds": {},
        "files": {"copied": 0, "unchanged": 0, "conflict": 0},
        "events": {"appended": 0, "unchanged": 0},
        "conflicts": [],
        "warnings": [message for item in prepared for message in item["warnings"]],
        "actions": [],
    }
    links: dict[str, set[str]] = {}
    for item in prepared:
        record = item["record"]
        if item["kind"] == "finding" and isinstance(record, dict) and record.get("hunt"):
            links.setdefault(record["hunt"], set()).add(
                f"{record['program']}/{record['id']}"
            )
    ledger_rows: dict[tuple, dict] = {}
    if store.ledger_file().is_file():
        for row in read_jsonl(store.ledger_file()):
            ledger_rows[ledger_identity(row)] = row
    for item in prepared:
        kind = item["kind"]
        line = item["line"]
        path = item["path"]
        record = item["record"]
        action = {
            "line": line,
            "kind": kind,
            "path": path,
            "record": record,
            "status": None,
            "events": [],
            "files": [],
            "link": None,
        }
        if kind == "hunt" and path is not None:
            extra = links.get(path.parent.name)
            if extra:
                findings = list(record.get("findings") or [])
                for ref in sorted(extra):
                    if ref not in findings:
                        findings.append(ref)
                record = {**record, "findings": findings}
                action["record"] = record
        if kind == "ledger":
            key = ledger_identity(record)
            prior = ledger_rows.get(key)
            if prior is None:
                status = "created"
                ledger_rows[key] = record
            elif canonical_json(prior) == canonical_json(record):
                status = "unchanged"
            elif update:
                status = "updated"
                ledger_rows[key] = record
            else:
                status = "conflict"
                plan["conflicts"].append(
                    f"line {line}: ledger row for '{name_text(record.get('target'))}' differs "
                    "from the store (use --update)"
                )
            action["status"] = status
        elif kind != "archive":
            existing = read_json(path) if path.is_file() else None
            if existing is None:
                status = "created"
            elif existing == record:
                status = "unchanged"
            elif update:
                status = "updated"
            else:
                status = "conflict"
                plan["conflicts"].append(
                    f"line {line}: {kind} {path.relative_to(store.root)} differs "
                    "from the store (use --update)"
                )
            action["status"] = status
            if item["events"]:
                appended, unchanged = plan_events(path.parent / "events.jsonl", item["events"])
                action["events"] = appended
                plan["events"]["appended"] += len(appended)
                plan["events"]["unchanged"] += unchanged
        if kind != "archive":
            bucket = plan["kinds"].setdefault(
                kind, {"created": 0, "updated": 0, "unchanged": 0, "conflict": 0}
            )
            bucket[action["status"]] += 1
        for file in item["files"]:
            dest = file["dest"]
            if dest.is_file():
                current = dest.read_bytes()
                if current == file["data"]:
                    status = "unchanged"
                elif update:
                    status = "copied"
                else:
                    status = "conflict"
                    plan["conflicts"].append(
                        f"line {line}: file {dest.relative_to(store.root)} differs "
                        "(use --update)"
                    )
            else:
                status = "copied"
            plan["files"][status] += 1
            action["files"].append({**file, "status": status})
        if kind == "finding" and record.get("hunt"):
            action["link"] = record["hunt"]
        plan["actions"].append(action)
    return plan


def print_import_summary(plan: dict, as_json: bool, dry_run: bool) -> None:
    if as_json:
        print_json(
            {
                "dry_run": dry_run,
                "kinds": dict(sorted(plan["kinds"].items())),
                "files": plan["files"],
                "events": plan["events"],
                "conflicts": plan["conflicts"],
                "warnings": plan["warnings"],
            }
        )
        return
    for kind, counts in sorted(plan["kinds"].items()):
        print(
            f"{kind}: {counts['created']} created, {counts['updated']} updated, "
            f"{counts['unchanged']} unchanged, {counts['conflict']} conflict"
        )
    files = plan["files"]
    print(
        f"files: {files['copied']} copied, {files['unchanged']} unchanged, "
        f"{files['conflict']} conflict"
    )
    print(
        f"events: {plan['events']['appended']} appended, "
        f"{plan['events']['unchanged']} unchanged"
    )
    if dry_run:
        print("dry run: nothing written")


def apply_import_plan(store: Store, plan: dict) -> None:
    for action in plan["actions"]:
        kind = action["kind"]
        path = action["path"]
        status = action["status"]
        if kind == "ledger":
            if status in ("created", "updated"):
                append_jsonl(store.ledger_file(), action["record"])
        elif path is not None and status in ("created", "updated"):
            save_json(path, action["record"])
        for event in action["events"]:
            append_jsonl(path.parent / "events.jsonl", event)
        for file in action["files"]:
            if file["status"] == "copied":
                atomic_copy(file["dest"], file["data"], file["atime_ns"], file["mtime_ns"])
        if action["link"]:
            record = action["record"]
            link_finding(store, action["link"], f"{record['program']}/{record['id']}")


def cmd_import_records(store: Store, args) -> int:
    path = Path(args.file).expanduser()
    src_root = Path(args.src_root).expanduser().resolve() if args.src_root else None
    if src_root is not None and not src_root.is_dir():
        raise ZbError(f"not a directory: {src_root}")
    entries, errors = load_import_entries(path)
    prepared_errors, prepared = prepare_import_entries(store, entries, src_root)
    errors.extend(prepared_errors)
    errors = [redact(message) for message in errors]
    if errors:
        if args.json:
            print_json({"errors": errors, "written": False})
        else:
            for message in errors:
                print(message, file=sys.stderr)
            print(
                f"import aborted: {len(errors)} error(s); nothing written",
                file=sys.stderr,
            )
        return 1
    plan = plan_import(store, prepared, args.update)
    print_import_summary(plan, args.json, args.dry_run)
    if not args.json:
        for message in plan["warnings"]:
            print(f"WARN {message}", file=sys.stderr)
    if plan["conflicts"]:
        if not args.json:
            for message in plan["conflicts"]:
                print(message, file=sys.stderr)
        return 1
    if args.dry_run:
        return 0
    apply_import_plan(store, plan)
    return 0


# --- config ---------------------------------------------------------------

CONFIG_KEYS = ("payout_gate",)


def default_config() -> dict:
    return {"workspace": None, "payout_gate": None, "installed": None, "releases": []}


def config_path(store: Store) -> Path:
    return store.root / "config.json"


def load_config(store: Store) -> dict:
    path = config_path(store)
    config = default_config()
    if not path.is_file():
        return config
    data = read_json(path)
    if not isinstance(data, dict):
        raise ZbError(f"{path}: config must be a JSON object")
    config.update(data)
    return config


def save_config(store: Store, config: dict) -> None:
    atomic_write(config_path(store), json_dumps(config))


def config_problems(config) -> list[str]:
    if not isinstance(config, dict):
        return ["config.json: must be a JSON object"]
    problems: list[str] = []
    workspace = config.get("workspace")
    if workspace is not None and not isinstance(workspace, str):
        problems.append("config.json: workspace must be a string or null")
    payout = config.get("payout_gate")
    if payout is not None and not isinstance(payout, str):
        problems.append("config.json: payout_gate must be a string or null")
    installed = config.get("installed")
    if installed is not None:
        if not isinstance(installed, dict):
            problems.append("config.json: installed must be an object or null")
        else:
            for key in ("release", "commit", "at"):
                if not isinstance(installed.get(key), str) or not installed.get(key):
                    problems.append(f"config.json: installed.{key} must be a non-empty string")
            if not isinstance(installed.get("dirty"), bool):
                problems.append("config.json: installed.dirty must be a boolean")
    releases = config.get("releases", [])
    if not isinstance(releases, list):
        problems.append("config.json: releases must be a list")
    else:
        for index, entry in enumerate(releases):
            if not isinstance(entry, dict) or not isinstance(entry.get("release"), str):
                problems.append(
                    f"config.json: releases[{index}] must be an object with a release string"
                )
    return problems


def cmd_config(store: Store, args) -> int:
    config = load_config(store)
    if args.config_command == "show":
        print_json(config)
        return 0
    for pair in args.kv:
        key, separator, raw = str(pair).partition("=")
        if not separator or not key:
            raise ZbError(f"expected key=value: {mask_value(pair)}")
        if key == "workspace":
            raise ZbError("workspace is managed by zb install and zb workspace move")
        if key not in CONFIG_KEYS:
            raise ZbError(f"cannot set '{name_text(key)}'; editable keys: {', '.join(CONFIG_KEYS)}")
        value = parse_value(raw)
        if key == "payout_gate" and value is not None and not isinstance(value, str):
            value = str(value)
        config[key] = value
    save_config(store, config)
    return 0


# --- install --------------------------------------------------------------

WORKSPACE_LINKS = (
    ("AGENTS.md", "AGENTS.md"),
    (".opencode/agents", "agents"),
    (".opencode/commands", "commands"),
    (".opencode/plugins", "plugins"),
    (".agents/skills", "skills"),
)


def git_line(repo: Path, *args: str) -> str:
    try:
        result = subprocess.run(
            ["git", "-C", str(repo), *args],
            capture_output=True,
            text=True,
            check=False,
        )
    except FileNotFoundError:
        raise ZbError("git is not installed")
    if result.returncode != 0:
        message = result.stderr.strip() or result.stdout.strip()
        raise ZbError(f"git {' '.join(args)} failed in {repo}: {message}")
    return result.stdout.strip()


def repo_path(explicit: str | None) -> Path | None:
    candidate = (
        Path(explicit).expanduser().resolve()
        if explicit
        else Path(__file__).resolve().parent.parent
    )
    return candidate if (candidate / "configs").is_dir() else None


def find_repo(explicit: str | None) -> Path:
    repo = repo_path(explicit)
    if repo is None:
        raise ZbError("no repo with configs/ found; pass --repo PATH")
    return repo


def repo_dirty(repo: Path) -> bool:
    return bool(git_line(repo, "status", "--porcelain", "--", "configs", "tools/zb.py").strip())


def resolve_cache(cache_arg: str | None) -> Path:
    if cache_arg:
        return Path(cache_arg).expanduser().resolve()
    env_cache = os.environ.get("ZUBUG_CACHE")
    if env_cache:
        return Path(env_cache).expanduser().resolve()
    return (Path.home() / ".cache/zubug").resolve()


def render_text(data: bytes, values: dict[str, str]) -> bytes | None:
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        return None
    for key, value in values.items():
        text = text.replace("{{" + key + "}}", value)
    return text.encode("utf-8")


def copy_config_tree(source: Path, target: Path, values: dict[str, str]) -> int:
    count = 0
    for path in sorted(source.rglob("*")):
        destination = target / path.relative_to(source)
        if path.is_dir():
            destination.mkdir(parents=True, exist_ok=True)
        elif path.is_file():
            destination.parent.mkdir(parents=True, exist_ok=True)
            data = path.read_bytes()
            rendered = render_text(data, values)
            destination.write_bytes(rendered if rendered is not None else data)
            shutil.copymode(path, destination)
            count += 1
    return count


def make_read_only(root: Path) -> None:
    for path in [root, *root.rglob("*")]:
        try:
            mode = path.lstat().st_mode
        except OSError:
            continue
        os.chmod(path, mode & ~0o222)


def swap_current(store: Store, release: str) -> None:
    configs = store.root / "configs"
    configs.mkdir(parents=True, exist_ok=True)
    current = configs / "current"
    if current.exists() and not current.is_symlink():
        raise ZbError(f"{current} exists and is not a symlink")
    temporary = configs / f".current-{secrets.token_hex(6)}"
    os.symlink(os.path.join("releases", release), temporary)
    os.replace(temporary, current)


def workspace_links(store: Store, workspace: Path) -> dict[Path, Path]:
    current = store.root / "configs" / "current"
    return {workspace / link: current / target for link, target in WORKSPACE_LINKS}


def paths_overlap(first: Path, second: Path) -> bool:
    first = first.resolve()
    second = second.resolve()
    return first == second or first in second.parents or second in first.parents


def check_workspace_targets(workspace: Path, store_root: Path) -> None:
    if paths_overlap(workspace, store_root):
        raise ZbError(f"workspace {workspace} overlaps the store {store_root}")
    for relative, _target in WORKSPACE_LINKS:
        path = workspace / relative
        if path.is_symlink() or not path.exists():
            continue
        raise ZbError(f"refusing to replace {path}: exists and is not a symlink")
    marker = workspace / ".zubug"
    if not marker.exists():
        return
    if not marker.is_file():
        raise ZbError(f"refusing to replace {marker}: it is not a file")
    data = marker_data(marker)
    if data.get("role") != WORKSPACE_ROLE:
        raise ZbError(f"refusing to overwrite {marker}: it is not a workspace marker")
    store_field = data.get("store")
    if store_field and Path(str(store_field)).expanduser().resolve() != store_root.resolve():
        raise ZbError(f"{workspace} is a workspace for {path_text(store_field)}, not {store_root}")


def resolve_install_workspace(store: Store, config: dict, dir_arg: str | None) -> Path:
    pointer = config.get("workspace")
    if dir_arg is None:
        if not pointer:
            raise ZbError("first install needs a workspace directory: zb install DIR")
        workspace = Path(pointer).expanduser()
        if workspace.exists() and not workspace.is_dir():
            raise ZbError(f"workspace is not a directory: {workspace}")
        check_workspace_targets(workspace, store.root)
        if workspace.is_dir() and any(workspace.iterdir()):
            marker = workspace / ".zubug"
            data = marker_data(marker) if marker.is_file() else {}
            if data.get("role") != WORKSPACE_ROLE:
                raise ZbError(
                    f"{workspace} is not empty and has no workspace marker; "
                    "pass it as DIR to adopt it or run zb workspace move"
                )
        return workspace.resolve()
    given = Path(dir_arg).expanduser().resolve()
    if pointer and given != Path(pointer).expanduser().resolve():
        raise ZbError(
            f"workspace is already {pointer}; to change it run: zb workspace move {dir_arg}"
        )
    if given.exists():
        if not given.is_dir():
            raise ZbError(f"workspace path is not a directory: {given}")
        if not pointer and any(given.iterdir()):
            raise ZbError(f"workspace directory must be empty: {given}")
    check_workspace_targets(given, store.root)
    return given


def ensure_workspace(store: Store, workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for link, target in workspace_links(store, workspace).items():
        link.parent.mkdir(parents=True, exist_ok=True)
        if link.is_symlink():
            temporary = link.parent / f".zb-link-{secrets.token_hex(6)}"
            os.symlink(target, temporary)
            os.replace(temporary, link)
        elif link.exists():
            raise ZbError(f"refusing to replace {link}: exists and is not a symlink")
        else:
            os.symlink(target, link)
    atomic_write(
        workspace / ".zubug", json_dumps({"role": WORKSPACE_ROLE, "store": str(store.root)})
    )


def rerender_release(store: Store, old: str | None, new: str) -> int:
    current = store.root / "configs" / "current"
    if not current.exists() or not old or old == new:
        return 0
    pattern = re.compile(re.escape(old) + r"(?![A-Za-z0-9._-])")
    changed = 0
    for path in sorted(current.resolve().rglob("*")):
        if not path.is_file():
            continue
        data = path.read_bytes()
        try:
            text = data.decode("utf-8")
        except UnicodeDecodeError:
            continue
        updated = pattern.sub(new, text)
        if updated == text:
            continue
        mode = path.stat().st_mode
        os.chmod(path, mode | 0o200)
        try:
            path.write_bytes(updated.encode("utf-8"))
        finally:
            os.chmod(path, mode)
        changed += 1
    return changed


def link_zb_binary(store: Store) -> str | None:
    target = store.root / "configs" / "current" / "bin" / "zb"
    link = Path.home() / ".local" / "bin" / "zb"
    try:
        link.parent.mkdir(parents=True, exist_ok=True)
    except OSError as exc:
        return f"cannot create {link.parent}: {exc}"
    if link.is_symlink():
        resolved = Path(os.path.realpath(link))
        if resolved == Path(os.path.realpath(target)):
            return None
        releases = store.root / "configs" / "releases"
        if not link.exists() or resolved.is_relative_to(releases):
            link.unlink()
            os.symlink(target, link)
            return None
        return f"{link} points elsewhere ({os.readlink(link)}); leaving it"
    if link.exists():
        return f"{link} exists; leaving it"
    os.symlink(target, link)
    return None


def install_rollback(store: Store, config: dict) -> int:
    releases = config.get("releases") or []
    installed = config.get("installed") or {}
    current = installed.get("release")
    ids = [item.get("release") for item in releases if isinstance(item, dict)]
    if not current or current not in ids:
        raise ZbError("no recorded release to roll back from")
    index = ids.index(current)
    if index == 0:
        raise ZbError(f"no release before {current}")
    previous = releases[index - 1]
    swap_current(store, previous["release"])
    workspace = config.get("workspace")
    if workspace and isinstance(previous, dict):
        rerender_release(store, previous.get("workspace"), str(workspace))
        previous["workspace"] = str(workspace)
        for relative, target in WORKSPACE_LINKS:
            link = Path(str(workspace)).expanduser() / relative
            if not (store.root / "configs" / "current" / target).exists() and link.is_symlink():
                link.unlink()
    config["installed"] = previous
    save_config(store, config)
    print(f"release:   {previous['release']}")
    print(f"commit:    {previous.get('commit', '')}")
    return 0


def maybe_reexec_install(store: Store) -> None:
    # An install started from an older release binary repairs workspace
    # links with that binary's (older) link list. When the binary that ran
    # this install lives under configs/releases and is not the release just
    # installed, re-exec the new binary once so its link list wins.
    if os.environ.get("ZUBUG_INSTALL_REEXEC"):
        return
    new_zb = store.root / "configs" / "current" / "bin" / "zb"
    if not new_zb.is_file():
        return
    releases = (store.root / "configs" / "releases").resolve()
    current_zb = Path(os.path.realpath(new_zb))
    invoked = Path(os.path.realpath(sys.argv[0]))
    if invoked == current_zb or releases not in invoked.parents:
        return
    env = dict(os.environ)
    env["ZUBUG_INSTALL_REEXEC"] = "1"
    try:
        os.execvpe(str(new_zb), [str(new_zb), *sys.argv[1:]], env)
    except OSError:
        return


def cmd_install(store: Store, args) -> int:
    config = load_config(store)
    if args.rollback:
        return install_rollback(store, config)
    repo = find_repo(args.repo)
    dirty = repo_dirty(repo)
    if dirty and not args.allow_dirty:
        raise ZbError(
            "repo has uncommitted changes under configs/ or tools/zb.py; "
            "commit them or pass --allow-dirty"
        )
    workspace = resolve_install_workspace(store, config, args.dir)
    cache = resolve_cache(args.cache)
    commit = git_line(repo, "rev-parse", "HEAD")
    short = git_line(repo, "rev-parse", "--short", "HEAD")
    stamp = datetime.now(UTC).strftime("%Y%m%dT%H%M%S")
    release = f"{stamp}-{short}" + ("-dirty" if dirty else "")
    releases_dir = store.root / "configs" / "releases"
    final = releases_dir / release
    if final.exists():
        raise ZbError(f"release already exists: {release}")
    store.init()
    staging = store.root / "configs" / f".staging-{release}"
    staging.mkdir(parents=True)
    try:
        values = {
            "ZUBUG_DATA": str(store.root),
            "ZUBUG_CACHE": str(cache),
            "ZUBUG_WORKSPACE": str(workspace),
        }
        source_zb = repo / "tools" / "zb.py"
        if not source_zb.is_file():
            raise ZbError(f"{source_zb}: missing; --repo must contain tools/zb.py")
        files = copy_config_tree(repo / "configs", staging, values)
        bin_dir = staging / "bin"
        bin_dir.mkdir()
        target = bin_dir / "zb"
        shutil.copyfile(source_zb, target)
        target.chmod(0o755)
        files += 1
        releases_dir.mkdir(parents=True, exist_ok=True)
        os.rename(staging, final)
    except BaseException:
        shutil.rmtree(staging, ignore_errors=True)
        raise
    make_read_only(final)
    swap_current(store, release)
    ensure_workspace(store, workspace)
    warning = link_zb_binary(store)
    if warning:
        print(f"zb: warning: {warning}", file=sys.stderr)
    entry = {"release": release, "commit": commit, "dirty": dirty, "at": utc_now()}
    entry["workspace"] = str(workspace)
    config["installed"] = entry
    config["releases"] = [
        item for item in config.get("releases") or [] if item.get("release") != release
    ] + [entry]
    config["workspace"] = str(workspace)
    save_config(store, config)
    print(f"release:   {release}")
    print(f"commit:    {commit}{' (dirty)' if dirty else ''}")
    print(f"workspace: {workspace}")
    print(f"files:     {files}")
    maybe_reexec_install(store)
    return 0


def rendered_workspace_problems(store: Store, config: dict, repo: Path) -> list[str]:
    current = store.root / "configs" / "current"
    workspace = config.get("workspace")
    if not workspace or not current.is_dir():
        return []
    problems: list[str] = []
    for template in sorted((repo / "configs").rglob("*")):
        if not template.is_file():
            continue
        try:
            text = template.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        if "{{ZUBUG_WORKSPACE}}" not in text:
            continue
        target = current / template.relative_to(repo / "configs")
        if not target.is_file():
            problems.append(f"{target}: missing rendered file")
            continue
        rendered = target.read_text(encoding="utf-8", errors="replace")
        if str(workspace) not in rendered:
            problems.append(f"{target}: does not name workspace {workspace}")
    return problems


def workspace_problems(store: Store, config: dict, repo_arg: str | None) -> tuple[list[str], list[str]]:
    errors: list[str] = []
    warnings: list[str] = []
    pointer = config.get("workspace")
    if not pointer:
        errors.append("workspace pointer is not set (run zb install DIR)")
        return errors, warnings
    workspace = Path(str(pointer)).expanduser()
    if not workspace.is_dir():
        errors.append(f"workspace does not exist: {workspace}")
        return errors, warnings
    for link, target in workspace_links(store, workspace).items():
        if not target.exists():
            continue
        if not link.is_symlink():
            errors.append(f"{link}: missing or not a symlink")
        elif not link.exists():
            errors.append(f"{link}: broken symlink")
        elif link.resolve() != target.resolve():
            errors.append(f"{link}: points to {os.readlink(link)}, expected {target}")
    marker = workspace / ".zubug"
    if not marker.is_file():
        errors.append(f"{marker}: missing")
    else:
        data = marker_data(marker)
        store_field = str(data.get("store") or "")
        if data.get("role") != WORKSPACE_ROLE:
            errors.append(f"{marker}: role is {mask_value(data.get('role'))}, expected {WORKSPACE_ROLE!r}")
        elif not store_field:
            errors.append(f"{marker}: store is empty")
        elif Path(store_field).expanduser().resolve() != store.root.resolve():
            errors.append(f"{marker}: store is '{path_text(store_field)}', expected '{store.root}'")
    installed = config.get("installed") or {}
    current = store.root / "configs" / "current"
    if not current.is_symlink() or not current.exists():
        errors.append(f"{current}: missing or broken")
    repo = find_repo(repo_arg) if repo_arg else repo_path(None)
    if repo is not None:
        if installed.get("commit"):
            try:
                head = git_line(repo, "rev-parse", "HEAD")
            except ZbError:
                head = None
            if head and installed["commit"] != head:
                errors.append(
                    f"installed release commit {name_text(installed['commit'][:12])} != repo HEAD {head[:12]}"
                )
        errors.extend(rendered_workspace_problems(store, config, repo))
    if installed.get("dirty"):
        warnings.append("installed release was built from a dirty tree")
    return errors, warnings


def cmd_workspace(store: Store, args) -> int:
    config = load_config(store)
    sub = args.workspace_command
    if sub == "show":
        installed = config.get("installed") or {}
        print(f"workspace: {config.get('workspace') or '(none)'}")
        print(f"store:     {store.root}")
        print(f"release:   {installed.get('release') or '(none)'}")
        return 0
    if sub == "check":
        errors, warnings = workspace_problems(store, config, args.repo)
        for message in warnings:
            print(f"WARN {message}")
        for message in errors:
            print(f"ERROR {message}")
        print(f"workspace: {len(errors)} errors, {len(warnings)} warnings")
        return 1 if errors else 0
    if not (store.root / "configs" / "current").exists():
        raise ZbError("nothing installed; run zb install first")
    old = config.get("workspace")
    target = Path(args.dir).expanduser().resolve()
    if target.exists():
        if not target.is_dir():
            raise ZbError(f"not a directory: {target}")
        if any(target.iterdir()):
            raise ZbError(f"workspace directory must be empty: {target}")
    check_workspace_targets(target, store.root)
    ensure_workspace(store, target)
    rerender_release(store, old, str(target))
    installed = config.get("installed") or {}
    for entry in config.get("releases") or []:
        if isinstance(entry, dict) and entry.get("release") == installed.get("release"):
            entry["workspace"] = str(target)
    config["workspace"] = str(target)
    save_config(store, config)
    print(f"workspace: {target}")
    if old:
        print(f"old workspace left in place: {old}")
    return 0


# --- status ---------------------------------------------------------------


def record_date(value) -> date | None:
    if not value:
        return None
    try:
        return date.fromisoformat(str(value)[:10])
    except ValueError:
        return None


def cmd_status(store: Store, args) -> int:
    config = load_config(store)
    since = None
    if args.since:
        try:
            since = date.fromisoformat(args.since)
        except ValueError:
            raise ZbError(f"invalid --since date: {mask_value(args.since)} (expected YYYY-MM-DD)")
    hunts = [read_json(path) for path in sorted((store.root / "hunts").glob("*/hunt.json"))]
    findings = [
        read_json(path) for path in sorted((store.root / "findings").glob("*/*/*/finding.json"))
    ]
    programs = [
        read_json(path) for path in sorted((store.root / "programs").glob("*/*/program.json"))
    ]
    open_hunts = [hunt for hunt in hunts if hunt.get("state") == "open"]
    blocked_hunts = [hunt for hunt in hunts if hunt.get("state") == "blocked"]
    ineligible = [program for program in programs if program.get("state") == "ineligible"]
    by_state: dict[str, list[dict]] = {}
    for finding in findings:
        by_state.setdefault(str(finding.get("state") or "unknown"), []).append(finding)
    submitted = [
        finding
        for finding in findings
        if (when := record_date(finding.get("submitted"))) and (since is None or when >= since)
    ]
    resolved = [
        finding
        for finding in findings
        if (when := record_date(finding.get("closed"))) and (since is None or when >= since)
    ]
    attention: list[dict] = []
    now = datetime.now(UTC)
    for program in programs:
        if program.get("state") == "ineligible":
            continue
        gate = program.get("gate") or {}
        checked = gate.get("checked_at")
        reason = None
        if gate.get("state") == "blocked":
            reason = "gate BLOCKED"
        elif not checked:
            reason = "no gate check"
        else:
            try:
                age = now - parse_ts(checked)
            except ValueError:
                reason = "invalid gate checked_at"
            else:
                if age > timedelta(days=POLICY_MAX_AGE_DAYS):
                    reason = f"gate check older than {POLICY_MAX_AGE_DAYS} days"
        if reason:
            attention.append(
                {
                    "program": f"{program.get('platform')}/{program.get('handle')}",
                    "reason": reason,
                    "checked_at": checked,
                }
            )
    if args.json:
        print_json(
            {
                "store": str(store.root),
                "workspace": config.get("workspace"),
                "payout_gate": config.get("payout_gate"),
                "hunts": {"open": open_hunts, "blocked": blocked_hunts},
                "findings": {
                    "by_state": {key: len(value) for key, value in sorted(by_state.items())}
                },
                "submitted": submitted,
                "resolved": resolved,
                "since": args.since,
                "ineligible_programs": len(ineligible),
                "programs_needing_attention": attention,
            }
        )
        return 0
    print(f"store: {store.root}")
    print(f"workspace: {config.get('workspace') or '(none)'}")
    print(f"payout gate: {config.get('payout_gate') or '(none)'}")
    print(f"hunts: {len(open_hunts)} open, {len(blocked_hunts)} blocked")
    for hunt in open_hunts + blocked_hunts:
        print(
            f"  {hunt.get('date')}-{hunt.get('id')}  {hunt.get('state')}  "
            f"{hunt.get('program') or ''}"
        )
    print(f"findings: {len(findings)}")
    for state, records in sorted(by_state.items()):
        print(f"  {state}: {len(records)}")
    label = f"since {args.since}" if args.since else "all time"
    print(f"submitted/resolved ({label}): {len(submitted)} submitted, {len(resolved)} resolved")
    for finding in submitted:
        print(f"  {finding.get('program')}/{finding.get('id')}  submitted {finding.get('submitted')}")
    for finding in resolved:
        print(f"  {finding.get('program')}/{finding.get('id')}  resolved {finding.get('closed')}")
    print(f"ineligible programs: {len(ineligible)}")
    print(f"programs needing attention: {len(attention)}")
    for item in attention:
        print(f"  {item['program']}: {item['reason']} ({item['checked_at'] or 'never'})")
    return 0


# --- doctor ---------------------------------------------------------------


def record_kind(root: Path, path: Path) -> str | None:
    try:
        parts = path.relative_to(root).parts
    except ValueError:
        return None
    if len(parts) == 2 and parts[0] == "platforms" and parts[1].endswith(".json"):
        return "platform"
    if len(parts) == 2 and parts[0] == "vendors" and parts[1].endswith(".json"):
        return "vendor"
    if len(parts) == 4 and parts[0] == "programs" and parts[3] == "program.json":
        return "program"
    if len(parts) == 3 and parts[0] == "hunts" and parts[2] == "hunt.json":
        return "hunt"
    if len(parts) == 5 and parts[0] == "findings" and parts[4] == "finding.json":
        return "finding"
    return None


def dangling_refs(store: Store, kind: str, record: dict) -> list[str]:
    problems: list[str] = []
    if kind == "program":
        vendor = record.get("vendor")
        if vendor:
            try:
                if not store.vendor_file(vendor).is_file():
                    problems.append(f"dangling ref: program.vendor '{name_text(vendor)}'")
            except ZbError:
                problems.append(f"dangling ref: program.vendor '{name_text(vendor)}'")
    elif kind == "vendor":
        for ref in record.get("programs") or []:
            try:
                store.resolve_program(ref)
            except ZbError as exc:
                problems.append(f"dangling ref: vendor.programs '{name_text(ref)}' ({exc})")
    elif kind == "hunt":
        program = record.get("program")
        if program:
            try:
                store.resolve_program(program)
            except ZbError as exc:
                problems.append(f"dangling ref: hunt.program '{name_text(program)}' ({exc})")
        for ref in record.get("findings") or []:
            try:
                store.resolve_finding(ref)
            except ZbError as exc:
                problems.append(f"dangling ref: hunt.findings '{name_text(ref)}' ({exc})")
    elif kind == "finding":
        program = record.get("program") or ""
        try:
            store.resolve_program(program)
        except ZbError:
            problems.append(f"dangling ref: finding.program '{name_text(program)}'")
        hunt = record.get("hunt")
        if hunt:
            try:
                store.load_hunt(hunt)
            except ZbError:
                problems.append(f"dangling ref: finding.hunt '{name_text(hunt)}'")
    return problems


def _doctor_report(errors: list[str], warnings: list[str], args) -> int:
    errors = [redact(message) for message in errors]
    warnings = [redact(message) for message in warnings]
    if args.json:
        print_json({"errors": errors, "warnings": warnings})
    else:
        for message in errors:
            print(f"ERROR {message}")
        for message in warnings:
            print(f"WARN {message}")
        print(f"doctor: {len(errors)} errors, {len(warnings)} warnings")
    return 1 if errors else 0


def finding_scratch_path(root: Path, path: Path) -> bool:
    try:
        parts = path.relative_to(root).parts
    except ValueError:
        return False
    return len(parts) > 5 and parts[0] == "findings" and parts[4] == ".scratch"


def load_scan_exemptions(root: Path) -> dict[Path, str]:
    exemptions: dict[Path, str] = {}
    for finding_json in sorted((root / "findings").glob("*/*/*/finding.json")):
        try:
            entries = read_json(finding_json)["scan_exempt"]
            validate_scan_exempt(entries)
        except (ZbError, KeyError, TypeError, UnicodeDecodeError):
            continue
        for entry in entries:
            exemptions[finding_json.parent / entry["path"]] = entry["sha256"]
    return exemptions


def program_policy_path(root: Path, path: Path) -> bool:
    try:
        parts = path.relative_to(root).parts
    except ValueError:
        return False
    return len(parts) == 4 and parts[0] == "programs" and parts[3] == "policy.md"


def warn_uv_missing(warnings: list[str]) -> None:
    if shutil.which("uv") is None:
        warnings.append(
            "uv: not found on PATH; zb's uv shebang cannot start in shells "
            "without it (see docs/zb.md Install and workspace)"
        )


def cmd_doctor(store: Store, args) -> int:
    root = store.root
    errors: list[str] = []
    warnings: list[str] = []
    if not root.exists():
        errors.append(f"store root does not exist: {root}")
        return _doctor_report(errors, warnings, args)
    archive = root / "archive"

    def rel(path: Path) -> str:
        try:
            return str(path.relative_to(root))
        except ValueError:
            return str(path)

    marker_path = root / MARKER
    if not marker_path.is_file():
        errors.append(f"{MARKER}: missing store marker")
    else:
        marker = marker_data(marker_path)
        role = marker.get("role")
        if role == WORKSPACE_ROLE:
            errors.append(f"{MARKER}: is a workspace marker, not a store marker")
        elif role not in (None, "store"):
            errors.append(f"{MARKER}: unknown role {mask_value(role)}")

    warn_uv_missing(warnings)

    for program_path in sorted(root.glob("programs/*/*/program.json")):
        if not program_path.is_file():
            continue
        try:
            program = read_json(program_path)
        except (ZbError, UnicodeDecodeError):
            continue
        if (
            program.get("state") == "open"
            and program.get("offers_bounties") is True
            and not program.get("payout")
        ):
            warnings.append(
                f"{rel(program_path)}: payout band not recorded; "
                "refresh the snapshot (zb policy fetch)"
            )

    for policy_path in sorted(root.glob("programs/*/*/policy.md")):
        if not policy_path.is_file():
            continue
        front_sha, body_sha, problem = policy_snapshot_hashes(policy_path)
        if problem:
            errors.append(f"{rel(policy_path)}: policy snapshot {problem}")
        elif front_sha and front_sha != body_sha:
            errors.append(
                f"{rel(policy_path)}: frontmatter sha256 does not match the policy body; "
                "refresh the snapshot (zb policy fetch)"
            )

    for path in sorted(root.rglob("*")):
        if path.name.startswith(".zb-tmp-"):
            errors.append(f"{rel(path)}: leftover temp file")

    exemptions = load_scan_exemptions(root)
    for path, digest in sorted(exemptions.items()):
        if not path.is_file():
            warnings.append(f"{rel(path)}: stale scan_exempt: file not found")

    def key_check(path: Path) -> tuple[bool, str | None]:
        expected = exemptions.get(path)
        if expected is None:
            return True, None
        if hashlib.sha256(path.read_bytes()).hexdigest() == expected:
            return False, None
        return True, f"{rel(path)}: stale scan_exempt: sha256 no longer matches the file"

    def scan_unparsed_evidence(path: Path) -> bool:
        if not finding_scratch_path(root, path):
            return False
        text = path.read_bytes().decode("utf-8", errors="replace")
        detail = unparsed_detail(text, ".json")
        if not detail:
            return False
        warnings.append(f"{rel(path)}: {detail}")
        found = value_looks_secret(text)
        if found:
            errors.append(f"{rel(path)}: secret-looking value: {mask_value(found)}")
        stale = key_check(path)[1]
        if stale:
            warnings.append(stale)
        return True

    for path in sorted(root.rglob("*.json")):
        if not path.is_file() or scan_unparsed_evidence(path):
            continue
        archived = archive in path.parents
        target = warnings if archived else errors
        try:
            data = read_json(path)
        except UnicodeDecodeError:
            target.append(f"{rel(path)}: not valid UTF-8")
            continue
        except ZbError as exc:
            target.append(str(exc))
            continue
        if not archived:
            kind = record_kind(root, path)
            if kind:
                try:
                    validate_record(kind, data)
                except ZbError as exc:
                    errors.append(f"{rel(path)}: {exc}")
                for problem in dangling_refs(store, kind, data):
                    errors.append(f"{rel(path)}: {problem}")
        check_keys, stale = key_check(path)
        hits = scan_secrets(data, keys=check_keys)
        for hit in hits:
            target.append(f"{rel(path)}: {hit}")
        if stale:
            (target if hits else warnings).append(stale)

    for path in sorted(root.rglob("*.jsonl")):
        if not path.is_file():
            continue
        archived = archive in path.parents
        target = warnings if archived else errors
        evidence = finding_scratch_path(root, path)
        try:
            text = path.read_text(encoding="utf-8", errors="replace" if evidence else "strict")
        except OSError as exc:
            target.append(f"{rel(path)}: {exc}")
            continue
        lines = text.splitlines()
        unparsed = unparsed_detail(text, ".jsonl") if evidence else None
        if unparsed:
            warnings.append(f"{rel(path)}: {unparsed}")
        check_keys, stale = key_check(path)
        found_hits = False
        for number, line in enumerate(lines, 1):
            if not line.strip():
                continue
            try:
                record = json.loads(line)
            except json.JSONDecodeError as exc:
                if not evidence:
                    target.append(f"{rel(path)}:{number}: invalid JSONL line: {exc}")
                    continue
                found = value_looks_secret(line)
                if found:
                    found_hits = True
                    target.append(f"{rel(path)}:{number}: secret-looking value: {mask_value(found)}")
                continue
            if not unparsed and not isinstance(record, dict):
                target.append(f"{rel(path)}:{number}: JSONL line is not an object")
                continue
            if not archived and not unparsed:
                if path.name == "events.jsonl":
                    for key in ("ts", "event"):
                        if not record.get(key):
                            errors.append(f"{rel(path)}:{number}: missing required key {key!r}")
                if path.name == "ledger.jsonl":
                    for key in ("ts", "target", "verdict"):
                        if not record.get(key):
                            errors.append(f"{rel(path)}:{number}: missing required key {key!r}")
                    verdict = record.get("verdict")
                    if verdict and verdict not in LEDGER_VERDICTS:
                        errors.append(f"{rel(path)}:{number}: bad enum for verdict: {mask_value(verdict)}")
            for hit in scan_secrets(record, keys=check_keys):
                found_hits = True
                target.append(f"{rel(path)}:{number}: {hit}")
        if stale:
            (target if found_hits else warnings).append(stale)

    for path in sorted(root.rglob("*.md")):
        if not path.is_file():
            continue
        if path.name == "policy.md" and program_policy_path(root, path):
            continue
        archived = archive in path.parents
        target = warnings if archived else errors
        try:
            text = path.read_text(encoding="utf-8")
        except OSError as exc:
            target.append(f"{rel(path)}: {exc}")
            continue
        found = value_looks_secret(text)
        if found:
            target.append(f"{rel(path)}: secret-looking value: {mask_value(found)}")

    for finding_json in sorted((root / "findings").glob("*/*/*/finding.json")):
        directory = finding_json.parent
        poc = directory / "POC.mp4"
        if poc.is_symlink() and not poc.exists():
            errors.append(f"{rel(poc)}: broken symlink")
        allowed = {"finding.json", "FORM.md", "NOTES.md", "POC.mp4", ".scratch", ".git", ".gitignore"}
        for entry in sorted(directory.iterdir()):
            if entry.name not in allowed:
                warnings.append(f"{rel(entry)}: unexpected entry in finding directory")

    for program_json in sorted((root / "programs").glob("*/*/program.json")):
        directory = program_json.parent
        try:
            record = read_json(program_json)
        except ZbError:
            continue
        if not (directory / "policy.md").is_file():
            warnings.append(f"{rel(directory)}: no policy.md")
        meta = record.get("policy") or {}
        fetched = meta.get("fetched_at")
        if fetched:
            try:
                age = datetime.now(UTC) - parse_ts(fetched)
            except ValueError:
                warnings.append(f"{rel(directory)}: invalid policy fetched_at {mask_value(fetched)}")
            else:
                if age > timedelta(days=POLICY_MAX_AGE_DAYS):
                    warnings.append(f"{rel(directory)}: policy snapshot is older than {POLICY_MAX_AGE_DAYS} days")

    config_data = None
    if (root / "config.json").is_file():
        try:
            config_data = read_json(root / "config.json")
        except ZbError as exc:
            errors.append(str(exc))
        else:
            errors.extend(config_problems(config_data))

    configs_dir = root / "configs"
    releases_dir = configs_dir / "releases"
    current = configs_dir / "current"
    if current.is_symlink():
        if not current.exists():
            errors.append("configs/current: broken symlink")
        elif isinstance(config_data, dict):
            installed = config_data.get("installed")
            release_id = installed.get("release") if isinstance(installed, dict) else None
            if release_id and current.resolve().name != release_id:
                errors.append(
                    f"configs/current: points to {current.resolve().name}, "
                    f"config says {name_text(release_id)}"
                )
    elif current.exists():
        errors.append("configs/current: not a symlink")
    elif releases_dir.is_dir() and any(releases_dir.iterdir()):
        errors.append("configs/current: missing")
    if releases_dir.is_dir():
        for release in sorted(releases_dir.iterdir()):
            if release.name.startswith(".staging-"):
                errors.append(f"{rel(release)}: leftover staging directory")
                continue
            if not release.is_dir():
                errors.append(f"{rel(release)}: unexpected entry in configs/releases")
                continue
            writable = 0
            for path in [release, *release.rglob("*")]:
                try:
                    if path.lstat().st_mode & 0o222:
                        writable += 1
                except OSError:
                    continue
            if writable:
                errors.append(f"{rel(release)}: release is writable ({writable} entries)")

    workspace = (config_data or {}).get("workspace")
    if not workspace:
        warnings.append("no workspace configured")
    else:
        ws = Path(str(workspace)).expanduser()
        if not ws.is_dir():
            errors.append(f"workspace: {ws} does not exist")
        else:
            for link, target in workspace_links(store, ws).items():
                if not link.is_symlink():
                    errors.append(f"workspace: {link}: missing or not a symlink")
                elif not link.exists():
                    errors.append(f"workspace: {link}: broken symlink")
                elif link.resolve() != target.resolve():
                    errors.append(f"workspace: {link}: points elsewhere")
            marker = ws / ".zubug"
            if not marker.is_file():
                errors.append(f"workspace: {marker}: missing")
            else:
                data = marker_data(marker)
                store_field = str(data.get("store") or "")
                if data.get("role") != WORKSPACE_ROLE:
                    errors.append(f"workspace: {marker}: bad role {mask_value(data.get('role'))}")
                elif not store_field:
                    errors.append(f"workspace: {marker}: store is empty")
                elif Path(store_field).expanduser().resolve() != root.resolve():
                    errors.append(f"workspace: {marker}: store does not match {root}")

    return _doctor_report(errors, warnings, args)


def cmd_path(store: Store, args) -> int:
    if args.program:
        path = store.resolve_program(args.program).parent
    elif args.vendor:
        path = store.vendor_file(args.vendor)
    elif args.platform:
        path = store.platform_file(args.platform)
    elif args.hunt:
        path = store.load_hunt(args.hunt)[0].parent
    elif args.finding:
        path = store.resolve_finding(args.finding).parent
    elif args.ledger:
        path = store.ledger_file()
    else:
        path = store.root
    if not path.exists():
        raise ZbError(f"path does not exist: {path}")
    print(path.resolve())
    return 0


# --- cli ------------------------------------------------------------------


ARGPARSE_ECHOES = (
    re.compile(r"(invalid \w+ value: )(.*)()$", re.DOTALL),
    re.compile(r"(invalid choice: )(.*?)( \(choose from .*)$", re.DOTALL),
    re.compile(r"(ambiguous option: )(.*)( could match .*)$", re.DOTALL),
    re.compile(r"(ignored explicit argument )(.*)()$", re.DOTALL),
    re.compile(r"(unrecognized arguments: )(.*)()$", re.DOTALL),
)
OPTION_NAMES_RE = re.compile(r"--[a-z][a-z0-9-]{0,30}( --[a-z][a-z0-9-]{0,30})*")


class ZbParser(argparse.ArgumentParser):
    def error(self, message):
        for pattern in ARGPARSE_ECHOES:
            match = pattern.search(message)
            if not match:
                continue
            head, value, tail = match.groups()
            if not OPTION_NAMES_RE.fullmatch(value):
                value = mask_value(value.strip("'\""))
            message = message[: match.start()] + head + value + tail
            break
        super().error(message)


def add_root_option(parser: argparse.ArgumentParser) -> None:
    parser.add_argument(
        "--root",
        metavar="PATH",
        help="store root (default: $ZUBUG_DATA or the nearest .zubug marker)",
    )
    for action in parser._actions:
        if isinstance(action, argparse._SubParsersAction):
            for child in action.choices.values():
                add_root_option(child)


def build_parser() -> argparse.ArgumentParser:
    parser = ZbParser(
        prog="zb",
        description="Write, validate and locate records in a plain-file bug-bounty store.",
    )
    sub = parser.add_subparsers(dest="command", required=True)

    sub.add_parser("init", help="create the store layout")

    path = sub.add_parser("path", help="print a store path")
    group = path.add_mutually_exclusive_group()
    group.add_argument("--program")
    group.add_argument("--vendor")
    group.add_argument("--platform")
    group.add_argument("--hunt")
    group.add_argument("--finding")
    group.add_argument("--ledger", action="store_true")

    platform = sub.add_parser("platform", help="platform records")
    psub = platform.add_subparsers(dest="platform_command", required=True)
    padd = psub.add_parser("add")
    padd.add_argument("id")
    padd.add_argument("--name", required=True)
    padd.add_argument("--url")
    pshow = psub.add_parser("show")
    pshow.add_argument("id")
    plist = psub.add_parser("list")
    plist.add_argument("--json", action="store_true")

    vendor = sub.add_parser("vendor", help="vendor records")
    vsub = vendor.add_subparsers(dest="vendor_command", required=True)
    vadd = vsub.add_parser("add")
    vadd.add_argument("id")
    vadd.add_argument("--name", required=True)
    vadd.add_argument("--domain", action="append", default=[])
    vshow = vsub.add_parser("show")
    vshow.add_argument("id")
    vset = vsub.add_parser("set")
    vset.add_argument("id")
    vset.add_argument("kv", nargs="+")
    vlist = vsub.add_parser("list")
    vlist.add_argument("--json", action="store_true")

    program = sub.add_parser("program", help="program records")
    prsub = program.add_subparsers(dest="program_command", required=True)
    pradd = prsub.add_parser("add")
    pradd.add_argument("ref")
    pradd.add_argument("--name")
    pradd.add_argument("--vendor")
    pradd.add_argument("--url")
    pradd.add_argument("--policy-url")
    pradd.add_argument("--state")
    prshow = prsub.add_parser("show")
    prshow.add_argument("ref")
    prset = prsub.add_parser("set")
    prset.add_argument("ref")
    prset.add_argument("kv", nargs="+")
    prset.add_argument("--reason")
    prlist = prsub.add_parser("list")
    prlist.add_argument("--platform")
    prlist.add_argument("--state")
    prlist.add_argument("--json", action="store_true")

    hunt = sub.add_parser("hunt", help="hunt records")
    hsub = hunt.add_subparsers(dest="hunt_command", required=True)
    hadd = hsub.add_parser("add")
    hadd.add_argument("slug")
    hadd.add_argument("--program", required=True)
    hadd.add_argument("--date")
    hadd.add_argument("--batch")
    hadd.add_argument("--asset")
    hadd.add_argument("--pin")
    hadd.add_argument("--state")
    hshow = hsub.add_parser("show")
    hshow.add_argument("ref")
    hset = hsub.add_parser("set")
    hset.add_argument("ref")
    hset.add_argument("kv", nargs="+")
    hlink = hsub.add_parser("link")
    hlink.add_argument("hunt")
    hlink.add_argument("finding")
    hlist = hsub.add_parser("list")
    hlist.add_argument("--state")
    hlist.add_argument("--program")
    hlist.add_argument("--batch")
    hlist.add_argument("--json", action="store_true")

    finding = sub.add_parser("finding", help="finding records")
    fsub = finding.add_subparsers(dest="finding_command", required=True)
    fnew = fsub.add_parser("new")
    fnew.add_argument("path")
    fnew.add_argument("--title", required=True)
    fnew.add_argument("--hunt")
    fnew.add_argument("--state")
    fnew.add_argument("--asset")
    fshow = fsub.add_parser("show")
    fshow.add_argument("ref")
    fgit = fsub.add_parser("git-init", help="git repo tracking FORM.md, NOTES.md and POC.mp4")
    fgit.add_argument("ref")
    fset = fsub.add_parser("set")
    fset.add_argument("ref")
    fset.add_argument("kv", nargs="+")
    flist = fsub.add_parser("list")
    flist.add_argument("--program")
    flist.add_argument("--state")
    flist.add_argument("--json", action="store_true")

    ledger = sub.add_parser("ledger", help="append-only fingerprint ledger")
    lsub = ledger.add_subparsers(dest="ledger_command", required=True)
    ladd = lsub.add_parser("add")
    ladd.add_argument("--target", required=True)
    ladd.add_argument("--verdict", required=True)
    for field in LEDGER_OPTIONAL_FIELDS:
        ladd.add_argument("--" + field.replace("_", "-"), dest=field)
    ladd.add_argument("--json", dest="json_data", metavar="JSON")
    lsearch = lsub.add_parser("search")
    lsearch.add_argument("text")
    lsearch.add_argument("--field")
    lsearch.add_argument("--json", action="store_true")

    policy = sub.add_parser("policy", help="policy snapshots")
    posub = policy.add_subparsers(dest="policy_command", required=True)
    poshow = posub.add_parser("show")
    poshow.add_argument("program")
    pofetch = posub.add_parser("fetch")
    pofetch.add_argument("program")
    pofetch.add_argument("--url")

    gate = sub.add_parser("gate", help="eligibility gate")
    gsub = gate.add_subparsers(dest="gate_command", required=True)
    gcheck = gsub.add_parser("check")
    gcheck.add_argument("program")
    gcheck.add_argument("--json", action="store_true")
    gcheck.add_argument("--asset")
    gcheck.add_argument("--max-age-days", type=int, default=POLICY_MAX_AGE_DAYS)

    imp = sub.add_parser("import", help="import existing data")
    isub = imp.add_subparsers(dest="import_command", required=True)
    ipolicies = isub.add_parser("policies")
    ipolicies.add_argument("dir")
    ipolicies.add_argument("--platform", default="hackerone")
    irecords = isub.add_parser("records")
    irecords.add_argument("file")
    irecords.add_argument("--dry-run", action="store_true")
    irecords.add_argument("--update", action="store_true")
    irecords.add_argument("--src-root")
    irecords.add_argument("--json", action="store_true")

    doctor = sub.add_parser("doctor", help="validate the store")
    doctor.add_argument("--json", action="store_true")

    config = sub.add_parser("config", help="store configuration")
    cfgsub = config.add_subparsers(dest="config_command", required=True)
    cfgsub.add_parser("show")
    cfgset = cfgsub.add_parser("set")
    cfgset.add_argument("kv", nargs="+")

    status = sub.add_parser("status", help="store overview")
    status.add_argument("--since")
    status.add_argument("--json", action="store_true")

    install = sub.add_parser("install", help="install configs into the workspace")
    install.add_argument("dir", nargs="?")
    install.add_argument("--repo")
    install.add_argument("--allow-dirty", action="store_true")
    install.add_argument("--rollback", action="store_true")
    install.add_argument("--cache")

    workspace = sub.add_parser("workspace", help="workspace links")
    wsub = workspace.add_subparsers(dest="workspace_command", required=True)
    wsub.add_parser("show")
    wcheck = wsub.add_parser("check")
    wcheck.add_argument("--repo")
    wmove = wsub.add_parser("move")
    wmove.add_argument("dir")

    add_root_option(parser)
    return parser


def main(argv: list[str] | None = None) -> int:
    argv = list(sys.argv[1:] if argv is None else argv)
    root_arg = None
    cleaned: list[str] = []
    index = 0
    while index < len(argv):
        item = argv[index]
        if item == "--root":
            if index + 1 >= len(argv):
                print("zb: --root needs a value", file=sys.stderr)
                return 2
            root_arg = argv[index + 1]
            index += 2
            continue
        if item.startswith("--root="):
            root_arg = item.split("=", 1)[1]
            index += 1
            continue
        cleaned.append(item)
        index += 1
    args = build_parser().parse_args(cleaned)
    store = Store(resolve_root(root_arg))
    try:
        if args.command == "init":
            print(store.init())
            return 0
        if args.command == "path":
            return cmd_path(store, args)
        if args.command == "platform":
            return cmd_platform(store, args)
        if args.command == "vendor":
            return cmd_vendor(store, args)
        if args.command == "program":
            return cmd_program(store, args)
        if args.command == "hunt":
            return cmd_hunt(store, args)
        if args.command == "finding":
            return cmd_finding(store, args)
        if args.command == "ledger":
            return cmd_ledger(store, args)
        if args.command == "policy":
            return cmd_policy(store, args)
        if args.command == "gate":
            return cmd_gate(store, args)
        if args.command == "import":
            return cmd_import(store, args)
        if args.command == "doctor":
            return cmd_doctor(store, args)
        if args.command == "config":
            return cmd_config(store, args)
        if args.command == "status":
            return cmd_status(store, args)
        if args.command == "install":
            return cmd_install(store, args)
        if args.command == "workspace":
            return cmd_workspace(store, args)
        raise ZbError(f"unknown command: {args.command}")
    except ZbError as exc:
        print(f"zb: {redact(str(exc))}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())