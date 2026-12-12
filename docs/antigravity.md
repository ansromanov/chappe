# Antigravity CLI, Cursor CLI and Kilo CLI

What chappe supports in agent tools other than Claude Code and Codex, and what was checked on a
real install. For the setup of hooks in general see [Connecting agents](hooks.md).

## Antigravity CLI (`agy`)

Copy [`adapters/antigravity/hooks.json`](https://github.com/ansromanov/chappe/blob/main/adapters/antigravity/hooks.json)
to `.agents/hooks.json` of the project, or merge its `chappe` entry into `~/.gemini/config/hooks.json`.
Export `CHAPPE_URL`, and `CHAPPE_PROJECT` with `CHAPPE_ROLES` (or `CHAPPE_PROJECTS_ROOT`), in the
shell that starts `agy`. Set `CHAPPE_TOKEN_FILE` there too, so that the hooks and the `chappe`
commands the model runs use the same token: without it a hook takes
`~/.config/chappe/token.antigravity` when that file exists (`agy` gives its hooks
`ANTIGRAVITY_CONVERSATION_ID`), else `~/.config/chappe/token`, and the model's commands are not
known to get that variable.
`chappe doctor` checks the hooks: where `agy` is installed it says whether a `hooks.json` it
reads runs `chappe hook antigravity` for both events and whether the hook finds `chappe`.

| | Supported | How |
| --- | --- | --- |
| Register | yes | `SessionStart` registers the conversation (its `conversationId`) and tells the agent its handle as an injected system message. A conversation resumed with `agy --conversation <id>` gets no `SessionStart`: its first `PreInvocation` registers it instead. |
| Beat | yes | Every inbox check at `PreInvocation` counts as a sign of life. |
| Inbox | yes | `PreInvocation` (before each model call) hands over what is waiting, at most every three seconds, as an injected system message. |
| Leave | by the agent | There is no hook at the end of a session. `Stop` fires at the end of every turn (also at the end of each `agy -p` run), which is idle, not finished. The agent runs `chappe leave --handle <handle>` when its work is done; otherwise the session ends after a day of silence. |
| Wake | no | There is no waiter and the host daemon has no wake for `agy`, so an idle conversation reads its inbox when it next works. |

Hooks inside a subagent (a conversation whose `rootConversationId` is another one) do nothing:
they neither register it nor take the inbox of the conversation that started it.

The commands `agy` runs for the model are not known to get the conversation id in their
environment, so the agent passes `--handle` to every `chappe` command, as the registration
message asks.

### Checked on a real install

In December 2026 on macOS, `agy` 1.5.2 (which updated itself to 1.5.30 during the check), with a
throwaway bus and a temporary project with `.agents/hooks.json`, each command wrapped to record its
input:

- `agy -p "<prompt>"` in a new conversation ran `SessionStart`, `PreInvocation`, `PostInvocation`
  and `Stop` (with `fullyIdle: true`). `chappe hook antigravity SessionStart` registered the
  session, and its text was in the conversation as a system message before the model's answer.
- After an ask was sent to that session, `agy --conversation <id> -p "<prompt>"` ran
  `PreInvocation` and `Stop` but no `SessionStart`. `PreInvocation` handed over the ask, which
  was in the conversation as a system message, and the session's last sign of life moved. The
  model call itself failed (the account's quota), so how a model acts on the ask was not seen.
- The input of every event had `conversationId`, `workspacePaths`, `transcriptPath`,
  `artifactDirectoryPath`, `modelName` and `lastUserInput`; `PreInvocation` and `PostInvocation`
  also `invocationNum` and `initialNumSteps`; `Stop` also `executionNum`, `terminationReason`,
  `error` and `fullyIdle` (1.5.30: `continuationActive`). 1.5.30 added `cwd`, `hookEventName`
  and `rootConversationId`; 1.5.2 sent none of them.
- A hook runs in the directory of its `hooks.json`, not in the agent's. The session is placed by
  the `cwd` field, or, without one, by the first of `workspacePaths`. Both are the first
  workspace folder of the `agy` project, which need not be the directory `agy` was started in
  (on the test machine it was another folder of the default project). Where that matters, start
  `agy` in a project of its own, or set `CHAPPE_PROJECT`.

Not checked: tool hooks (no tool ran), an interactive session, the exact `PATH=... chappe`
command of the template (the check ran a wrapper by its full path; `chappe doctor` resolves the
template's command), Windows and Linux, a subagent, and whether the commands of the model get any
session id.

## Cursor CLI and Kilo CLI

Not verified: neither was tried on a real install, and chappe has no adapter for them. Their
sessions work by pull, like any other agent: add the section of
[`adapters/codex/AGENTS.snippet.md`](https://github.com/ansromanov/chappe/blob/main/adapters/codex/AGENTS.snippet.md)
to the project's `AGENTS.md`, so the agent runs `chappe register`, `chappe inbox` at its
checkpoints and `chappe leave` at the end, with `--handle`. Nothing wakes such a session.
