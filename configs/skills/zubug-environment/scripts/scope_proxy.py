#!/usr/bin/env python3
"""Scope-enforcing mitmproxy addon and flow helper for ZuBug hunts.

Dual-mode:
  1. mitmdump addon:
       mitmdump -s scope_proxy.py --set scope_file=scope-hosts.txt -w role.flow
       Optional (ONLY when explicitly required by program policy):
         --set req_header="Name: Value"  (repeatable via newline-separated values)
         --set req_rps=2.0
  2. CLI wrapper:
       scope_proxy.py start  --hunt <slug> --role <a|b|recon> --scope-file <path>
                             [--port 8081] [--req-header "Name: Value"] [--req-rps N]
       scope_proxy.py stop   --hunt <slug> --role <a|b|recon>
       scope_proxy.py status --hunt <slug> --role <a|b|recon>
       scope_proxy.py dump   --flow <path> [--limit 200]
       scope_proxy.py replay --scope-file <path> --method GET --url <url>
                             [--header "Name: Value"] [--body-file <path>]
                             [--proxy http://127.0.0.1:PORT]
"""

from __future__ import annotations

import argparse
import fnmatch
import json
import os
import signal
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path


def _cache_root() -> Path:
    env = os.environ.get("ZUBUG_CACHE")
    if env:
        return Path(env).expanduser()
    xdg = os.environ.get("XDG_CACHE_HOME")
    if xdg:
        return Path(xdg).expanduser() / "zubug"
    return Path.home() / ".cache" / "zubug"


def load_scope_hosts(scope_file: Path) -> list[str]:
    hosts: list[str] = []
    for raw in scope_file.read_text(encoding="utf-8").splitlines():
        line = raw.split("#", 1)[0].strip().lower()
        if not line:
            continue
        if "://" in line:
            parsed = urllib.parse.urlparse(line)
            line = (parsed.hostname or "").lower()
        elif "/" in line:
            line = line.split("/", 1)[0].lower()
        if line:
            hosts.append(line.rstrip("."))
    return hosts


def host_allowed(host: str, patterns: list[str]) -> bool:
    h = host.strip().lower().rstrip(".")
    if not h:
        return False
    for pat in patterns:
        if pat == "*":
            return True
        if pat.startswith("*."):
            suffix = pat[2:]
            if h.endswith("." + suffix) and h != suffix:
                return True
        elif "*" in pat:
            if fnmatch.fnmatch(h, pat):
                return True
        elif h == pat:
            return True
    return False


def _parse_headers(raw_headers: list[str]) -> list[tuple[str, str]]:
    out: list[tuple[str, str]] = []
    for item in raw_headers:
        for line in item.splitlines():
            line = line.strip()
            if not line:
                continue
            if ":" not in line:
                raise ValueError(f"Header must be 'Name: Value': {line!r}")
            name, value = line.split(":", 1)
            out.append((name.strip(), value.strip()))
    return out


