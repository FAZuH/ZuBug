#!/usr/bin/env python3
"""Regenerate the findings index table from package README frontmatter."""

from __future__ import annotations

import argparse
import difflib
import re
import sys
from pathlib import Path

BEGIN = "<!-- findings-index:begin -->"
END = "<!-- findings-index:end -->"
PROVIDERS = {"hackerone": "HackerOne", "bugcrowd": "Bugcrowd"}
KEY_LINE = re.compile(r"^([A-Za-z0-9_-]+):\s*(.*)$")
TITLE_PREFIX = re.compile(r"^\d+:\s*")


class ToolError(Exception):
    pass


def read_text(path: Path) -> str:
    with open(path, "r", encoding="utf-8", newline="") as handle:
        return handle.read()


def write_text(path: Path, text: str) -> None:
    with open(path, "w", encoding="utf-8", newline="") as handle:
        handle.write(text)


def unquote(value: str) -> str:
    if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
        return value[1:-1]
    return value


def parse_package(path: Path) -> tuple[dict[str, str], str]:
    lines = read_text(path).splitlines()
    if not lines or lines[0].strip() != "---":
        raise ToolError(f"{path}: missing YAML frontmatter (first line must be '---')")

    meta: dict[str, str] = {}
    body_start = None
    for number, line in enumerate(lines[1:], start=2):
        if line.strip() == "---":
            body_start = number
            break
        match = KEY_LINE.match(line)
        if not match:
            raise ToolError(f"{path}:{number}: invalid frontmatter line: {line!r}")
        meta[match.group(1)] = unquote(match.group(2).strip())
    if body_start is None:
        raise ToolError(f"{path}: frontmatter is not closed with '---'")

    for key in ("state", "program"):
        if not meta.get(key):
            raise ToolError(f"{path}: missing required frontmatter key {key!r}")

    title = None
    for line in lines[body_start:]:
        if line.startswith("# "):
            title = line[2:].strip()
            break
    if title is None:
        raise ToolError(f"{path}: missing '# ' title")
    return meta, TITLE_PREFIX.sub("", title)


def escape_cell(value: str) -> str:
    return value.replace("|", "\\|")


def format_id(value: str) -> str:
    if value.isdigit():
        return f"#{value}"
    return f"`{value[:8]}`"


def with_id(label: str, value: str | None) -> str:
    if not value:
        return f"`{label}`"
    return f"`{label}` ({format_id(value)})"


def format_state(meta: dict[str, str]) -> str:
    state = meta["state"]
    if state == "duplicate":
        return with_id("duplicate", meta.get("duplicate_of") or meta.get("report"))
    if state == "not-applicable":
        return with_id("not applicable", meta.get("report"))
    if state == "submitted":
        return with_id("submitted", meta.get("report"))
    if state == "parked":
        draft = meta.get("draft")
        return f"`parked` (draft {format_id(draft)})" if draft else "`parked`"
    if state == "blocked":
        draft = meta.get("draft", "")
        return f"`blocked` (draft #{draft})" if draft.isdigit() else "`blocked`"
    if state == "provisional":
        return "`provisional`"
    return f"`{escape_cell(state)}`"


def format_program(program: str) -> str:
    provider, separator, slug = program.partition("/")
    if not separator:
        return f"`{escape_cell(program)}`"
    display = PROVIDERS.get(provider.lower()) or provider.title()
    return f"{display} `{escape_cell(slug)}`"


def generate_table(root: Path) -> str:
    findings = root / "findings"
    if not findings.is_dir():
        raise ToolError(f"{findings}: findings directory not found")
    packages = sorted(
        findings.glob("*/*/README.md"),
        # Published index orders by package number, not by status-group path.
        key=lambda path: (path.parent.name, path.relative_to(findings).as_posix()),
    )
    rows = []
    for package in packages:
        meta, title = parse_package(package)
        directory = package.parent.relative_to(findings).as_posix() + "/"
        rows.append(
            f"| `{escape_cell(directory)}` | {format_state(meta)} | "
            f"{format_program(meta['program'])} | {escape_cell(title)} |"
        )
    header = ["| Directory | State | Program | What it is |", "|---|---|---|---|"]
    return "\n".join(header + rows) + "\n"


def find_region(text: str, path: Path) -> tuple[int, int]:
    starts = [match.start() for match in re.finditer(re.escape(BEGIN), text)]
    ends = [match.start() for match in re.finditer(re.escape(END), text)]
    if len(starts) != 1:
        raise ToolError(f"{path}: expected exactly one {BEGIN}, found {len(starts)}")
    if len(ends) != 1:
        raise ToolError(f"{path}: expected exactly one {END}, found {len(ends)}")
    if ends[0] < starts[0]:
        raise ToolError(f"{path}: {END} appears before {BEGIN}")
    start = starts[0] + len(BEGIN)
    if text.startswith("\r\n", start):
        start += 2
    elif text.startswith("\n", start):
        start += 1
    return start, ends[0]


def unified_diff(current: str, generated: str, index: Path) -> str:
    return "".join(
        difflib.unified_diff(
            current.splitlines(keepends=True),
            generated.splitlines(keepends=True),
            fromfile=f"{index} (current)",
            tofile="generated",
        )
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="verify the index matches; read-only")
    mode.add_argument("--write", action="store_true", help="replace the index region")
    parser.add_argument(
        "--root",
        default=str(Path(__file__).resolve().parent.parent),
        help="repository root containing findings/ (default: script parent)",
    )
    parser.add_argument(
        "--index",
        help="index markdown path (default: <root>/findings/README.md)",
    )
    args = parser.parse_args(argv)

    root = Path(args.root).resolve()
    index = Path(args.index) if args.index else root / "findings" / "README.md"
    try:
        generated = generate_table(root)
        text = read_text(index)
        start, end = find_region(text, index)
        current = text[start:end]
        if args.check:
            if current == generated:
                return 0
            sys.stdout.write(unified_diff(current, generated, index))
            return 1
        write_text(index, text[:start] + generated + text[end:])
        return 0
    except ToolError as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    except (OSError, UnicodeError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
