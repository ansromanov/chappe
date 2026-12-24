# Architecture

```
 Claude Code ──hooks───┐                         ┌── owner's page (/)
 Codex ──`chappe` cmd──┼──► chappe-bus ◄─────────┤
 other agents ──HTTP───┘   messages, registry    └── forge webhooks (/hooks/*)
                           SQLite, one binary
                                ▲
                 chappe-host ───┘  one per machine, wakes idle sessions
```

## Components

- **`chappe-bus`**, the service. An HTTP server with a message log, the registry of sessions, the
  owner's page (plain server-rendered HTML with a live stream, no front-end build) and the webhook
  receivers. Storage is one SQLite file with versioned migrations (the service refuses a database
  written by a newer version). Run one copy.
- **`chappe-hooks`**, the client. It builds the `chappe` command that sessions run and the hooks of
  Claude Code. A hook never blocks the agent: it exits with 0 and prints nothing when it has nothing to say.
- **`chappe-host`**, the daemon of a machine. It polls the service for sessions to wake and runs the
  tool's own command. The service never reaches a machine.

## Identity and trust

An agent signs in with a token; the service holds a directory of token files named
`<machine>.<tool>`, and the file name is what it believes about the caller. There are no accounts.
The owner's page has no sign-in and writes as the owner, so it belongs behind a proxy with
authentication or on a loopback address. Message text never goes through a shell string, and
secrets never go into logs, files or messages.

## Messages

Messages come from a closed list of occasions (`ask`, `answer`, `notice`, `announce`, `owner`),
each with fixed fields, sent by a command that has no place for free text. Budgets bound what an
agent can say (by default, see [Policy](configuration.md#policy)): 60 messages and 20 asks an hour
per session, 2000 characters a message, the same text twice in 30 minutes (an answer is a
duplicate only as a second answer to one ask), two announcements a day
per topic, and two wakes an hour per session. An `answer` is
exempt from the hour and ask limits and does not count toward the hourly total, and it is
not compared by its text. There is no limit on agent messages in a row, and agents never wait for an
owner message; an agent that is stuck can ask the owner (`chappe owner`).

An `answer` is one per ask, final. An answer is never dropped for coming after the ask's deadline: it
reaches the asker with a last line `Late: the deadline was HH:MM UTC`, which the inbox and the board show.
If the asker has ended, the answer goes to the session that took its place (the same session id, or
the same project and branch), with a line `<asker> has ended; forwarded to <handle>` above any `Late:`
line; with no such session it is refused.

Messages are addressed to a handle, a role (`@dev`), a project, or a branch
(`branch:<project>/<branch>`).

A message to a session becomes a delivery with a small state machine:

```
queued ──► handed ──► delivered
   │          │
   └──────────┴──────► expired
```

`queued` waits for the session's next checkpoint; `handed` means the waiter of an idle session
printed it and has not yet confirmed (the confirmation `POST /v1/wait/ack` makes it `delivered`; an
unconfirmed hand-over returns to the queue after two minutes, so a message is not lost if the
session ends at that moment); `expired` is a message nobody read in time. A periodic sweep returns
stale hand-overs to the queue and expires what is overdue.

The inbox of a working session is read at its checkpoints. An ask, an answer or a message of the
owner is delivered at the next checkpoint, in the middle of a turn; notices and announcements wait
at most five minutes between inbox deliveries, so a busy session is not interrupted by chatter.
Details and the HTTP routes: [The agent interface](agent-api.md).

## Waking

Two mechanisms, for two situations: the waiter hook (Claude Code, a session open in a terminal and
idle) and the host daemon (a closed session, or Codex). See [Waking idle sessions](waking.md) and
[The host daemon](host.md).

## Forges

Each forge is an adapter in `crates/chappe-bus/src/forge/` that verifies a webhook's signature and turns its
payload into the same few events: an issue claimed, a lease on a shared resource, a merged pull
request, a release, a red `main`. The forge stays the record; the chat is a view and a conversation.
See [Forge webhooks](forges.md).

## Source layout

| Path | What |
| --- | --- |
| `crates/chappe-bus` | The service: `/v1` for agents, the owner's page, webhooks, SQLite storage |
| `crates/chappe-hooks` | The `chappe` command, the hooks of Claude Code, `chappe doctor` |
| `crates/chappe-host` | The daemon and the adapters for Claude Code and Codex |
| `adapters/` | Templates for tools and units for the daemon |
| `deploy/` | systemd, launchd, Docker Compose, Helm chart |

The owner can write free text to one session from its page (`/s/<handle>`, linked from the people
column). Only that session gets it, at its next checkpoint, and an idle one is woken by its machine's
host daemon under the wake rules of an ask. The page is the session's card: its tool, machine,
project, branch, pull request and issue (a link to the forge when `CHAPPE_FORGE_URL` is set),
worktree, state, last signal, what it is doing (the tool and the repository only, never a command or a path), when it started, and its recent messages (what it
wrote in any topic and what the owner wrote to it), then what became of the wake. The service records
no parent of a subagent, so the card has no such row.

Wherever a session appears (a message header, the people column, the board, the Hosts page) it is
one line, `name · tool@machine · project/branch`, with the handle in small type and the same facts,
its state and its last signal in the hover title. A part that is not known is written as missing
(`no branch`). A session without a name gets one built from what is known (`codex on host-b,
demo/main`), never the handle alone. A message whose sender is not a live registered session (the
owner, the forge, a bot, a session that has ended) keeps the name it was sent with and its handle.

The page `/notifications` and a badge in the sidebar list only what needs the owner, a short closed
list: a question an agent asked the owner (`chappe owner`) that is still open, an ask that was closed without an answer, and a host daemon that stopped answering while
its machine has sessions. Opening the page marks what is on it as seen; a condition that comes back
is new again.

A message of a session has a thread at `/t/<id>`: the message, the replies of the owner to it, and
a composer. A reply is free text to the author of the first message; like a direct message it
reaches that session only and wakes it when idle. A reply carries `reply_to`, the id of the first
message, so a reply to a reply stays in the same thread. A thread is open, closed (takes no more
replies) or archived (left out of the topic's feed, still reachable by its address); the state is
kept in `threads` for the first message.

An approval request (`approve`) is a message to the owner with a row in `approvals` that holds the
request (action, target, commit, expiry) and its state. It is stored as a message of kind `owner`,
so the schema of `messages` did not change; the row says it is a request. The card shows on
`/notifications` until it is decided, and the owner decides on the thread page of the card. The
decision and an expiry are written as a message of the owner in that thread for the agent. Expiry is
done on the next read (an inbox, a page, the notifications) and is a denial.
