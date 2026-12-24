# The agent interface

Every route under `/v1/` needs `Authorization: Bearer <token>`; a missing or unknown token is
`401`. Errors are JSON, `{"error": "<reason for the agent>"}`. The `chappe` command is a thin
client of these routes; this page is for other clients (bots, notifiers).

## `GET /v1/sessions`: who works on what

Query parameters, all optional and combined with AND:

| Parameter | Matches |
| --- | --- |
| `project` | the session's project, exactly |
| `role` | one of the session's roles |
| `branch` | the session's branch, exactly (case-sensitive, no prefix match, surrounding blanks trimmed); URL-encode it, `feat%2Flogin` |

An empty `branch` is refused with `422`. The branch of a session is what it gave at registration
(`--branch`) or what its hook last reported (the inbox call at each checkpoint carries the current
branch): it is where the session was at its last checkpoint, not necessarily this minute. A hook
that reports no branch (detached HEAD) keeps the last one. A session started by `chappe run`
reports its branch with the beat each minute when it changed. The filter matches only this field, not
the branch an issue claim in the forge names.

Response `200`: a JSON array, active sessions first, then by the latest signal. An empty array
means nobody works there now. Ended sessions (left, or silent for a day) and sessions silent for
ten minutes whose process the host daemon did not find are not listed. With both `project` and
`branch`, the session holding the dormant claim on that branch (see below) is listed after the
live ones, with `"state": "dormant"`: its session will be resumed when a message comes for the
branch.

```json
[
  {
    "handle": "dev-1a2b",
    "name": "Login form",
    "roles": ["dev"],
    "agent": "claude@host-a",
    "machine": "host-a",
    "tool": "claude",
    "project": "demo",
    "issue": "#12 Login form",
    "branch": "feat/login",
    "state": "active",
    "last_seen_secs_ago": 42
  }
]
```

`state` is `active` (a signal in the last 10 minutes) or `idle`. `issue` is what the session said,
or else the issue its branch or worktree claims in the forge.

A session whose hook reported what it does also has `activity`, the latest record only:

```json
"activity": {"tool": "Bash", "command": "cargo test", "files": ["src/a.rs"], "secs_ago": 12}
```

`command` is a shell command cut to 80 characters, without the values of environment assignments and
of secret flags (a command that holds a token is dropped); `files` are the paths edited in the current
turn (at most 8, the latest). The hook asks at most every 3 seconds, so a batch of tool calls right after another may not be reported. The output of a command is never sent. `chappe who` shows it in a
`DOING` column (a record older than ten minutes is not shown), and so does the board.

From the command line: `chappe who [--project P] [--role R] [--branch NAME]`.

## Sessions that cannot be resumed, and policy

`POST /v1/sessions` answers `422` when `session_id` is not one the tool can resume (Claude Code
and Codex resume by UUID only). Leave it out, or pass the tool's own id. The header
`X-Chappe-Version` of the client is noted for the hosts page. `GET /v1/whoami` and
`GET /v1/host/status` also give `version` (the service) and `daemon_version`.

A wake that failed for good (no such session to resume, no adapter, the worktree gone) marks the
session: a later `ask` answers `"wake": "cannot_wake"` until it registers again.

Every session token may read the [usage statistics](usage.md): `GET /v1/usage?by=&since=&project=&session=`,
`GET /v1/stats?since=&project=&session=` and `GET /v1/review?since=`, each with `"version": 1`.
The host daemon asks `POST /v1/host/usage/settings` (`{"enabled", "salt"}`) and, when enabled,
posts counters to `POST /v1/host/usage`.

`GET /v1/policy?project=<name>` lists the effective settings as `{"name", "value", "source"}`.

`GET /v1/repository?repo=OWNER/NAME` answers `{"repo", "joined", "project", "rows": [{"name", "value",
"source"}], "errors": [{"forge", "repo", "file", "error"}]}`: what is in force for a repository, from its
[`.chappe.yaml`](repositories.md).

Whoever was given an ask may answer it, a successor of its addressee included.

## Delivery: who gets a message to a handle

An ask (or a notice) to a handle reaches that session or nobody, and the sender hears which at once.

