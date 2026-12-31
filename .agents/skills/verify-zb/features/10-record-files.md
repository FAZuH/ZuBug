# Record files: `zb file`

A hunting machine whose workspace uses a server edits a record's files in a working copy under `$ZUBUG_CACHE/work/` and moves them with `zb file pull` and `zb file push`. A push never overwrites a server file it has not seen. This feature proves that against a real `zb serve` on loopback.

## Sub-features

- `file-pull` copies a record's files into the working copy and names it on the first line.
- `file-push` sends changed files only.
- `file-conflict` keeps both copies of a file changed on both sides, and `--overwrite` replaces the server copy that was set aside.
- `file-status` names the server and lists unpushed changes.
- `file-local` refuses `pull` and `push` in a workspace with a local store.

## How to get to it (user POV)

- `zb file pull --finding|--hunt|--program <ref> [path...]`
- `zb file push --finding|--hunt|--program <ref> [path...] [--overwrite] [--from <folder>]`
- `zb file status`

## Driving it with scripts/control-zb

Preconditions:

- `RUN=$(scripts/control-zb new-run)` and `scripts/control-zb doctor "$RUN"` passes. `RUN` is absolute.
- `ZB` holds the binary path `doctor` printed.
- The server runs on the run store. The client runs outside the harness, under `env -i`, because the harness pins `--root` and `zb file` reads the workspace's server.

- **Seed and serve.**

```bash
scripts/control-zb mcp "$RUN" -- add_program '{"ref":"hackerone/acme"}'
scripts/control-zb mcp "$RUN" -- create_finding '{"path":"hackerone/acme/leak","title":"Leak","asset":"api.acme.com"}'
(umask 077; head -c32 /dev/urandom | base64 > "$RUN/instance/server-token")
(umask 077; head -c32 /dev/urandom | base64 > "$RUN/instance/admin-token")
echo 'notes v1' > "$RUN/instance/store/findings/hackerone/acme/leak/NOTES.md"
env -i PATH="$PATH" HOME="$RUN/instance/home" "$ZB" --root "$RUN/instance/store" serve --bind 127.0.0.1 --port 0 --token-file "$RUN/instance/server-token" --admin-token-file "$RUN/instance/admin-token" > "$RUN/evidence/file-serve.log" 2>&1 &
SERVER=$!
sleep 1
URL=$(grep -o 'http://127.0.0.1:[0-9]*' "$RUN/evidence/file-serve.log" | head -1)
```

- **Connect a client workspace.** `auth login` exits `0`; `status` prints `server: <URL>/mcp`.

```bash
mkdir -p "$RUN/instance/client/.opencode"
printf '{"role":"workspace","store":"%s"}' "$RUN/instance/client-store" > "$RUN/instance/client/.zubug"
printf '{"mcp":{"servers":{"zb-0123abcd":{"type":"local","command":["zb","mcp","proxy","--url","%s/mcp"]}}}}' "$URL" > "$RUN/instance/client/.opencode/opencode.json"
client() { (cd "$RUN/instance/client" && env -i PATH="$PATH" HOME="$RUN/instance/home" ZUBUG_CACHE="$RUN/instance/client-cache" "$ZB" "$@"); echo "exit=$?"; }
client auth login --url "$URL" --token-file "$RUN/instance/server-token" | tee "$RUN/evidence/file-client.log"
client file status | tee -a "$RUN/evidence/file-client.log"
```

- **Pull, edit, push.** The pull prints `working copy: ...` and `pulled: NOTES.md`. `status` lists `NOTES.md` as unpushed, the push ends `1 sent, 0 not sent`, and the server file reads `notes v2`.

```bash
COPY="$RUN/instance/client-cache/work/findings/hackerone/acme/leak"
client file pull --finding leak | tee -a "$RUN/evidence/file-client.log"
echo 'notes v2' > "$COPY/NOTES.md"
client file status | tee -a "$RUN/evidence/file-client.log"
client file push --finding leak | tee -a "$RUN/evidence/file-client.log"
cat "$RUN/instance/store/findings/hackerone/acme/leak/NOTES.md" | tee -a "$RUN/evidence/file-client.log"
```

- **Conflict.** The first push prints `conflict: NOTES.md`, exits `1` and leaves the server at `from elsewhere`, with that text under `work/.conflicts/`. The push with `--overwrite` exits `0` and the server reads `mine`.

```bash
echo 'from elsewhere' > "$RUN/instance/store/findings/hackerone/acme/leak/NOTES.md"
echo 'mine' > "$COPY/NOTES.md"
client file push --finding leak | tee -a "$RUN/evidence/file-client.log"
cat "$RUN/instance/client-cache/work/.conflicts/findings/hackerone/acme/leak/NOTES.md" | tee -a "$RUN/evidence/file-client.log"
client file push --finding leak --overwrite NOTES.md | tee -a "$RUN/evidence/file-client.log"
cat "$RUN/instance/store/findings/hackerone/acme/leak/NOTES.md" | tee -a "$RUN/evidence/file-client.log"
```

- **Local store.** With no server entry, `status` prints `local store` and `pull` exits `1` naming the local store. Then stop the server.

```bash
rm "$RUN/instance/client/.opencode/opencode.json"
client file status | tee -a "$RUN/evidence/file-client.log"
client file pull --finding leak 2>&1 | tee -a "$RUN/evidence/file-client.log"
kill "$SERVER"
```

- **Proof.** Keep `file-client.log` and `file-serve.log`. The token stays in `instance/`, never in evidence.

## Gotchas

- `client` must run from inside the client workspace: `zb file` takes the server from the workspace around the current folder.
- A working copy is tied to one server URL. A second run against the same `client-cache` with another port is refused; use a fresh `RUN`.
- The client cache is `instance/client-cache`, so `cleanup` removes it with the run.
- Record file paths are checked structurally: no empty, `.` or `..` segment, and nothing reachable through a link (a symlink fails as `the path goes through a symlink, or is not a file below folders`). On the server, protected stage-view, review and brief paths are compared exactly and by canonical alias, so a renamed view or a link cannot be written through the page.
