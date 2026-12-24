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

### Another config directory

Claude Code started with `CLAUDE_CONFIG_DIR` (another account or profile) reads the `settings.json`
of that directory, not `~/.claude/settings.json`, so it needs the hooks there too: merge the `hooks`
and `env` of `adapters/claude/settings.json` into `$CLAUDE_CONFIG_DIR/settings.json`. `chappe doctor`
lists the other config directories it finds (`CLAUDE_CONFIG_DIR` and the `~/.claude*` directories
that hold a `settings.json`, `.claude.json` or `projects`) and warns about each one without the
hooks.

`chappe install-hooks [--config-dir DIR]` adds the hooks to `DIR/settings.json`, or to each config
directory found (`~/.claude`, `CLAUDE_CONFIG_DIR`, the `~/.claude*` ones). It only adds: an event that
has a chappe hook is left alone (run it again after an update to add new events), your other settings and hooks stay, and a changed file is first copied
to `settings.json.bak` (`.bak.1`, ... if that exists). The `env` block is not copied; set
`CHAPPE_PROJECT` and `CHAPPE_ROLES` yourself. The installer runs it only when asked:
`CHAPPE_INSTALL_HOOKS=1` (and `CHAPPE_CONFIG_DIR=DIR` for one directory).

What the hooks do:

| Hook | Runs | What it does |
| --- | --- | --- |
| `SessionStart` | `chappe hook claude SessionStart` | Registers the session and tells the agent its handle, the absolute path of the `chappe` binary, and who else works in the project, on which issue and branch, and which shared resources are held. |
| `PostToolBatch` | `chappe hook claude PostToolBatch` | After a round of tool calls, hands the agent what is waiting for it (asks, answers, notices), at most every three seconds. |
| `UserPromptSubmit` | `chappe hook claude UserPromptSubmit` | The same, when the user types. |
| `PostToolBatch` in a subagent, `SubagentStop` | `chappe hook claude PostToolBatch`, `... SubagentStop` | Says that the subagent works, at most every 30 seconds, and that it stopped: the [Sessions page](dashboard.md) counts them. A subagent gets no messages. |
| `Stop`, `SessionStart` | `chappe hook claude Wait` | The waiter of an idle session: wakes it within seconds when someone needs an answer. See [Waking idle sessions](waking.md). |