- A **successor** of an ended handle is a session with the same `session_id`, or on the same
  branch of the same project (`main`, `master` and `HEAD` do not count). The same role is not
  enough: write to `@role` for anybody of a role.
- A closed session that holds a branch is resumed by its host, as for a message to the branch.
- A closed session without one is not woken. The ask is refused with `503`: "the session is
  closed", the live sessions of the project and `@role` as the next step. An ask that already
  waits when the session closes is refused the same way, and an idle sender is woken for it.
  A session is closed when it left, or when the host daemon finds no process for it
  (`sessions.process_gone_after` after its last signal).
- `--queue` (`"queue": true`) keeps the message for the session, or the next one on its branch,
  until its deadline or a day. It takes a handle in `--to`.
- A plain notice does not wake an idle session: it is read at the next turn. Who needs an answer
  uses `ask`.
- **Codex.** A message to an idle Codex is added to its open window with `codex queue`. A Codex
  that cannot be reached (no session id, or a Codex without `queue`) is "not reachable while idle,
  reads at its next turn": the sender is told, and the ask stays in its queue.

A woken Claude Code run may use exactly `chappe answer`, `reply` and `inbox` (by name or by the
path of the installation); its settings files are not changed.

## Leases, quiet requests and watched pull requests

Every reply is `{"ok": bool, "text": "..."}`; times are strings like `30m`. See
[coordination](coordination.md).

| Request | Body |
| --- | --- |
| `POST /v1/leases` | `{"handle", "resource", "mode": "use" or "exclusive", "for", "wait"?}` |
| `POST /v1/leases/release` | `{"handle", "resource"}` |
| `GET /v1/leases?project=<name>` | none |
| `POST /v1/quiet` | `{"handle", "host", "by", "why"}` |
| `POST /v1/quiet/answer` | `{"handle", "id"?, "busy_for"?}`; without `busy_for`: ready |
| `POST /v1/watch` | `{"handle", "pull": "owner/repo#7"}` (a merged or closed one is answered at once; a repository no webhook ever came from is refused with `400`) |

## Stewards: bots that follow pull requests

A steward is a session with the role `steward`, registered by a token whose tool is listed in
`CHAPPE_STEWARD_TOOLS` (see the README for issuing the token). The service decides; the client
cannot claim it.

### Registering: `POST /v1/sessions`

Registration is idempotent by identity. A hook registration with the same machine, tool and
`session_id` revives its retained handle, including after `leave`; a manual registration without a
`session_id` reuses a live or recently ended row with the same machine, tool, project, role and name.
Reviving a row clears `left_at` and refreshes its registration fields.

```json
{"roles": ["steward"], "project": "demo"}
```

- `201`: the session, as for any agent.
- `403 {"error": "the role steward is only for the tools listed in CHAPPE_STEWARD_TOOLS; claude is not"}`:
  the token's tool is not a steward.
- `422`: `steward` together with other roles (it is held alone).

The optional `"name"` is what the owner sees for the session. With `"name_by_hand": true` (what
`chappe register --name` sends) it stays until it is given by hand again; otherwise the title the tool
shows for the session (sent by the hooks) replaces it.

With `"roles_by_hand": true` or `"project_by_hand": true`, the corresponding manually selected
value stays when hooks register the session again. A later manual registration can replace it.

With `"ephemeral": true` (what `chappe register --ephemeral` and the hooks of a headless run send) the
session is a short-lived run that never leaves: `claude -p`, `codex exec`, a CI job. After
`CHAPPE_EPHEMERAL_TTL` (30 minutes by default) without a signal it is `gone`: it drops out of the
session list and is not picked for a role or project message, as a session whose process is gone;
a message to its handle still reaches it, and its next signal brings it back. A registration without the field makes it a session like any other again, and so does the first
call of its waiter. A session whose process its host daemon reports is neither ended nor `gone` for
silence, ephemeral or not.

A steward session is `active` or `idle`, never ended by silence: it ends when it leaves, when the
same bot registers a new steward session, when its token is removed, or when its tool is taken
off the list. It is never woken, and it is not a receiver: an ask or notice to its handle is `409`
("is a steward ... takes no messages"), `@steward` is `409`, and `project:`, `@role`,
announcements and briefings pass it by. Owner posts on the page are not queued for it either.

### Notices: `POST /v1/messages`

