#!/usr/bin/env python3
"""Move the data of the removed lanes out of a zb store, once.

    python3 scripts/archive-lane-data.py --root STORE --out DIR [--apply]

Without --apply it only says what it would do. With --apply it writes one dated
archive into DIR, reads it back, and only then deletes what is in it: the
lanes/ folder and the lane rows of store.db. Run it once every zb that uses the
store is one without lanes. See "Old lane data" in docs/zb.md.
"""

import argparse
import datetime
import gzip
import io
import json
import os
import sqlite3
import stat
import sys
import tarfile
import time
from pathlib import Path
from typing import NamedTuple

LANE_AGENT_EVENTS = ("claim_expiring", "assignment")
LANE_PROGRAM_EVENTS = ("lane_claimed", "lane_done", "lane_blocked")
TABLES = ("agent_presence", "agent_events", "agent_control_audit", "events")


class Refused(Exception):
    pass


class Member(NamedTuple):
    name: str
    data: bytes
    link: str | None = None


def as_object(text):
    try:
        value = json.loads(text)
    except ValueError:
        return {}
    return value if isinstance(value, dict) else {}


def is_focus(value):
    return isinstance(value, dict) and value.get("action") == "focus_lane"


def lane_rows(db):
    """The rows of each table that belong to lanes, as stored."""
    wanted = {
        "agent_presence": lambda row: "lanes" in as_object(row["data"])
        or is_focus(as_object(row["data"]).get("last_control")),
        "agent_events": lambda row: row["kind"] in LANE_AGENT_EVENTS
        or (row["kind"] == "control" and is_focus(as_object(row["payload"]))),
        "agent_control_audit": lambda row: row["action"] == "focus_lane",
        "events": lambda row: as_object(row["data"]).get("event") in LANE_PROGRAM_EVENTS,
    }
    present = {name for (name,) in db.execute("SELECT name FROM sqlite_master WHERE type = 'table'")}
    found = {}
    for table in TABLES:
        if table not in present:
            continue
        cursor = db.execute(f"SELECT rowid AS _rowid, * FROM {table} ORDER BY rowid")
        names = [column[0] for column in cursor.description]
        rows = [dict(zip(names, values)) for values in cursor]
        found[table] = [row for row in rows if wanted[table](row)]
    return found


def read_member(path, name):
    mode = path.lstat().st_mode
    if stat.S_ISLNK(mode):
        return Member(name, b"", os.readlink(path))
    if stat.S_ISREG(mode):
        return Member(name, path.read_bytes())
    raise Refused(f"{path} is neither a file nor a link")


def lane_files(root):
    lanes = root / "lanes"
    if lanes.is_symlink():
        raise Refused(f"{lanes} is a symlink; move the real folder into the store first")
    if not lanes.exists():
        return []

    def fail(error):
        raise error

    members = []
    for folder, folders, names in os.walk(lanes, onerror=fail):
        links = [name for name in folders if Path(folder, name).is_symlink()]
        for name in names + links:
            path = Path(folder, name)
            members.append(read_member(path, path.relative_to(root).as_posix()))
    return sorted(members)


def row_members(rows):
    return [
        Member(f"db/{table}.jsonl", "".join(json.dumps(row) + "\n" for row in found).encode())
        for table, found in rows.items()
        if found
    ]


def write_archive(path, members):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with open(fd, "wb") as file:
        with tarfile.open(fileobj=file, mode="w:gz") as tar:
            for member in members:
                info = tarfile.TarInfo(member.name)
                info.mode = 0o600
                if member.link is None:
                    info.size = len(member.data)
                    tar.addfile(info, io.BytesIO(member.data))
                else:
                    info.type = tarfile.SYMTYPE
                    info.linkname = member.link
                    tar.addfile(info)
        file.flush()
        os.fsync(file.fileno())


def verify_archive(path, members):
    """Fail unless the file on disk holds exactly these members."""
    try:
        with gzip.open(path) as stream:
            while stream.read(1 << 20):
                pass
        with tarfile.open(path, "r:gz") as tar:
            stored = sorted(
                Member(info.name, b"", info.linkname)
                if info.issym()
                else Member(info.name, tar.extractfile(info).read())
                for info in tar
            )
    except (OSError, EOFError, tarfile.TarError) as error:
        raise Refused(f"the archive does not read back: {error}") from error
    if stored != sorted(members):
        raise Refused("the archive does not hold what was read from the store")


