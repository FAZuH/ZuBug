# Capture recipe

The Linux implementation. An equivalent stack elsewhere is allowed when every
pane is a real terminal or browser and `style.md` holds.

## Lab

- **Roles.** One local account per role. The environment session creates
  and removes the role accounts, any scoped sudo rule that starts a pane as
  a role, and the shared work directory. The request goes orchestrator ->
  environment -> user. Never run `sudo` from the video agent.
- **Shared directory.** World-writable and sticky (mode 1777). It holds the
  payload, the files the service writes, and the prompt sentinels when a
  pane runs as another account.
- **Impact proof.** In the attacker pane, read the file the service wrote
  and show the `id` it recorded. The attacker's own `id` must differ.
- **Containers.** Prefer a stock runtime image over a custom Dockerfile.
  Copy the pinned binary in at run time and run it as a non-root user made
  inside the container.
- **"Binds all interfaces" claims.** Do not publish a port. Reach the
  service from the other pane at the container address; `localhost` only
  from inside the container. Print the address in the victim pane and use
  the same value in the attacker pane; note it in `CAPTURE-NOTES.md`.
- **Default configuration.** Vendor code at the pinned version, unmodified.
  Default prompts, colors and shell; no role accounts or extra config beyond
  what the panes need. Add config only when the vulnerability needs it, and
  show both sides when the finding claims both. A stand-in transport or
  service is allowed only when the real one is unavailable in the lab;
  disclose it and the reason in `CAPTURE-NOTES.md`.
- **Browser findings.** A throwaway profile, never the user's profile or
  session. Fixed window size, no scrollbars, URL visible. Disclose the
  profile path. A browser pane only when the bug is browser-side.

## Display

`record.sh` does this; the commands are here for a manual fallback.

- `Xvfb :<n> -screen 0 1920x1080x24 -nolisten tcp` on a free display
  number, no window manager. The video agent starts it unprivileged.
- `xsetroot -solid '#000000'`: the root is pure black and the terminal
  background is not, so `fillcheck.sh` can see an uncovered area.
- One xterm per pane with its own window class (`zbpane-<name>`), resized
  and moved to exact pixel geometry, then confirmed with `xwininfo`.
- Find a window by its class, never by its title.

## Plan file

`record.sh` reads `.scratch/video/plan.txt`. One directive per line; `#`
starts a comment line. A line ending in ` \` continues on the next line, and
the newline is kept, so the terminal shows `>` continuation lines.

| Directive | Meaning |
|---|---|
| `size 1920x1080` | Frame size (default 1920x1080). |
| `font <px> <face>` | Xft font size and face (default `14 monospace`). |
| `shared <dir>` | Directory for prompt sentinels and rc files. Required when a pane runs as another account; must be mode 1777. Default: `<out>/state`. |
| `pane <name> <geometry> [<command>]` | A pane. Geometry: `left`, `right`, `full` or `WxH+X+Y`. The command starts the pane's shell; `{rc}` in it is replaced with the pane's rc file. Default: `bash --noprofile --rcfile {rc} -i`. |
| `color <name> <hex>` | Prompt colour for a pane. |
| `prompt <name> <text>` | Prompt text (default `<name>@lab:\W\$ `). |
| `setup <name> <command>` | Off camera, before recording. Disclose it. |
| `run <name> <command>` | On camera: paste, pause, Enter, wait for the prompt. |
| `send <name> <command>` | On camera: paste, pause, Enter, fixed pause. For a shell without the sentinel: inside a container, an interactive program. |
| `pause <seconds>` | Hold the frame. |

Example:

```text
pane attacker left sudo -n -u attacker bash --noprofile --rcfile {rc} -i
pane victim right sudo -n -u victim bash --noprofile --rcfile {rc} -i
shared /srv/lab
setup victim cd /srv/lab
setup attacker cd /srv/lab
run victim ./service --listen 0.0.0.0:8080 &
run victim hostname -I | tee addr.txt
run attacker echo '=== CASE 1: read a file the service can read ==='
run attacker curl -s "http://$(cut -d' ' -f1 addr.txt):8080/import" \
  -d 'url=file:///srv/lab/marker.txt' | jq .
pause 3
```

## Choreography

`record.sh` implements these rules:

- Prompt sentinel: each pane's rc sets
  `PROMPT_COMMAND` to write the time into `<shared>/.zb-<run>-<pane>.prompt`. After Enter, the
  driver waits for the file to change instead of sleeping. Never type into
  a busy shell.
- Input: `xdotool windowfocus --sync`, then
  `xdotool type --clearmodifiers --delay 1`, pause, Enter.
- Every action is logged with a wall-clock time to `capture.log`.
- Plan only the steps up to the final readback. Teardown steps are never
  `run` steps.
- Capture a long fixed window (`--max`, default 120 s) and stop it after the
  last step, then trim from the log. Never set the capture length to the
  expected action length: encoder lag drops the last steps.
- Inside a container the host sentinel stops firing. Use `send` for those
  steps, or declare a pane whose command starts the shell in the container
  with `{rc}` (mount the shared directory).

## Encoding

```bash
ffmpeg -f x11grab -draw_mouse 0 -video_size 1920x1080 -framerate 15 -i :<n> \
  -t <max> -c:v libx264 -preset ultrafast -crf 18 -threads 2 -pix_fmt yuv420p \
  -r 15 -fps_mode cfr -movflags +faststart raw.mp4
ffmpeg -i raw.mp4 -t <seconds> -map_metadata -1 -c:v libx264 -preset medium \
  -crf 23 -pix_fmt yuv420p -r 15 -fps_mode cfr -movflags +faststart final.mp4
```

Under load, keep the fast preset and the thread cap, then check that the
frame count equals duration x fps.

## Preflight

Free disk and memory, the tools (`record.sh` lists any missing), a font that
`fc-match` resolves, a free display number and a free service port.
`TMPDIR` and `GOTMPDIR` point under `{{ZUBUG_CACHE}}`, never `/tmp`.

## Cleanup (off camera)

All of this happens after recording stops; none of it is a planned
on-camera step. The results are recorded in `CAPTURE-NOTES.md`.

`record.sh` stops the panes and the display it started. Then stop the
service and the container, and ask the environment session (through the
orchestrator) to remove the role accounts and the shared directory. Check
with `pgrep -x Xvfb`, `pgrep -x xterm`, `docker ps -a`, `ss -ltn`,
`id attacker`, `id victim` and `ls -ld <shared>`, and record the results in
`CAPTURE-NOTES.md`. `pgrep -af <pattern>` matches its own shell.