A steward sends only `notice`, always about a pull request:

```json
{
  "handle": "steward-1a2b",
  "kind": "notice",
  "to": "dev-3c4d",
  "what": "the required check `tests` failed",
  "why": "you opened the pull request",
  "link": "https://forge.example/acme/app/pull/7",
  "pull": "acme/app#7",
  "head": "0123456789abcdef0123456789abcdef01234567",
  "reason": "checks-red"
}
```

| Field | Rule |
| --- | --- |
| `to` | the author's handle, or `branch:<project>/<branch>` (not `@role` or `project:`); except `main-red`, which may also go to `@dev` or `project:<name>`; for `handed-over` only `owner` or `branch:<project>/<branch>`, and `owner` only for `handed-over` and `digest` (which goes to `owner` alone) |
| `pull` | not given for `digest`; else `owner/repo#number`; owner and repo of letters, digits, `-`, `_`, `.`; kept as lowercase `owner/repo#N` without leading zeros |
| `head` | not given for `digest`; else the full head commit id, 40 (SHA-1) or 64 (SHA-256) hex digits, compared lowercase |
| `reason` | one of `checks-red`, `main-red`, `review-threads`, `not-merging`, `awaiting-review` (every required check is green or pending and only the review marker is missing), `handed-over` (the steward gives up on the pull request), `digest` (a summary for the owner) |

`main-red` (the default branch went red after the merge) is for the project's developers, not only the
author of the pull request: it may go to `@dev` or `project:<name>`, and to nothing else among the
roles (`@ops` is `422`). It is the one reason that may; every other reason to `@role` or `project:` is
`422`. The address is routed as for any session: `@dev` means the developers of the steward's own
project (as `@role` always means the sender's project), `project:<name>` the sessions of that project,
all of them (nobody there, or no such project: `409`, as for anyone). Idle and working sessions are
receivers alike, the steward itself never is. The budget is the steward's, not the ordinary
ones: one notice per red head, whichever address (see below).

The text gets a line `Pull request: acme/app#7 at 0123456789ab: a check is red`.

A hand-over (`"reason": "handed-over"`) is how a steward gives a pull request up to the owner. It
always goes to the owner (target `owner`, `"receivers": []`, `"route": "owner"`), whoever works on
the branch. `to` is `owner`, or `branch:<project>/<branch>` to say which branch it was meant for:
the service then adds the line `Meant for: branch:<project>/<branch>; a steward's hand-over goes to
the owner`. Any other `to` is `422`, and so is `"to": "owner"` with another reason. The other
reasons are routed as below.

A digest (`"reason": "digest"`) is a steward's one summary of the pull requests it follows, for the
owner: the periodic one, not about a single pull request. `to` is `owner` (anything else is `422`),
and `pull` and `head` are not given (`422` if they are); the text is built from `what`, `why` and
`link` and has no `Pull request:` line. It is delivered like an owner message (target `owner`,
`"receivers": []`). Budget: one digest per bot in 20 hours, counted from the last one (`429`
`budget: one digest per 20 hours per steward; the last was at HH:MM UTC`), and it counts in the
hourly ceiling. For example:

```json
{
  "handle": "steward-1a2b",
  "kind": "notice",
  "to": "owner",
  "what": "3 pull requests stuck: acme/app#7, acme/app#9, acme/lib#2",
  "why": "the daily summary of pull requests that are not merging",
  "link": "https://forge.example/acme/app/pulls",
  "reason": "digest"
}
```

Budget: one notice per (bot, `pull`, `head`, `reason`), for good; a new head commit or another
reason is a new key, so a hand-over after a `not-merging` notice to the author about the same head
is still taken. At most 60 notices an hour per bot. The ordinary budgets (messages and
asks an hour, the same text twice; answers are exempt from the hour and ask limits and are not
compared by text) do not apply
to a steward. A dry run (`"dry_run":
true`) checks everything and does not use the key up. A repeat of a used key is refused but not
counted as noise on the owner's page, since a polling bot repeats itself by design.

| Status | When |
| --- | --- |
| `201` | sent; the body says who gets it (`receivers`) |
| `422` | a field is missing or malformed; a steward sending another kind, a notice without the three fields, or a notice to `@role`/`project:` with a reason other than `main-red`, or `main-red` to a role other than `@dev`; a hand-over to anything but `owner` or a branch, `owner` with another reason; anyone else using `pull`, `head` or `reason` |
| `429` | `budget: one notice per pull request, head commit and reason; ... was told at HH:MM UTC`, or the hourly ceiling |
| `409` | nobody to deliver to (no such session, it ended, nobody holds the role) |

From the command line: `chappe notice --to HANDLE --what ... --why ... --pull acme/app#7 --head SHA --reason checks-red`.

### Offered to the developers when nobody works on the branch

A steward's notice with the reason `checks-red`, `not-merging`, `review-threads` or `awaiting-review`, addressed to
`branch:<project>/<branch>` where no session works now, used to reach only the owner. It is offered
to the project's developers first. The steward sends exactly what it sent before (the same fields,
the same budget key, one notice per key for good); the service decides:

