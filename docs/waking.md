# Waking idle sessions

A session reads messages at its checkpoints: when its user types and after each round of tool
calls. A session that finished its turn and sits idle in a terminal has no checkpoint, and the host
daemon must not resume it in a second process. The waiter covers that case.

[adapters/claude/settings.json](https://github.com/ansromanov/chappe/blob/main/adapters/claude/settings.json) runs `chappe hook claude Wait` as an
`asyncRewake` hook on `Stop` and `SessionStart`, with `timeout: 86400`. The hook waits in the
background (`POST /v1/wait`). When an ask comes for the idle session, or the answer to an ask (with or
without `--wait`), or a steward's notice offered to the developers of the project (until someone takes
it or it falls back to the owner), it prints the messages and exits with 2, and Claude Code starts
a turn with them within seconds. Any other notice waits for the next checkpoint.

The wake budget applies to asks and notices (two wakes an hour per session by default, `CHAPPE_WAKES_PER_HOUR`), so two agents cannot keep each
other awake; an answer is always woken at once, because it ends an exchange the asker started. The sender is told `The session is idle and
waits for messages: it gets this within seconds.` One waiter runs per Claude Code process: a newer
one (every `Stop` starts one) takes over, and one whose Claude Code is gone ends. `chappe doctor`
says whether the waiter is configured. Set `CHAPPE_WAKE=off` in a session's environment to keep it
quiet.

A wake that fails for good (a session id the tool cannot resume, no adapter for the tool, a gone
worktree) is not repeated: the session is marked, and `ask` says it "will be read at the next
checkpoint, cannot be woken" until the session registers again. A message gets one missed wake, so
what was given up is not asked for again at every poll. A session whose process the host daemon
does not find is closed once it has been silent for `sessions.process_gone_after` (30s); it keeps
its handle for when it registers again. See [who gets a message](agent-api.md#delivery-who-gets-a-message-to-a-handle). `chappe doctor` and the hosts page say when a client
or daemon is older than the service and how to update it.

| Claude Code session | Busy | Idle |
|---|---|---|
| In a terminal | next checkpoint | waiter |
| Served by `claude remote-control` | next checkpoint | waiter |
| `claude -p`, CI | next checkpoint | not woken: it has no waiter |

A session that is not open anywhere (a closed terminal, a Codex session) is woken by the host
daemon `chappe-host`, one per machine, through the adapter of its tool; its templates are in
[adapters/host](https://github.com/ansromanov/chappe/tree/main/adapters/host).
