#!/usr/bin/env python3
"""Isolated browser launcher wired to scope_proxy.py for ZuBug hunts.

Supports `chromium` (default for `--browser auto`) and `camoufox` (via its
Python package when requested with `--browser camoufox`). Profiles live
under ZUBUG_CACHE/browser-profiles/<hunt>/<role>/profile/ so A and B stay strictly
isolated from each other and from the user's personal browser.

Usage:
  hunt_browser.py start  --hunt <slug> --role <a|b|recon>
                         [--proxy http://127.0.0.1:8081]
                         [--browser auto|chromium|camoufox]
                         [--cdp-port 9222] [--headless] [--url https://...]
  hunt_browser.py stop   --hunt <slug> --role <a|b|recon>
  hunt_browser.py status --hunt <slug> --role <a|b|recon>
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import os
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path


def _cache_root() -> Path:
    env = os.environ.get("ZUBUG_CACHE")
    if env:
        return Path(env).expanduser()
    xdg = os.environ.get("XDG_CACHE_HOME")
    if xdg:
        return Path(xdg).expanduser() / "zubug"
    return Path.home() / ".cache" / "zubug"


def _state_dir(hunt: str, role: str) -> Path:
    return _cache_root() / "browser-profiles" / hunt / role


_CAMOUFOX_RUNNER = """
import signal
import sys
import threading

from camoufox.sync_api import Camoufox

profile_dir, proxy, headless_flag, url = sys.argv[1:5]
stop = threading.Event()
signal.signal(signal.SIGTERM, lambda *_: stop.set())
signal.signal(signal.SIGINT, lambda *_: stop.set())

kwargs = {
    "headless": headless_flag == "1",
    "persistent_context": True,
    "user_data_dir": profile_dir,
}
if proxy:
    kwargs["proxy"] = {"server": proxy}

with Camoufox(**kwargs) as context:
    page = context.pages[0] if context.pages else context.new_page()
    if url:
        page.goto(url)
    stop.wait()
