---
description: "Hunt new findings (max 3 vendors, up to 10 hunting tasks per vendor, max 8 parallel subagents per vendor set). Optional argument: program/vendor scope."
---

run scope: $ARGUMENTS (empty = board-driven selection under the caps below; when given, focus on the named program/vendor)

spawn MAX parallel of 8 subagents PER VENDOR across both hunting machines for HUNTING NEW FINDINGS (MAX 3 vendors at once). keep adding when it goes lower

distribution:
- keep up to 10 focus areas (tasks) PER VENDOR across both machines: each hunter focuses a different vulnerability type/class, using zb wiki from https://github.com/daffainfo/AllAboutBugBounty
- hunt work goes through tasks on ZuBug's board: @zubug-data "Work board"
- GUI/Electron work MUST run isolated: launch any desktop app under a virtual display (Xvfb :99 is available) or headless mode - NEVER on the user's main desktop/display.
- poc-video is a DISJOINT sub-pipeline: when a verified PoC needs a video, create a `poc-video` task (inputs/outputs in its text, e.g. FORMa/POC), and the local video session claims it. Never record videos inline in a hunting task.

ALWAYS respect vendor and platform rules. ALWAYS check it first before:
- doing recon to vendor infra
- creating accounts

ask me in the session and wait, if:
- you want to create a new account
- you need tools installed
- you need sudo
- you need deadbolt unlocked

report every e2e verified finding (poc video pass) to me in the session. check the program site for the estimated bounty based on the severity

credentials:
- use deadbolt MCP for on agents_bugbounty vault for bounty account credentials.
- you can use the gmail account at 'agents' vault and use zele to receive the inbox

---

i'll stop the goal myself when needed, so do not stop

btw, our bounty bot is new, so i want you to file frictions at papercuts so i can review them later and improve our workflow

do NOT create new hunting sessions; reuse the existing hunt session on each machine. cross-session and chief comms go through Agent Board (board_* tools, skill agent-board; board_register once per session) as primary; use meetup tools only when a meetup is explicitly hosted for the run; hunt tasks go on `zboard_*`; file frictions at papercuts.