def delete_rows(db, rows):
    for table, found in rows.items():
        for row in found:
            if table != "agent_presence":
                db.execute(f"DELETE FROM {table} WHERE rowid = ?", (row["_rowid"],))
                continue
            data = as_object(row["data"])
            data.pop("lanes", None)
            if is_focus(data.get("last_control")):
                del data["last_control"]
            db.execute(
                "UPDATE agent_presence SET data = ? WHERE rowid = ?",
                (json.dumps(data, separators=(",", ":"), ensure_ascii=False), row["_rowid"]),
            )


def put_back(aside, path):
    """Give a kept file its name back, never replacing a newer one; say where it is."""
    try:
        os.link(aside, path, follow_symlinks=False)
    except OSError:
        return aside
    aside.unlink()
    return path


def delete_files(root, files):
    """Delete the archived files and the folders left empty, nothing else."""
    stamp = time.time_ns()
    for member in files:
        path = root / member.name
        # Move it before comparing: a writer that opens the path from now on makes a new file.
        # The new name says which file a killed run left behind, cut so that it still fits.
        aside = path.with_name(f"{path.name[:40]}.archiving-{stamp}")
        path.rename(aside)
        if read_member(aside, member.name) != member:
            raise Refused(f"{path} was written during the run and is kept as {put_back(aside, path)}; run again")
        aside.unlink()
    lanes = root / "lanes"
    if not lanes.exists():
        return
    for folder, _, _ in os.walk(lanes, topdown=False):
        try:
            os.rmdir(folder)
        except OSError as error:
            raise Refused(f"{folder} was written during the run and is kept: {error}") from error


def check_places(root, out):
    if not (root / "store.db").is_file():
        raise Refused(f"{root} is not a zb store: it has no store.db")
    if not out.is_dir():
        raise Refused(f"{out} is not a folder")
    if out == root or root in out.parents:
        raise Refused(f"{out} is inside the store")
    ceilings = os.environ.get("GIT_CEILING_DIRECTORIES", "").split(os.pathsep)
    for folder in (out, *out.parents):
        if folder != out and str(folder) in ceilings:
            break
        if (folder / ".git").exists():
            raise Refused(f"{out} is inside the git work tree {folder}")


def archive(root, out, apply):
    check_places(root, out)
    mode = "rw" if apply else "ro"
    db = sqlite3.connect(f"{(root / 'store.db').as_uri()}?mode={mode}", uri=True, timeout=30, isolation_level=None)
    try:
        # The write lock is held from the read to the delete.
        db.execute("BEGIN IMMEDIATE" if apply else "BEGIN")
        rows = lane_rows(db)
        files = lane_files(root)
        members = files + row_members(rows)
        counts = ", ".join(f"{len(found)} {table}" for table, found in rows.items())
        print(f"{root}: {len(files)} files in lanes/; lane rows: {counts}")
        if not members:
            print("Nothing to archive.")
            if apply:
                delete_files(root, [])
            return
        stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H%M%SZ")
        target = out / f"zubug-lanes-{stamp}.tar.gz"
        if not apply:
            print(f"Dry run: nothing changed. --apply writes {target} and deletes the data above.")
            return
        partial = target.with_name(target.name + ".partial")
        if target.exists():
            raise Refused(f"{target} exists")
        try:
            write_archive(partial, members)
            verify_archive(partial, members)
            if lane_files(root) != files:
                raise Refused("lanes/ changed during the run; stop whatever writes it")
            partial.rename(target)
        finally:
            partial.unlink(missing_ok=True)
        folder = os.open(out, os.O_RDONLY)
        try:
            os.fsync(folder)
        finally:
            os.close(folder)
        print(f"Archive written and read back: {target}")
        delete_rows(db, rows)
        db.execute("COMMIT")
        delete_files(root, files)
        print("Deleted from the store.")
    finally:
        db.close()


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--root", required=True, type=Path, help="the store; never taken from the environment")
    parser.add_argument("--out", required=True, type=Path, help="folder for the archive, outside the store and git")
    parser.add_argument("--apply", action="store_true", help="write the archive, then delete the data")
    args = parser.parse_args(argv)
    try:
        archive(args.root.resolve(), args.out.resolve(), args.apply)
    except (Refused, OSError, sqlite3.Error) as error:
        print(f"archive-lane-data: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
