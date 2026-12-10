# Finding notify (orchestrator instruction)

Fire `discord-notify` with ONE `finding` object when (and only when) a
finding completes the pipeline up to PoC-video PASS per the
finding-notify skill (@finding-notify): PoC PASS and video-review PASS,
ready for the drafter/user decision, once per finding at that point.

Never hand-format the notification (format, colors, username and mentions
are the plugin's, per the skill's contract), and never notify an
earlier-stage finding: no provisional, PoC-only or draft notifications,
and no re-send for the same finding+round.