# ---------------------------------------------------------------------------
# mitmproxy addon mode (loaded automatically when invoked via `mitmdump -s`)
# ---------------------------------------------------------------------------
class ScopeProxyAddon:
    def __init__(self) -> None:
        self.patterns: list[str] = []
        self.req_headers: list[tuple[str, str]] = []
        self.min_interval: float = 0.0
        self._last_ts: float = 0.0

    def load(self, loader) -> None:
        loader.add_option("scope_file", str, "", "Path to scope-hosts.txt allowlist.")
        loader.add_option(
            "req_header",
            str,
            "",
            "Optional program-required header(s) ('Name: Value', newline-separated).",
        )
        loader.add_option(
            "req_rps",
            str,
            "0",
            "Optional program-required max requests/second (0 = disabled).",
        )

    def configure(self, updated) -> None:
        from mitmproxy import ctx  # type: ignore

        scope_file = ctx.options.scope_file
        if scope_file:
            self.patterns = load_scope_hosts(Path(scope_file))
        if ctx.options.req_header:
            self.req_headers = _parse_headers([ctx.options.req_header])
        else:
            self.req_headers = []
        try:
            rps = float(ctx.options.req_rps or "0")
        except ValueError:
            rps = 0.0
        self.min_interval = (1.0 / rps) if rps > 0 else 0.0

    def _check_upstream(self, flow) -> tuple[bool, str]:
        host = (flow.request.host or "").strip()
        if not self.patterns or not host_allowed(host, self.patterns):
            return False, host
        sconn = getattr(flow, "server_conn", None)
        addr = getattr(sconn, "address", None) if sconn else None
        if addr and addr[0]:
            conn_host = str(addr[0]).strip()
            if not host_allowed(conn_host, self.patterns):
                return False, conn_host
        return True, host

    def http_connect(self, flow) -> None:
        from mitmproxy import http  # type: ignore

        ok, host = self._check_upstream(flow)
        if not ok:
            flow.response = http.Response.make(
                403,
                f"blocked by scope_proxy: host not in allowlist ({host})\n".encode("utf-8"),
                {"Content-Type": "text/plain; charset=utf-8"},
            )

    def request(self, flow) -> None:
        from mitmproxy import http  # type: ignore

        ok, host = self._check_upstream(flow)
        if not ok:
            flow.response = http.Response.make(
                403,
                f"blocked by scope_proxy: host not in allowlist ({host})\n".encode("utf-8"),
                {"Content-Type": "text/plain; charset=utf-8"},
            )
            return

        if self.min_interval > 0:
            now = time.monotonic()
            wait = self.min_interval - (now - self._last_ts)
            if wait > 0:
                time.sleep(wait)
            self._last_ts = time.monotonic()

        for name, value in self.req_headers:
            flow.request.headers[name] = value


addons = [ScopeProxyAddon()] if __name__ != "__main__" else []


# ---------------------------------------------------------------------------
# CLI mode
# ---------------------------------------------------------------------------
def _state_dir(hunt: str, role: str) -> Path:
    return _cache_root() / "proxies" / hunt / role


def _read_meta(meta_path: Path) -> dict | None:
    if not meta_path.is_file():
        return None
    try:
        return json.loads(meta_path.read_text(encoding="utf-8"))
    except json.JSONDecodeError:
        return None


def _pid_matches(pid: int, marker: str) -> bool:
    cmdline = Path(f"/proc/{pid}/cmdline")
    if not cmdline.is_file():
        return False
    try:
        text = cmdline.read_bytes().decode("utf-8", errors="replace")
        return marker in text
    except OSError:
        return False


def cmd_start(args: argparse.Namespace) -> int:
    mitmdump = shutil.which("mitmdump")
    if not mitmdump:
        print("error: mitmdump not found on PATH", file=sys.stderr)
        return 1
    scope_file = Path(args.scope_file).expanduser().resolve()
    if not scope_file.is_file():
        print(f"error: scope file not found: {scope_file}", file=sys.stderr)
        return 1
    patterns = load_scope_hosts(scope_file)
    if not patterns:
        print(f"error: scope file has no host entries: {scope_file}", file=sys.stderr)
        return 1

    sdir = _state_dir(args.hunt, args.role)
    sdir.mkdir(parents=True, exist_ok=True)
    meta_path = sdir / "proxy.json"
    existing = _read_meta(meta_path)
    if existing and _pid_matches(int(existing["pid"]), "scope_proxy.py"):
        print(json.dumps({"status": "already_running", **existing}))
        return 0

    flow_path = Path(args.flow).expanduser().resolve() if args.flow else (sdir / "traffic.flow")
    flow_path.parent.mkdir(parents=True, exist_ok=True)
    log_path = sdir / "mitmdump.log"
    script_path = Path(__file__).resolve()

    cmd = [
        mitmdump,
        "--listen-host",
        args.host,
        "--listen-port",
        str(args.port),
        "-s",
        str(script_path),
        "--set",
        f"scope_file={scope_file}",
        "--set",
        f"req_rps={args.req_rps}",
        "-w",
        str(flow_path),
    ]
    if args.req_header:
        joined = "\n".join(args.req_header)
        cmd.extend(["--set", f"req_header={joined}"])

    env = {**os.environ, "PYTHONDONTWRITEBYTECODE": "1"}
    with log_path.open("ab") as log_f:
        proc = subprocess.Popen(
            cmd,
            env=env,
            stdout=log_f,
            stderr=subprocess.STDOUT,
            stdin=subprocess.DEVNULL,
            start_new_session=True,
        )
    time.sleep(0.6)
    if proc.poll() is not None:
        print(f"error: mitmdump exited early with code {proc.returncode}; see {log_path}", file=sys.stderr)
        return 1

    meta = {
        "pid": proc.pid,
        "hunt": args.hunt,
        "role": args.role,
        "proxy": f"http://{args.host}:{args.port}",
        "scope_file": str(scope_file),
        "allowed_hosts": len(patterns),
        "flow": str(flow_path),
        "log": str(log_path),
        "req_headers_count": len(_parse_headers(args.req_header or [])),
        "req_rps": args.req_rps,
    }
    meta_path.write_text(json.dumps(meta, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"status": "started", **meta}))
    return 0