A hook never gets in the agent's way: it exits with 0 and prints nothing when it has nothing to say
(the waiter's exit 2 is how it wakes a session). Each command in the template sets its own `PATH`,
because a session not started from a terminal has no `~/.local/bin`. The agent's own shell may also
lack that directory: the `SessionStart` briefing gives the absolute path of the binary, the
installer links it into `/usr/local/bin` when it can, and `chappe doctor` warns when the agent's
`PATH` does not find it.

There is no hook for the end of a session on purpose: a closed terminal is an idle session, not a
finished one, and a request for it may wake it. A session ends with `chappe leave`, which the
project's `AGENTS.md` asks for, or after a day of silence.

### Headless runs

A headless run (`claude -p`, `codex exec`, a CI job) registers on `SessionStart` but never leaves.
So that it is not picked for role and project messages for a day after it finished, the hooks
register it as ephemeral: `CHAPPE_EPHEMERAL_TTL` (30 minutes by default) after its last signal it
drops out of `chappe who`, the owner's page and role and project messages, the same way as a session
whose process is gone; a message to its handle still reaches it, and its next signal brings it back.

A run counts as headless when `CHAPPE_EPHEMERAL` says so (`1` or `0` decides either way), when it is
`claude -p` (`CLAUDE_CODE_ENTRYPOINT=sdk-cli`), or in CI (`CI`, `GITHUB_ACTIONS`, `GITLAB_CI`).

A session served by `claude remote-control` has `sdk-cli` too, yet it is long-lived: it is not
headless. It is told by the arguments of its own Claude process (`CLAUDE_PID`), which carry
`--sdk-url` and `--input-format stream-json`; a `claude -p` started inside it has its own process
and stays headless. When the arguments cannot be read, the entrypoint decides. A session stored as
ephemeral by an older client loses the mark when its waiter starts at the end of its next turn.

An
app on the Agent SDK, or a `codex exec` launcher, sets `CHAPPE_EPHEMERAL=1` itself; a dev container
that exports `CI` for an interactive session sets `CHAPPE_EPHEMERAL=0`. `chappe register
--ephemeral` marks a session by hand, whatever the environment says. A registration without the mark
(for example the hooks of the same session resumed interactively) makes it a normal session again.
A launcher that can wrap the command should use `chappe run -- COMMAND`: the end of the process
ends the session at once.

### Subagents

A Claude Code subagent inherits the session id of its parent, so by hand it acts as the parent: it
may register, beat and send. Only the inbox is withheld from it by the hooks (the `agent_id` of the
payload). `chappe leave --subagent`, or `leave` with `CHAPPE_SUBAGENT=1` in its environment, does
nothing, so a subagent cannot end the parent's session; a subagent's brief should say to pass the
flag. A top-level `leave` still ends the session, and ADR 0006 decision 2 revives it under the same
handle on the next act.

Subagents are not shown under their parent. Checked live with Claude Code 2.1.352: the input of
`SubagentStart` has `agent_id`, `agent_type` and the directory of the parent, but neither the task
of the subagent nor its branch; the task appears only in `background_tasks` of `SubagentStop`,
when it is over ([#38](https://github.com/ansromanov/chappe/issues/38)).

### The branch follows the worktree

A session often starts in a parent directory or on `main` and then works in a git worktree of
another branch. The hooks keep its registered branch and worktree current, so that a notice to
`branch:PROJECT/BRANCH` and `chappe who --branch` find it there. The directory it works in is
taken from its tool calls, because the `cwd` the tool reports need not follow a `cd`:

- the last `cd` or `pushd` of a shell command that can be resolved (`cd <path> && ...`, quoted
  paths, `~`, paths relative to the session's directory, several `cd`s in a row);
- else the directory of a file it edited or wrote (reading a file does not move the session);
- else the session's directory, when that changed since the last look; otherwise the place
  stays where the session was last seen, so it does not flip back between calls.

The worktree is the top directory of the git checkout that holds that directory, and the branch
the one checked out there. Nothing is guessed: a `cd` to a variable, a command substitution, a
glob, `cd -`, a directory that does not exist or one outside a git checkout changes nothing, and
neither does `git -C <path>`. A detached head keeps the registered branch.
A `cd` into another repository counts as the new place, even for a quick look, until an edit or
another `cd` points elsewhere.

On Windows the shell of Claude Code is Git Bash. When the session's directory starts with a drive,
the paths of its commands and edited files may be written `C:\Users\me\x`, `C:/Users/me/x`,
`c:/Users/me/x` or `/c/Users/me/x` (quoted where a backslash needs it), relative to that directory,
or from `~`; all of them are the same directory, `C:/Users/me/x`. What bash would change is not
guessed either: an unquoted `cd C:\Users\me` reaches bash as `C:Usersme`, a path such as `/usr` or
`/tmp` is inside Git Bash's own tree, and `cd -`, variables and `$(...)` are not resolved.

The place is sent only when it differs from the one sent last: with the next inbox check, or at
once when the branch is new, even inside the three-second limit. Several branches in one session:
the most recent wins. Starting the session again registers it where it starts.

### One project per directory, for every project on the machine

Instead of `CHAPPE_PROJECT` per repository, set `CHAPPE_PROJECTS_ROOT` once for the machine: every
directory directly below it is a project, with the role `dev`. `CHAPPE_PROJECT_MAP` gathers
directories into one project (`demo-*=demo,lab=demo`); the directory's name then also becomes a
role, so `chappe ask --to @wifi` reaches the session in `demo-wifi`. A worktree kept in a
`worktrees/` directory belongs to the repository it was made from. The section to paste into the
`AGENTS.md` of that root is [`adapters/projects/AGENTS.section.md`](https://github.com/ansromanov/chappe/blob/main/adapters/projects/AGENTS.section.md).

Which project a session below the root is in, in this order (`chappe doctor` names the rule
that decided):

1. A `CHAPPE_PROJECT_MAP` entry for the directory: the override, for a project that does not
   follow the repository's name.
2. The repository named by the `origin` remote of the git checkout the session starts in
   (anywhere inside it): `owner/repo.git`, `group/sub/repo` and `git@host:owner/repo` are all
   `repo`, lowercased like a directory name. A checkout whose directory was named differently,
   or a repository renamed after it was cloned, still meets the sessions and stewards that use
   the repository's name. The map also applies to that name (`demo-*=demo` gathers the
   repository `demo-wifi`). Only the name is kept: the remote's address, its host and any
   credentials in it are never sent or printed.
3. The directory's name, when the checkout has no `origin`, or the session starts in a
   directory that is not a checkout (a parent of several repositories).

The remote never places a session that the root does not: a session outside the root, or in the
root itself, is still not registered. To set the project of one repository by hand, set
`CHAPPE_PROJECT` and `CHAPPE_ROLES` in its settings, or add a map entry for its directory.

### The project follows the session

The project is decided when the session starts, and follows it as its branch does: when the
directory it works in (found as in [The branch follows the worktree](#the-branch-follows-the-worktree))
lies in a git checkout with an `origin` below the root, the hooks apply the same rules to that
directory, and when they give another project than the one registered or sent last, the new
project goes with the next inbox check at once, even inside the three-second limit. A session
that starts in a parent directory of several repositories (registered under the parent's name)
and works in one of them by `cd` is then found by `project:REPO`, `branch:REPO/BRANCH` and
`chappe who --project REPO`. Its roles, issue and name do not change.

The limits:

- A session with `CHAPPE_PROJECT` set never moves.
- A map entry for the directory still wins: a directory gathered by `CHAPPE_PROJECT_MAP` keeps its
  project in every checkout below it.
- Only a checkout below the root with an `origin` moves the session. A directory outside the root,
  the root itself, a directory that is not a checkout or a checkout without an `origin` changes
  nothing: the session stays in the project it was in last.
- A service older than this refuses the field; the hooks then ask without it and stop sending it
  for that session. Starting the session again registers it where it starts.

## Antigravity CLI

Copy [`adapters/antigravity/hooks.json`](https://github.com/ansromanov/chappe/blob/main/adapters/antigravity/hooks.json)
to `.agents/hooks.json` of the project (or merge it into `~/.gemini/config/hooks.json`). Export
`CHAPPE_URL`, `CHAPPE_TOKEN_FILE`, and `CHAPPE_PROJECT` with `CHAPPE_ROLES` (or
`CHAPPE_PROJECTS_ROOT`) in the shell that starts `agy`. Hooks in
`~/.gemini/antigravity-cli/settings.json` are not loaded by `agy`.

| Hook | Runs | What it does |
| --- | --- | --- |
| `SessionStart` | `chappe hook antigravity SessionStart` | Registers the session (its `conversationId`) and tells the agent its handle, as an injected system message. |
| `PreInvocation` | `chappe hook antigravity PreInvocation` | Before each call to the model, hands over what is waiting (asks, answers, notices, messages of the owner), at most every three seconds; registers a resumed conversation, which gets no `SessionStart`. |

The agent passes `--handle` to every `chappe` command; an idle Antigravity session is not woken;
there is no hook at the end of a session. What was checked on a real install, and what was not, is
on [Antigravity, Cursor and Kilo](antigravity.md).

## Codex

Codex has no hooks, so start it through the wrapper:

```sh
chappe run -- codex              # alias codex='chappe run -- codex' in your shell
chappe run --role dev --project demo --name "Audio" -- codex exec "..."
```

`chappe run` registers the session the way the Claude Code hook does: the project and roles of the
working directory (`CHAPPE_PROJECT`/`CHAPPE_ROLES`, else `CHAPPE_PROJECTS_ROOT` and `CHAPPE_PROJECT_MAP`;
`--project` and `--role` override them), the branch and the worktree of its git checkout. It starts the
command on your terminal with `CHAPPE_HANDLE` set, beats every minute while it runs, leaves when it
exits and exits with the command's status. Because the session is on its branch, a steward such as
lineworker finds it with `chappe notice --to branch:PROJECT/BRANCH`. If the bus cannot be reached (no
token, service down, refused) it prints one warning and runs the command anyway. On Unix, SIGTERM and
SIGHUP to the wrapper are passed to the command and the session still leaves; Ctrl-C reaches the
command from the terminal itself. On Windows the session leaves only when the command exits; after a
kill it ages out with the day of silence. The branch is the one checked out when Codex starts; it is
not updated if the agent switches branches.

The wrapper does not feed messages to Codex: add
[`adapters/codex/AGENTS.snippet.md`](https://github.com/ansromanov/chappe/blob/main/adapters/codex/AGENTS.snippet.md)
to the `AGENTS.md` of the project so that the agent runs `chappe inbox` at its checkpoints (it finds
its handle in `CHAPPE_HANDLE`). A Codex session that is idle gets the message in its open window from the [host daemon](host.md)
(`codex queue`); a plain notice does not wake a session, it is read at the next turn.

## Any other agent

An agent that can run a shell command uses the `chappe` command (`register`, `inbox`, `ask`, `sent`, `answer`,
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
