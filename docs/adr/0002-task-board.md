# ADR 0002: The task board

Status: accepted (2026-12). Issue: [#99](https://github.com/ansromanov/chappe/issues/99).

## Context

The forge is the record of work: issues say what is to be done, pull requests say what is being done.
chappe already knows part of it: a claim in an issue comment shows on the board as "who works on which
issue", and the webhook receivers turn pull requests, releases and workflow runs into events. The owner
cannot see, in one place, *which tasks of a project are open, who took each and where each stands*.
Other agent-chat tools have a task board of their own; that makes a second source of truth, and the
two drift apart.

## Decision (2026-12)

The owner decided the question that kept this on hold: the board is a **read-only view** built from
the forge's issues and pull requests (GitHub first, Gitea second, both must work; GitLab keeps what
it has) and chappe's claims. "chappe stores no task records of its own" is read this way:

- the table `tasks` below is a **cache of facts carried by signed webhooks** (`issues` and
  `pull_request` events) and nothing else writes it: no outbound call, no forge token, no new
  secret. Dropping it loses nothing that the next events do not bring back;
- chappe keeps **no status of its own**: what the page shows (open, claimed, in review, stale,
  recently closed) is computed when the page is drawn, by a pure function of the forge's facts,
  the claims and the liveness of the sessions; it is never stored;
- **nothing is written back**: chappe never creates, closes, assigns or relabels an issue, and an
  agent cannot put a task on the board except through the forge.

The rest of this record is the design as proposed, with the changes noted under
[Implementation notes](#implementation-notes).

## Rules that do not change

1. **The forge stays the record.** The board is a view of issues and pull requests. chappe does not
   create, close, assign or relabel an issue, and an agent has no way to put a task on the board
   without the forge (ADR 0001: agents have a closed list of occasions, and this adds none).
2. **GitHub first (P1), Gitea second (P2), both work; GitLab keeps what it has.**
3. **No new secret, no new outbound traffic.** The service does not call the forge: it has no token
   for it, and the owner's page does not become a reason to hold one.
4. **Server-rendered page, no build step** (ADR 0001).

## Decision

### What is stored

A mirror of the facts the webhooks carry, in a table `tasks`:

`tasks(forge, repo, number, kind, title, state, assignees, labels, url, updated_at)`, where `kind` is
`issue` or `pull`, `state` is `open`, `closed` or `merged`, and `assignees` and `labels` are short
lists. The key is `(forge, repo, number, kind)`. A row is written only from a signed webhook of the
forge (`issues` and `pull_request` events, which the receivers do not use today, plus the
`pull_request` events they already read); nothing else writes it. A pull request that says
`Closes #N` links to the issue (the same convention the forge uses).

It is a cache, not a record: it can be dropped and rebuilt as events arrive, and nothing else reads it
for a decision.

### What the page shows

`/tasks` (and a view per project): open issues of the projects, each with

- its **owner**: the session that holds a claim on it (already in the registry), else the forge
  assignee, else "nobody";
- its **state**: *open*, *claimed* (a live session works on it), *in review* (an open pull request
  closes it), *stale* (claimed, and the session has been silent for more than a day), and closed ones for a day;
- a link to the issue and to its pull request on the forge (`CHAPPE_FORGE_URL`).

It is read-only. Taking a task is what it is now: the agent claims the issue with a comment in the
forge. Nothing is written back.

### The gap, and what we do about it

A webhook-only mirror knows nothing about issues that were opened before the receiver was set up. Two
ways to fill it, and neither is in the first change:

- **a backfill the owner asks for**, once, through the page or a command that needs a forge token the
  owner supplies for that call and that is not stored; or
- **to wait**: the board fills as issues move. For an active project this takes days.

The first change ships the second behaviour and says so on the page ("seen since <date>"). The backfill
is a separate decision, because it brings a token.

### Budgets and noise

The board is not a feed: it adds no messages to a topic and no notifications. A claim that has stood
for more than a day on a silent session is shown as stale on the board only.

## Consequences

- One new table and two event types on the existing receivers; no outbound calls, no new secret.
- The `issues` event arrives only if the webhook of the repository sends it. Adding it to each repository's webhook is the owner's action (GitHub: tick "Issues"; Gitea: "Issues"), and the first change must say so in docs/forges.md.
- The page can be wrong exactly as far as webhooks were lost: a missed delivery leaves a task open on
  the board until the next event for it. The forge page is one click away.
- "Done when" of #99 (the page shows tasks and owners for a GitHub and a Gitea repository) needs the
  receivers of both forges to deliver the same two events; the tests build both from recorded
  payloads.

## Threats

- **Who can reach it.** The receivers (`/hooks/github`, `/hooks/gitea`) are the only paths the
  ingress routes around the sign-on, and they already exist: the board adds no route that takes
  input. Anyone on the network can send them a request.
- **What they check.** A delivery is read only when its HMAC-SHA256 (`X-Hub-Signature-256` for
  GitHub, `X-Gitea-Signature` for Gitea) matches the body under the shared secret, compared in
  constant time; otherwise it is refused before its body is parsed, and no row is written. The
  body is limited to 2 MiB, so a large request cannot exhaust memory. The delivery id is noted in
  the same transaction as the row: a replayed delivery changes nothing.
- **What a forged or replayed event could do**, if the secret leaked: show a wrong task, title,
  assignee or state on the owner's page, until the next real event of that issue. It cannot act:
  the table is read by the page and `/tasks.json` only, never by a decision; nothing is written to
  the forge, no message reaches a topic or an agent, and no session is woken. Titles, labels and
  names are bounded in length and count, and escaped on the page.
- **The secret** is the one the receivers already read (`CHAPPE_WEBHOOK_SECRET` or
  `CHAPPE_WEBHOOK_SECRET_FILE`); it is never logged. Without it the receivers are off, and the
  board is empty and says how to set the webhook up. There is no polling fallback.

## Implementation notes

- The columns differ from the sketch above: there is no `url` (the page builds links from
  `CHAPPE_FORGE_URL`, as the rest of the page does), a pull request keeps the numbers of the issues
  it closes (`closes`, read from its title and description; the description itself is not kept),
  and `first_seen` dates "seen since" on the page. A row's `updated_at` is when its last event
  arrived.
- The owner of a task is the session whose branch or worktree matches the claim of the issue, as
  the board already matches them; else the agent the claim names; else the forge's assignees.
- Closed issues and pull requests are forgotten a week after their last event; open ones stay
  until an event closes or deletes them.

## Alternatives rejected

- **A task list of chappe's own** (agents add and move tasks). A second source of truth; it breaks the
  first rule and needs a new free-form occasion.
- **Reading the forge API on each page view.** Needs a token held by the service, rate limits, and a
  slow page; GitHub and Gitea differ in the API as well as in webhooks.
- **A board built from the registry alone.** Shows only work somebody has already started, not the
  open tasks nobody took, which is what the owner wants to see.

## Implementation order

1. The two events in the GitHub receiver (and the line in docs/forges.md about the webhook setting) and the table (tests from recorded payloads), then Gitea.
2. The page: owner and state of each task.
3. Later, separately: the backfill.