def cmd_stop(args: argparse.Namespace) -> int:
    sdir = _state_dir(args.hunt, args.role)
    meta_path = sdir / "proxy.json"
    meta = _read_meta(meta_path)
    if not meta:
        print(json.dumps({"status": "not_running", "hunt": args.hunt, "role": args.role}))
        return 0
    pid = int(meta["pid"])
    if _pid_matches(pid, "scope_proxy.py"):
        os.kill(pid, signal.SIGTERM)
        for _ in range(20):
            if not _pid_matches(pid, "scope_proxy.py"):
                break
            time.sleep(0.1)
        if _pid_matches(pid, "scope_proxy.py"):
            os.kill(pid, signal.SIGKILL)
        status = "stopped"
    else:
        status = "stale_pid_removed"
    meta_path.unlink(missing_ok=True)
    print(json.dumps({"status": status, "pid": pid, "hunt": args.hunt, "role": args.role}))
    return 0


def cmd_status(args: argparse.Namespace) -> int:
    meta = _read_meta(_state_dir(args.hunt, args.role) / "proxy.json")
    if meta and _pid_matches(int(meta["pid"]), "scope_proxy.py"):
        print(json.dumps({"status": "running", **meta}))
        return 0
    print(json.dumps({"status": "stopped", "hunt": args.hunt, "role": args.role}))
    return 0


def cmd_dump(args: argparse.Namespace) -> int:
    mitmdump = shutil.which("mitmdump")
    if not mitmdump:
        print("error: mitmdump not found on PATH", file=sys.stderr)
        return 1
    flow_path = Path(args.flow).expanduser().resolve()
    if not flow_path.is_file():
        print(f"error: flow file not found: {flow_path}", file=sys.stderr)
        return 1
    res = subprocess.run(
        [mitmdump, "-nr", str(flow_path), "--flow-detail", "0"],
        text=True,
        capture_output=True,
        check=False,
    )
    if res.returncode != 0:
        print(res.stderr.strip() or f"mitmdump failed ({res.returncode})", file=sys.stderr)
        return res.returncode
    lines = res.stdout.splitlines()
    if args.limit > 0:
        lines = lines[: args.limit]
    for line in lines:
        print(line)
    return 0


class _OutOfScopeRedirectError(urllib.error.URLError):
    def __init__(self, url: str) -> None:
        super().__init__(f"out-of-scope redirect: {url}")
        self.url = url


class _ScopedRedirectHandler(urllib.request.HTTPRedirectHandler):
    def __init__(self, patterns: list[str]) -> None:
        super().__init__()
        self.patterns = patterns

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        target = urllib.parse.urljoin(req.full_url, newurl)
        parsed = urllib.parse.urlparse(target)
        host = parsed.hostname or ""
        if parsed.scheme not in ("http", "https") or not host_allowed(host, self.patterns):
            raise _OutOfScopeRedirectError(target)
        return super().redirect_request(req, fp, code, msg, headers, target)


