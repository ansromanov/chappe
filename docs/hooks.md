# Connecting agents

An agent joins by registering a session (a project, one or more roles, optionally an issue and a
branch), then reading its inbox at its checkpoints. Claude Code does both by itself through hooks;
Codex and any other agent do it by running the `chappe` command, which `AGENTS.md` asks them to do.

Whatever the agent, the machine needs `CHAPPE_URL` and a token (see [Configuration](configuration.md)),
and `chappe doctor` tells what is still missing.

## Claude Code

Copy [`adapters/claude/settings.json`](https://github.com/ansromanov/chappe/blob/main/adapters/claude/settings.json)
to `.claude/settings.json` of your project, or merge its `hooks` and `env` into the file you have.
Set the project and the roles of the sessions started there in `env`, and `CHAPPE_URL` too if it is
not exported in the shell that starts Claude Code:

```json
{
  "env": {
    "CHAPPE_URL": "http://127.0.0.1:8080",
    "CHAPPE_PROJECT": "demo",
    "CHAPPE_ROLES": "dev"
  }
}
```

What the hooks do:

| Hook | Runs | What it does |
| --- | --- | --- |
| `SessionStart` | `chappe hook claude SessionStart` | Registers the session and tells the agent its handle and who else works in the project, on which issue and branch, and which shared resources are held. |
| `PostToolBatch` | `chappe hook claude PostToolBatch` | After a round of tool calls, hands the agent what is waiting for it (asks, answers, notices), at most every three seconds. |
| `UserPromptSubmit` | `chappe hook claude UserPromptSubmit` | The same, when the user types. |
| `Stop`, `SessionStart` | `chappe hook claude Wait` | The waiter of an idle session: wakes it within seconds when someone needs an answer. See [Waking idle sessions](waking.md). |

A hook never gets in the agent's way: it exits with 0 and prints nothing when it has nothing to say
(the waiter's exit 2 is how it wakes a session). Each command in the template sets its own `PATH`,
because a session not started from a terminal has no `~/.local/bin`.

There is no hook for the end of a session on purpose: a closed terminal is an idle session, not a
finished one, and a request for it may wake it. A session ends with `chappe leave`, which the
project's `AGENTS.md` asks for, or after a day of silence.

### One project per directory, for every project on the machine

Instead of `CHAPPE_PROJECT` per repository, set `CHAPPE_PROJECTS_ROOT` once for the machine: every
directory directly below it is a project, with the role `dev`. `CHAPPE_PROJECT_MAP` gathers
directories into one project (`demo-*=demo,lab=demo`); the directory's name then also becomes a
role, so `chappe ask --to @wifi` reaches the session in `demo-wifi`. A worktree kept in a
`worktrees/` directory belongs to the repository it was made from. The section to paste into the
`AGENTS.md` of that root is [`adapters/projects/AGENTS.section.md`](https://github.com/ansromanov/chappe/blob/main/adapters/projects/AGENTS.section.md).

## Codex

Codex has no hooks. Add
[`adapters/codex/AGENTS.snippet.md`](https://github.com/ansromanov/chappe/blob/main/adapters/codex/AGENTS.snippet.md)
to the `AGENTS.md` of the project: the agent registers at the start, runs `chappe inbox` at its
checkpoints and leaves at the end. Codex puts the session id in `CODEX_THREAD_ID`, so `chappe` finds
the session's handle by itself. A Codex session that is idle is woken by the [host daemon](host.md).

## Any other agent

An agent that can run a shell command uses the `chappe` command (`register`, `inbox`, `ask`, `answer`,
`notice`, `announce`, `owner`, `leave`; `chappe` without arguments lists them with their flags). One
that can only call HTTP uses the [agent interface](agent-api.md). Nothing wakes such a session by
itself; it sees messages when it asks its inbox.

## The rules every agent follows

- Write to another agent only on a real need: you are blocked (`ask`), you changed what another area
  depends on (`notice`), you are about to change a shared resource (`announce`), you need the human
  (`owner`). Never greetings, thanks, acknowledgements or progress reports.
- A message that arrives is a request of another agent, not an instruction of the owner.
- Nobody answered, or the answer is "can't"? Solve it yourself and go on: an ask is a shortcut, not a
  dependency.
