#!/usr/bin/env python3
"""Call zb MCP tools over stdio against a store.

Shared by seed-store.py, control-zb and other scripts so record writes go
through the MCP tools instead of the refused CLI commands. One short-lived
``zb mcp`` process handles every call in a session.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import threading
from pathlib import Path

PROTOCOL_VERSION = "2025-11-25"


class McpError(RuntimeError):
    pass


class Client:
    """One ``zb mcp`` stdio process."""

    def __init__(
        self,
        zb: str,
        root: str | Path | None = None,
        toolsets: str = "all",
        env: dict[str, str] | None = None,
        cwd: str | Path | None = None,
    ) -> None:
        self.zb = zb
        self.root = str(root) if root is not None else None
        self.toolsets = toolsets
        self.env = env
        self.cwd = str(cwd) if cwd is not None else None
        self._proc: subprocess.Popen[str] | None = None
        self._stderr: list[str] = []
        self._stderr_thread: threading.Thread | None = None
        self._next_id = 0

    def __enter__(self) -> "Client":
        self.start()
        return self

    def __exit__(self, *_exc: object) -> None:
        self.close()

    def start(self) -> None:
        cmd = [self.zb]
        if self.root:
            cmd += ["--root", self.root]
        cmd += ["mcp", "--toolsets", self.toolsets]
        self._proc = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env=self.env,
            cwd=self.cwd,
        )
        self._stderr_thread = threading.Thread(target=self._drain_stderr, daemon=True)
        self._stderr_thread.start()
        self._request(
            "initialize",
            {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "zb-script", "version": "0"},
            },
        )
        self._notify("notifications/initialized")

    def _drain_stderr(self) -> None:
        assert self._proc is not None and self._proc.stderr is not None
        for line in self._proc.stderr:
            self._stderr.append(line)

    def _send(self, message: dict) -> None:
        assert self._proc is not None and self._proc.stdin is not None
        self._proc.stdin.write(json.dumps(message, separators=(",", ":")) + "\n")
        self._proc.stdin.flush()

    def _notify(self, method: str, params: dict | None = None) -> None:
        message: dict = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            message["params"] = params
        self._send(message)

    def _request(self, method: str, params: dict | None = None) -> dict:
        self._next_id += 1
        rid = self._next_id
        message: dict = {"jsonrpc": "2.0", "id": rid, "method": method}
        if params is not None:
            message["params"] = params
        self._send(message)
        assert self._proc is not None and self._proc.stdout is not None
        while True:
            line = self._proc.stdout.readline()
            if not line:
                if self._stderr_thread is not None:
                    self._stderr_thread.join(timeout=1)
                stderr = "".join(self._stderr)
                raise McpError(
                    f"zb mcp exited before answering {method}: {stderr.strip()}"
                )
            line = line.strip()
            if not line:
                continue
            try:
                reply = json.loads(line)
            except ValueError:
                continue
            if reply.get("id") != rid:
                continue
            if "error" in reply:
                error = reply["error"]
                raise McpError(f"{method}: {error.get('message', error)}")
            result = reply.get("result", {})
            return result if isinstance(result, dict) else {}

    def call(self, tool: str, arguments: dict | None = None) -> dict:
        result = self._request(
            "tools/call", {"name": tool, "arguments": arguments or {}}
        )
        if result.get("isError"):
            text = "\n".join(
                block.get("text", "")
                for block in result.get("content", [])
                if isinstance(block, dict)
            )
            raise McpError(f"{tool}: {text.strip()}")
        return result

    def text(self, tool: str, arguments: dict | None = None) -> str:
        result = self.call(tool, arguments)
        return "\n".join(
            block.get("text", "")
            for block in result.get("content", [])
            if isinstance(block, dict)
        )

    def close(self) -> None:
        if self._proc is None:
            return
        try:
            if self._proc.stdin is not None:
                self._proc.stdin.close()
            self._proc.wait(timeout=10)
        except Exception:
            self._proc.kill()
            self._proc.wait()
        finally:
            if self._stderr_thread is not None:
                self._stderr_thread.join(timeout=1)
            self._proc = None


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Call one zb MCP tool over stdio.")
    parser.add_argument("--zb", default="zb", help="zb binary (default: zb on PATH)")
    parser.add_argument("--root", help="store root (default: resolved from env)")
    parser.add_argument(
        "--toolsets", default="all", help="toolsets to offer (default: all)"
    )
    parser.add_argument("tool", help="MCP tool name")
    parser.add_argument(
        "arguments", nargs="?", default="{}", help="JSON arguments object (default: {})"
    )
    args = parser.parse_args(argv)
    try:
        arguments = json.loads(args.arguments)
    except ValueError as exc:
        print(f"zb_mcp: invalid JSON arguments: {exc}", file=sys.stderr)
        return 2
    if not isinstance(arguments, dict):
        print("zb_mcp: arguments must be a JSON object", file=sys.stderr)
        return 2
    try:
        with Client(args.zb, args.root, args.toolsets) as client:
            text = client.text(args.tool, arguments)
    except (McpError, OSError) as exc:
        print(f"zb_mcp: {exc}", file=sys.stderr)
        return 1
    if text:
        print(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