def cmd_replay(args: argparse.Namespace) -> int:
    scope_file = Path(args.scope_file).expanduser().resolve()
    if not scope_file.is_file():
        print(f"error: scope file not found: {scope_file}", file=sys.stderr)
        return 1
    patterns = load_scope_hosts(scope_file)
    if not patterns:
        print(f"error: scope file has no host entries: {scope_file}", file=sys.stderr)
        return 1
    parsed = urllib.parse.urlparse(args.url)
    host = parsed.hostname or ""
    if parsed.scheme not in ("http", "https") or not host_allowed(host, patterns):
        print(f"error: refused out-of-scope URL: {args.url}", file=sys.stderr)
        return 2
    headers = dict(_parse_headers(args.header or []))
    data = Path(args.body_file).read_bytes() if args.body_file else None
    req = urllib.request.Request(args.url, data=data, headers=headers, method=args.method.upper())
    handlers: list[urllib.request.BaseHandler] = [_ScopedRedirectHandler(patterns)]
    if args.proxy:
        handlers.append(urllib.request.ProxyHandler({"http": args.proxy, "https": args.proxy}))
    opener = urllib.request.build_opener(*handlers)
    try:
        with opener.open(req, timeout=args.timeout) as resp:
            body = resp.read(args.max_bytes)
            out = {
                "status": resp.status,
                "url": resp.geturl(),
                "headers": dict(resp.headers.items()),
                "body_preview": body.decode("utf-8", errors="replace"),
                "truncated": len(body) >= args.max_bytes,
            }
    except _OutOfScopeRedirectError as err:
        print(f"error: refused out-of-scope redirect: {err.url}", file=sys.stderr)
        return 2
    except urllib.error.HTTPError as err:
        body = err.read(args.max_bytes)
        out = {
            "status": err.code,
            "url": args.url,
            "headers": dict(err.headers.items()) if err.headers else {},
            "body_preview": body.decode("utf-8", errors="replace"),
            "truncated": len(body) >= args.max_bytes,
        }
    print(json.dumps(out, indent=2))
    return 0


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description="Scope-enforcing mitmproxy helper for ZuBug hunts.")
    sub = p.add_subparsers(dest="cmd", required=True)

    st = sub.add_parser("start", help="Start a scope-enforcing mitmdump instance.")
    st.add_argument("--hunt", required=True)
    st.add_argument("--role", required=True)
    st.add_argument("--scope-file", required=True)
    st.add_argument("--host", default="127.0.0.1")
    st.add_argument("--port", type=int, default=8081)
    st.add_argument("--flow", default="")
    st.add_argument("--req-header", action="append", default=[], help="Program-required header only.")
    st.add_argument("--req-rps", type=float, default=0.0, help="Program-required max RPS only.")
    st.set_defaults(func=cmd_start)

    sp = sub.add_parser("stop", help="Stop a running scope_proxy instance.")
    sp.add_argument("--hunt", required=True)
    sp.add_argument("--role", required=True)
    sp.set_defaults(func=cmd_stop)

    ss = sub.add_parser("status", help="Check scope_proxy status.")
    ss.add_argument("--hunt", required=True)
    ss.add_argument("--role", required=True)
    ss.set_defaults(func=cmd_status)

    du = sub.add_parser("dump", help="Dump request/status summary from a .flow file.")
    du.add_argument("--flow", required=True)
    du.add_argument("--limit", type=int, default=200)
    du.set_defaults(func=cmd_dump)

    rp = sub.add_parser("replay", help="Replay one request after checking scope-hosts.txt.")
    rp.add_argument("--scope-file", required=True)
    rp.add_argument("--method", default="GET")
    rp.add_argument("--url", required=True)
    rp.add_argument("--header", action="append", default=[])
    rp.add_argument("--body-file", default="")
    rp.add_argument("--proxy", default="")
    rp.add_argument("--timeout", type=int, default=20)
    rp.add_argument("--max-bytes", type=int, default=65536)
    rp.set_defaults(func=cmd_replay)
    return p


if __name__ == "__main__":
    parser = build_parser()
    ns = parser.parse_args()
    sys.exit(ns.func(ns))
