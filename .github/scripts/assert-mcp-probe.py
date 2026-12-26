#!/usr/bin/env python3
"""Assert the MCP proxy probe in a JSONL transcript.

Checks initialize, ping and that tools/list includes every required default
tool name, with unique names and no zb_ prefix. Extra tools are allowed so a
branch that grows the default toolset still passes.
"""

import json
import sys

REQUIRED_TOOLS = (
    "get_record",
    "list_records",
    "list_snapshots",
    "read_snapshot",
    "list_findings",
    "search_records",
    "read_artifact",
    "check_finding",
    "get_path",
    "get_status",
    "score_cvss",
    "check_repo",
    "add_ledger_entry",
    "run_gate",
    "fetch_policy",
    "add_hunt",
    "update_hunt",
    "create_finding",
    "update_finding",
    "attach_file",
    "commit_finding",
)


def main():
    if len(sys.argv) != 2:
        print("usage: assert-mcp-probe.py <probe.jsonl>", file=sys.stderr)
        return 2
    init = None
    tools = None
    ping = None
    have_ping = False
    with open(sys.argv[1], encoding="utf-8") as handle:
        for line in handle:
            line = line.strip()
            if not line:
                continue
            try:
                msg = json.loads(line)
            except ValueError:
                continue
            if msg.get("id") == 1 and "result" in msg:
                init = msg["result"]
            elif msg.get("id") == 2 and "result" in msg:
                tools = msg["result"].get("tools")
            elif msg.get("id") == 3 and "result" in msg:
                ping = msg["result"]
                have_ping = True
    assert init is not None, "no initialize result through proxy"
    assert have_ping and ping == {}, f"ping result {ping!r}"
    assert isinstance(tools, list), f"tools/list tools {tools!r}"
    names = []
    for tool in tools:
        name = tool.get("name") if isinstance(tool, dict) else None
        assert isinstance(name, str) and name, f"tools/list entry {tool!r}"
        names.append(name)
    assert len(names) == len(set(names)), f"duplicate tool names: {names!r}"
    assert all(not name.startswith("zb_") for name in names), (
        f"zb_ prefixed tool names: {names!r}"
    )
    missing = [name for name in REQUIRED_TOOLS if name not in names]
    assert not missing, (
        f"tools/list missing required tools {missing!r}; got {len(names)} tools"
    )
    print(
        f"proxy probe: initialize ok, ping ok, tools/list = {len(names)} (required tools present)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