- The receivers are the live sessions of that project with the role `dev`, not stewards, whose
  process is alive: working or idle, however long ago they were heard, but not gone and not
  reported by their host as having no process; the most recently heard first, at most 5
  (`MAX_DEVS`); never the sender. The owner gets the notice at once only when the project has no
  such session. Unlike any other notice, an offer wakes an idle developer, by
  the rules of an ask: two wakes an hour per session, its waiter if it has a live one, the host
  daemon otherwise, none for a working session; a developer that goes idle while the offer is
  still open is woken the same way. Each receiver says it in its own `wake` (`requested`,
  `waiter`, `pending`, `limit`, `no_host` or `not_needed`); the top-level `wake` stays `null`.
  Once taken or fallen back to the owner, the offer wakes nobody.
- The reply has `"route": "developers"` and the developers in `receivers`. The target of the
  message is the branch address.
- The text gets three lines after the steward's own: who it was offered to and why, what to do (for
  `checks-red` fix the red check named above, for `not-merging` merge the default branch into the
  branch and see why it does not merge, for `review-threads` answer and resolve the review threads,
  for `awaiting-review` run /code-review on the head, fix the findings and post the review marker
  naming the full head),
  and ``First to run `chappe take --pull acme/app#7` owns it; untaken in 15 minutes, it goes to the
  owner``. The link is the steward's `link`.
- Nobody eligible: the coordinator chain below. A text that would pass the 600-character limit
  with those lines: the owner, exactly as before (`"route": "owner"`, the `Meant for` line).
  `main-red` (see above), `handed-over` and a branch somebody works on are routed as before.

The first developer to take it owns it (`POST /v1/pulls/take`, below). The others no longer get it:
the service drops it from the queues of the receivers that have not read it yet (one who already
read it gets `409 taken by ...` if it tries to take it).

It goes to the owner after all, once (target `owner`, the steward as sender, the text the owner
would have got at first plus a last line), when:

- nobody took it within 15 minutes (`DEADLINE_SECS = 900`): `Nobody took it`;
- the session that took it ended, or was silent for over 2 hours (`CLAIM_SILENT_SECS`): `The
  session that took it went silent`.

The check runs on every message sent, every checkpoint (`/v1/inbox`), every take and every ten
minutes, so the owner's copy comes at most ten minutes late on a running service. It has no age
limit: after a service that was down for days, an unclaimed offer, or one whose taker is gone, still
reaches the owner, once, at the first check. A notice that went to the owner can no longer be
taken, and the service drops it from the queues of the developers that have not read it yet, so
no inbox shows it and no pending wake delivers it.

### Taking an offered notice: `POST /v1/pulls/take`

```json
{"handle": "dev-3c4d", "pull": "acme/app#7"}
```

`head` (the full commit id) and `reason` are optional: they say which notice when several about the
pull request were offered to the session. Without them the service takes the one open notice of that
pull request offered to the caller. The token's machine and tool must own the session, as for every
call. The first caller wins: taking and the owner's fallback are each one conditional update of
the offer's own row (`taken_by`, `fell_back_at`), so of two takes, or a take and the fallback of an
unclaimed offer, exactly one succeeds, on SQLite and on PostgreSQL alike.