"""


def _find_chromium() -> str | None:
    for name in ("chromium", "chromium-browser", "google-chrome"):
        exe = shutil.which(name)
        if exe:
            return exe
    return None


def _has_camoufox() -> bool:
    try:
        return importlib.util.find_spec("camoufox.sync_api") is not None
    except ModuleNotFoundError:
        return False


def _find_browser(choice: str) -> tuple[str, str] | tuple[None, None]:
    if choice == "camoufox":
        return ("camoufox", sys.executable) if _has_camoufox() else (None, None)
    if choice == "chromium":
        exe = _find_chromium()
        return ("chromium", exe) if exe else (None, None)
    # auto: prefer chromium first, fall back to camoufox Python package if installed
    exe = _find_chromium()
    if exe:
        return ("chromium", exe)
    if _has_camoufox():
        return ("camoufox", sys.executable)
    return (None, None)


def _read_meta(path: Path) -> dict | None:
    if not path.is_file():
        return None
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError:
        return None


def _pid_matches(pid: int, marker: str) -> bool:
    cmdline = Path(f"/proc/{pid}/cmdline")
    if not cmdline.is_file():
        return False
    try:
        return marker in cmdline.read_bytes().decode("utf-8", errors="replace")
    except OSError:
        return False


def cmd_start(args: argparse.Namespace) -> int:
    kind, exe = _find_browser(args.browser)
    if not exe or not kind:
        if args.browser == "camoufox":
            print(
                "error: --browser camoufox requires the Python package 'camoufox' "
                "(pip install camoufox); use --browser chromium instead",
                file=sys.stderr,
            )
        else:
            print(
                f"error: no matching browser binary found for --browser {args.browser}",
                file=sys.stderr,
            )
        return 1

    sdir = _state_dir(args.hunt, args.role)
    profile_dir = Path(args.profile_dir).expanduser().resolve() if args.profile_dir else (sdir / "profile")
    sdir.mkdir(parents=True, exist_ok=True)
    profile_dir.mkdir(parents=True, exist_ok=True)
    meta_path = sdir / "browser.json"
    existing = _read_meta(meta_path)
    if existing and _pid_matches(int(existing["pid"]), str(profile_dir)):
        print(json.dumps({"status": "already_running", **existing}))
        return 0

    log_path = sdir / "browser.log"
    if kind == "chromium":
        cmd = [
            exe,
            f"--user-data-dir={profile_dir}",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
        ]
        if args.proxy:
            cmd.append(f"--proxy-server={args.proxy}")
            cmd.append("--ignore-certificate-errors")
        if args.cdp_port > 0:
            cmd.append(f"--remote-debugging-port={args.cdp_port}")
            cmd.append("--remote-debugging-address=127.0.0.1")
        if args.headless:
            cmd.append("--headless=new")
        if args.url:
            cmd.append(args.url)
    else:
        # camoufox via Python API (persistent context keeps profile_dir in cmdline for status/stop)
        cmd = [
            exe,
            "-c",
            _CAMOUFOX_RUNNER,
            str(profile_dir),
            args.proxy or "",
            "1" if args.headless else "0",
            args.url or "",
        ]

    with log_path.open("ab") as log_f:
        proc = subprocess.Popen(
            cmd,
            stdout=log_f,
            stderr=subprocess.STDOUT,
            stdin=subprocess.DEVNULL,
            start_new_session=True,
        )
    time.sleep(0.5)
    if proc.poll() is not None:
        print(f"error: browser exited early with code {proc.returncode}; see {log_path}", file=sys.stderr)
        return 1

    meta = {
        "pid": proc.pid,
        "hunt": args.hunt,
        "role": args.role,
        "browser": kind,
        "binary": exe,
        "profile_dir": str(profile_dir),
        "proxy": args.proxy or "",
        "cdp": f"http://127.0.0.1:{args.cdp_port}" if (kind == "chromium" and args.cdp_port > 0) else "",
        "log": str(log_path),
    }
    meta_path.write_text(json.dumps(meta, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"status": "started", **meta}))
    return 0


def cmd_stop(args: argparse.Namespace) -> int:
    sdir = _state_dir(args.hunt, args.role)
    meta_path = sdir / "browser.json"
    meta = _read_meta(meta_path)
    if not meta:
        print(json.dumps({"status": "not_running", "hunt": args.hunt, "role": args.role}))
        return 0
    pid = int(meta["pid"])
    marker = meta.get("profile_dir", "")
    if marker and _pid_matches(pid, marker):
        os.kill(pid, signal.SIGTERM)
        for _ in range(20):
            if not _pid_matches(pid, marker):
                break
            time.sleep(0.1)
        if _pid_matches(pid, marker):
            os.kill(pid, signal.SIGKILL)
        status = "stopped"
    else:
        status = "stale_pid_removed"
    meta_path.unlink(missing_ok=True)
    print(json.dumps({"status": status, "pid": pid, "hunt": args.hunt, "role": args.role}))
    return 0


def cmd_status(args: argparse.Namespace) -> int:
    meta = _read_meta(_state_dir(args.hunt, args.role) / "browser.json")
    if meta and _pid_matches(int(meta["pid"]), meta.get("profile_dir", "")):
        print(json.dumps({"status": "running", **meta}))
        return 0
    print(json.dumps({"status": "stopped", "hunt": args.hunt, "role": args.role}))
    return 0


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description="Isolated browser launcher for ZuBug hunts.")
    sub = p.add_subparsers(dest="cmd", required=True)

    st = sub.add_parser("start", help="Launch an isolated browser profile.")
    st.add_argument("--hunt", required=True)
    st.add_argument("--role", required=True)
    st.add_argument("--proxy", default="")
    st.add_argument("--browser", choices=("auto", "chromium", "camoufox"), default="auto")
    st.add_argument("--profile-dir", default="")
    st.add_argument("--cdp-port", type=int, default=0)
    st.add_argument("--headless", action="store_true")
    st.add_argument("--url", default="")
    st.set_defaults(func=cmd_start)

    sp = sub.add_parser("stop", help="Stop a running isolated browser.")
    sp.add_argument("--hunt", required=True)
    sp.add_argument("--role", required=True)
    sp.set_defaults(func=cmd_stop)

    ss = sub.add_parser("status", help="Check isolated browser status.")
    ss.add_argument("--hunt", required=True)
    ss.add_argument("--role", required=True)
    ss.set_defaults(func=cmd_status)
    return p


if __name__ == "__main__":
    parser = build_parser()
    ns = parser.parse_args()
    sys.exit(ns.func(ns))
