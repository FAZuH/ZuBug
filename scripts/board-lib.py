#!/usr/bin/env python3
"""The pinned copy of the board lib in the ZuBug plugin (stdlib only).

  board-lib.py check            fetch the pinned commit and compare names and contents
  board-lib.py update <commit>  replace the copy and the pin
"""

from __future__ import annotations

import argparse
import io
import json
import re
import shutil
import sys
import tarfile
import urllib.error
import urllib.request
from pathlib import Path

PLUGIN = "configs/plugins/zubug"
PIN = f"{PLUGIN}/lib.json"
COPY = f"{PLUGIN}/lib"
COMMIT_RE = re.compile(r"^[0-9a-f]{40}$")


class LibError(Exception):
    pass


def read_pin(root: Path) -> dict:
    try:
        pin = json.loads((root / PIN).read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise LibError(f"cannot read {PIN}: {error}") from error
    if not all(isinstance(pin.get(key), str) for key in ("repo", "path", "commit")):
        raise LibError(f"{PIN} needs repo, path and commit")
    return pin


def files_in(archive: bytes, path: str) -> dict[str, bytes]:
    """The files under `path` of a GitHub tarball, whose entries sit in one top folder."""
    found = {}
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
        for member in tar.getmembers():
            name = member.name.partition("/")[2]
            if not name.startswith(path + "/") or member.isdir():
                continue
            relative = name[len(path) + 1 :]
            if not member.isfile() or ".." in relative.split("/"):
                raise LibError(f"{name} is not a plain file")
            found[relative] = tar.extractfile(member).read()
    if not found:
        raise LibError(f"the commit has no files under {path}")
    return found


def fetch(repo: str, path: str, commit: str) -> dict[str, bytes]:
    if not COMMIT_RE.fullmatch(commit):
        raise LibError(f"not a full commit id: {commit}")
    url = f"https://codeload.github.com/{repo}/tar.gz/{commit}"
    try:
        with urllib.request.urlopen(url, timeout=60) as response:
            archive = response.read()
    except (urllib.error.URLError, TimeoutError) as error:
        raise LibError(f"cannot fetch {url}: {error}") from error
    return files_in(archive, path)


def copied(root: Path) -> dict[str, bytes]:
    base = root / COPY
    return {
        file.relative_to(base).as_posix(): file.read_bytes()
        for file in sorted(base.rglob("*"))
        if file.is_file()
    }


def differences(want: dict[str, bytes], have: dict[str, bytes]) -> list[str]:
    errors = [f"{COPY}/{name}: missing" for name in sorted(want.keys() - have.keys())]
    errors += [f"{COPY}/{name}: not in the pinned commit" for name in sorted(have.keys() - want.keys())]
    errors += [f"{COPY}/{name}: differs" for name in sorted(want.keys() & have.keys()) if want[name] != have[name]]
    return errors


def check(root: Path) -> None:
    pin = read_pin(root)
    errors = differences(fetch(pin["repo"], pin["path"], pin["commit"]), copied(root))
    if errors:
        raise LibError("\n".join(errors))
    print(f"{COPY} matches {pin['repo']} {pin['commit']}")


def update(root: Path, commit: str) -> None:
    pin = read_pin(root)
    files = fetch(pin["repo"], pin["path"], commit)
    shutil.rmtree(root / COPY, ignore_errors=True)
    for name, content in files.items():
        target = root / COPY / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(content)
    pin["commit"] = commit
    (root / PIN).write_text(json.dumps(pin, indent=2) + "\n", encoding="utf-8")
    print(f"{COPY} is now {pin['repo']} {commit}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("check")
    commands.add_parser("update").add_argument("commit")
    args = parser.parse_args(argv)
    try:
        if args.command == "check":
            check(args.root)
        else:
            update(args.root, args.commit)
    except (LibError, tarfile.TarError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