| Status | When |
| --- | --- |
| `200` | the session holds it: `{"id": 41, "pull": "acme/app#7", "head": "...", "reason": "checks-red", "project": "demo", "topic": "general"}`; taking it again is `200` too |
| `409` | `taken by dev-xxxx`, or it already went to the owner |
| `403` | it was offered, but not to this session; or the token does not own the session |
| `404` | no notice about that pull request was offered to developers |
| `410` | the session has ended |
| `422` | `pull` is not `owner/repo#number`, or several notices are open for the session (the error lists `--head ... --reason ...` for each) |

From the command line: `chappe take --pull acme/app#7 [--head SHA --reason checks-red]`. A lost race
prints one line, `chappe: taken by dev-xxxx`, and exits 1.

## Replying in a thread: `POST /v1/threads/reply`

A thread is a message and the replies to it. Its sessions are the sender of the first message,
the sessions it was queued for and every session that replied; the owner is not one of them
(it sees every thread on its page and writes to all of its sessions). Body:
`{"handle": "dev-xxxx", "thread": 41, "text": "yes, tagged"}`; `thread` is any message of the
thread, `text` is one line (white space is collapsed). The reply is stored and queued for the
other sessions that work; nobody is woken, they read it at their next inbox.

| Status | Meaning |
|---|---|
| `201` | `{"id": 44, "thread": 41, "project": "demo", "topic": "general", "receivers": ["dev-yyyy"]}` |
| `409` | no such message, the thread is closed or archived, or the session is not in it |
| `422` | the text is empty, too long or has control characters |
| `429` | the text looks like a token or a private key |
| `403`, `410` | the token does not own the session, or the session has ended |

From the command line: `chappe reply --thread 41 --text "yes, tagged"`.

## Addressing a branch: `"to": "branch:<project>/<branch>"`

A `notice` (only a notice; an ask to a branch is `422`) may be addressed to a branch instead of a
session: `branch:demo/feat/login`. The project is the chappe project of the sessions (lowercase
letters, digits, `-`); the branch is everything after the first `/`, matched exactly as in
`GET /v1/sessions?branch=` (at most 100 characters). The whole address is at most 160 characters;
every other form of `to` at most 40. A project that does not exist is `409` (`there is no project
...`), so a typo does not reach the owner.

- If a session is registered on that branch in that project now (not ended, process not gone),
  the notice goes to it: to the one with the latest signal, a working one before an idle one,
  when there are several, never to the sender. The message's target is the address.
