# Style

What every PoC video looks like. The record contract may narrow a rule for
one finding; it never loosens one.

## Display

- An isolated virtual display only (Xvfb). Never the user's desktop, never a
  window on it.
- 1920x1080. The panes cover the whole frame: no root window shows.

## Panes and roles

- Panes come from the contract. Default: two panes side by side, attacker
  on the left, victim or operator on the right.
- One role per pane, shown in the prompt: `attacker@lab:<dir>$`,
  `victim@lab:<dir>$`, `operator@lab:<dir>$`. Each role has its own prompt colour.
- A command runs in the pane of the role that runs it. An attacker command
  never runs in the victim pane, even when the result is the same.
- No pane without a role. A helper process (an attacker-controlled server,
  a mock upstream) runs off screen or in the pane of the role that owns it;
  an extra pane is allowed only when the reviewer must see it, labelled as a
  prop in its prompt.
- One local account per role, not one account with two prompts.

## Content

- A real screen capture. Never a render, slideshow, static mock or edited
  composite.
- Plain screen: no title card, overlay, burned caption or annotation. An
  `echo`ed case header is terminal output, not an overlay.
- Case headers: `echo '=== CASE N: <capability> ==='`, plus at most one
  parenthetical with generic examples.
- Every case ends with a visible readback: the attacker reads the result
  back on screen.
- Every on-screen value comes from the running system, not canned text.
- Steps are typed or pasted commands in the pane of the role that runs them.
  Running a reproduction script file on camera fails the checklist.
  Exceptions, disclosed in `CAPTURE-NOTES.md`: the script is the vendor
  entrypoint under test, or the command is too large to type readably (show
  the file; its invocation is the typed step).
- The readback shows output the victim or operator process generated at run
  time (its own id, clock, exit result). Text the attacker pane or a
  pre-written marker merely echoes is not proof of execution.
- Name the job and the payload. Do not claim arbitrary code execution when
  the video shows a defined job running.
- Neutral names only: `job-001`, `marker.txt`, `lab`. No internal ID, task
  number, agent name, hostname, home path, private IP, session ID or credential.

## Frame 0

- All panes are present and clean at frame 0: role prompt, empty screen.
- Shell setup (prompt, exports, `cd`, `clear`) happens before recording and
  is disclosed in `CAPTURE-NOTES.md`.
- The step that proves a role boundary is typed on camera: entering the
  container, starting the service as the victim, switching to the attacker
  account. It is never cut in already done.

## Pacing

- 1.0 to 1.5 s pause before Enter, 1.5 s after the output; 3 s or more on
  the step the reviewer must read.
- Commands appear at once, as if pasted, not typed character by character.

## Readability

- Monospace font, 12 px or larger at 1920x1080, dark background.
- Long commands as `\` continuation lines, so the terminal shows `>`
  continuations instead of wrapping. `zb video record --check` rejects a
  typed line that wraps (capture-recipe "Line width").
- Pretty-print file output (`jq .`, `column`) and end it with a newline so
  the next prompt starts on its own line.

## Budget

- The video ends on the readback. Teardown (stopping services, killing
  panes, removing lab state) is never a planned step; trim it out if
  captured.
- 20 to 60 s. Cut setup before cutting the request, the response or the
  readback.
- H.264, yuv420p, 15 fps constant frame rate, no audio, under 10 MB, no
  container metadata.
- Real time only: trimmed, never sped up.