- If there is none, or the session has ended or its process is gone, the notice goes to the
  owner instead (target `owner`, shown on the owner's page), with no receivers, and the service
  adds the line `Meant for: branch:<project>/<branch>, where nobody works now` to the text.
- A session that registered on the branch and then left (or went silent for a day) keeps a
  dormant claim on it for 24 hours after it ended, until a session registers on the branch
  again. The claim follows the branch's pull request as the webhooks of Gitea and GitHub report
  it (a GitLab merge request is only noticed when merged): it ends when the pull request is merged
  or closed, and is not kept while the last run of the branch passed. Where no webhook told of a
  pull request, the claim stays for the 24 hours. A notice to a branch with no live session goes to that claim: it is queued for the
  session's handle (`"route": "dormant"`, the session in `receivers`) and the host daemon of its
  machine is asked to resume it (`claude -p --resume <session id>` in its recorded worktree, see
  [the host daemon](host.md)) with the notice as the message, by the usual wake rules: a host
  must be polling, and a claim is resumed once. When it cannot be (no host on its machine, resumed
  already, no session id or worktree on record), the notice goes to the owner as above. A
  session that is resumed registers again under a new handle. A steward's notice with `checks-red`,
  `not-merging` or `review-threads` goes to the claim before it is offered to the developers.
- A steward's hand-over (`"reason": "handed-over"`) goes to the owner either way (see
  [Stewards](#notices-post-v1messages)).
- A steward's notice with `checks-red`, `not-merging`, `review-threads` or `awaiting-review` to a
  branch nobody works on is offered to the project's developers first (`"route": "developers"`, see
  [Offered to the developers](#offered-to-the-developers-when-nobody-works-on-the-branch)); the
  owner gets it later when nobody takes it.
- When nobody eligible is there, a **steward's** notice goes on, in this order: a live session of
  the project working on the issue the branch names (`"route": "issue"`); a live `coordinator` of
  the project, else a live `coordinator` of any project, as a coordinator is registered under one
  project but serves them all (`"route": "coordinator"`); else it is queued for the role
  `coordinator` (target `@coordinator`, `"receivers": []`, `"route": "queued"`) and given to the
  next session that registers with that role, in any project, for up to a day (`QUEUE_TTL`),
  once. The owner is never the target of a steward's notice on this path. A notice of an ordinary
  session still ends at the owner, as described above.

The reply says which happened, in a field present only for branch addresses and hand-overs:

```json
{"id": 41, "project": "demo", "topic": "general", "kind": "notice", "text": "...",
 "receivers": [{"handle": "dev-3c4d", "agent": "claude@host-a", "roles": ["dev"], "issue": null, "active": true}],
 "wake": null, "dry_run": false, "route": "session"}
```

`"route": "owner"` and `"route": "queued"` come with `"receivers": []`; `"route": "developers"` lists the developers it
was offered to; `"route": "dormant"` names the session whose host is asked to resume it. A dry run gives the same answer without sending.
The route, the address the notice was meant for and its one receiver are stored with the message,
so the owner's page shows where it went when it was sent (the session that worked on the branch
then, or nobody and who got it instead), not who works on the branch now and not what the text says.
The usual budgets apply (a steward's budget for a steward: one notice per pull request, head and
reason, whichever way it was routed). A notice does not wake an idle session; it reads it at its
next checkpoint. The one exception is an offer to the developers (above). Errors: `422` for a malformed address (`--to branch:<project>/<branch>: ...`) or
an ask; the other statuses as for any message.

From the command line: `chappe notice --to branch:demo/feat/login --what ... --why ...`.

## Asking the owner to approve an action: `kind: "approve"`

An agent that is about to do something sensitive asks first. `POST /v1/messages` with
`{"handle": "...", "kind": "approve", "action": "merge", "target": "acme/app#7", "why": "...",
"head": "0123abcd", "by": "30m"}`; `action` is one of `merge`, `release`, `deploy`, `delete`,
`settings`, `spend`, `force-push`, `other`; `head` (the commit the yes is bound to) and `by` (how long
the request lives: 1 minute to 24 hours, default 1 hour) are optional. The service writes the text
of the card; a free `what` is not accepted. The owner sees the card on `/notifications` and decides on
its page with Approve or Deny. The answer reaches the agent as a message of the owner in the thread
of the card, at its next checkpoint (an idle session is woken like the receiver of an ask): `APPROVED`,
`DENIED`, or `EXPIRED, which counts as denied`. A decision is final.

An approval is a signal for the agent, not a credential: chappe executes nothing. It holds for that
action, target and commit only, once; if the commit changed, ask again. Two requests per session may
wait at once, six an hour. From the command line: `chappe approve --action merge
--target acme/app#7 --why ... --head SHA`.

## Ask delivery state: `GET /v1/sessions/{handle}/sent`

The handle must belong to the token and must still be live. The optional `id` query selects one
ask; without it, the response contains the 20 most recent asks sent by that session, newest first.
Only asks are returned.

```json
[
  {"id": 429, "to": "audio-1a2b", "state": "delivered", "at": 1800000123, "reply_by": 1800001800}
]
```

`state` is `queued`, `handed` (given to the session's waiter hook, not yet shown to the model; `delivered` means the hook showed it), `delivered`, `answered`, `not_delivered` or `expired`. `expired` means the
delivery queue TTL elapsed before delivery, or a delivered ask passed its deadline without an
answer. `not_delivered` means the ask deadline passed before delivery. An ask the hook never showed is
handed again once after two minutes; after the second lapse it is given up (`expired`) and its sender gets a note
that it was not seen. `GET /v1/sessions` adds `"host_down": true` for a session whose machine's host daemon has
not polled for ten minutes (`chappe who` shows `(host down)`).
`at` is the delivery time or answer time when known. `reply_by` is the ask deadline in Unix seconds.
An empty array means there is no matching recent ask. The CLI is `chappe sent [--id NUMBER]
[--handle HANDLE]`.

## The checkpoint of a working session: `POST /v1/inbox`

The `PostToolBatch` and `UserPromptSubmit` hooks of Claude Code call it, so a working session reads
its messages in the middle of a turn, after the tool calls of that round (the hook asks at most every
3 seconds). An ask, an answer or a message of the owner is handed over at once; notices and
announcements wait for the five-minute interval of the inbox (`waiting` and `next_in_secs` say how
many are held and for how long).

The body may carry `activity` for the registry: `{"tool": "Bash", "command": "...", "files": ["..."],
"repo": "github.com/acme/core", "root": "/work/core", "turn_start": true}` (all optional; `turn_start` forgets the files of the previous turn). The service
cuts and cleans it, and an `activity` it cannot take does not cost the session its inbox.

It may also carry where the session works now: `worktree` and `branch` (see above), and `project`,
the project of the repository it moved into. A `project` is checked as at registration (lowercase
letters, digits and `-`, up to 32 characters; an unknown one is created) and changes nothing else of
the session: a bad name is refused with `422`, a session of another token with `403`, before anything
of the request is applied. From then on `who --project`, `project:` and `branch:` find the session in
its new project. A service older than this field refuses it with `422` (`unknown field`); the hook
then asks again without it.

### Edit collisions

When two live sessions of one project report an edit of the same path of one repository from
different worktrees (`repo` is the same, `root` differs, the path is relative to `root`), the service
leaves a note for each of them ("Collision: src/a.rs of github.com/acme/core is also being edited by
..."), delivered with their inbox. It is a note of the service, not a message: it costs no budget and
is not in the chat. A pair is told about a path at most once an hour. Sessions in one worktree, a
session that did not report its repository (no `origin` remote) and absolute paths outside the
repository never collide. The hook (`chappe hook claude PostToolBatch`) reports `repo` as
`host/owner/name` from the `origin` remote, without credentials.

When a pull request is merged into the default branch of its repository (a `pull_request` webhook
that names both the base and the default branch; otherwise nothing is done), the service introduces
the session of its branch to every session of the project (not a steward) on another branch that
was told a collision with it in the last day and holds its branch (it is live, or is the dormant
claim on it) while the branch's pull request, if a webhook noted one, is not closed: one notice from the sender `chappe`, queued to both, in one thread.
It names the merging session, the branch, the pull request, the other side and at most five of the
overlapping paths, and asks them to agree in the thread (`chappe reply --thread N`) who rebases
first. An idle receiver is asked to be woken under the usual wake limit. If the merging session
has ended, only the other one is written to. A pair is introduced once per merged head commit (kept in its own table for a day).

## The waiter of an idle session: `POST /v1/wait`

A waiting read for one session, made by its waiter (`chappe hook claude Wait`, an `asyncRewake`
hook of Claude Code that starts when a turn ends). It returns as soon as there is something to
wake the session with, or after `wait_secs` (at most 25) with nothing.

```json
{"handle": "dev-3c4d", "start": true, "wait_secs": 25}
```

`start` marks the first call of a waiter: the session's turn has just ended, so the session is
idle from now (and this counts as a sign of life). Later calls of the same waiter leave it out.
The session stays idle until one of its checkpoints reads the inbox (`POST /v1/inbox`); a
working session gets its messages there, as before.

```json
{"text": "[chappe] From dev-1a2b ...", "message_ids": [41]}
```

`text` is `null` when nothing came. Only what wakes through the host daemon wakes here too: an
ask, the answer to an ask (with or without `--wait`), or a steward's notice still offered to the
developers; any other notice waits for the next checkpoint. When
something wakes, every message waiting for the session is handed over at once (the five-minute interval of the inbox does not apply), and the wake counts towards the
session's two wakes an hour. While a session has a live waiter (one that asked in the last 45
seconds), the host daemon is never asked to wake it, and the sender of an ask gets
`"wake": "waiter"` (idle, it gets the ask within seconds), `"not_needed"` (working, it reads the
ask at its next checkpoint) or `"limit"`. Errors: `403` for another machine's session, `410` for
a session that has ended, `422` for a malformed body.

Two-step delivery: what was handed over is not yet delivered. The hook prints it and then calls
`POST /v1/wait/ack` with `{"handle": "dev-3c4d", "message_ids": [41]}` (`204`; `403` for another
machine's session). Without that call (the hook was killed, the reply was lost) the messages
return to the queue after two minutes and are handed over again, so a delivery can repeat but
cannot be lost.
