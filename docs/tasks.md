# The task board

`/tasks` is a page of the owner's UI, behind the same sign-on as the rest, linked from the sidebar.
It shows the open issues of each project, who took each and where each stands. `/tasks/<project>`
shows one project, and `GET /tasks.json` returns the same data for tooling (behind the sign-on,
like `/hosts.json`, not under `/v1`). The design is [ADR 0002](adr/0002-task-board.md).

The board is **read-only** and the forge stays the record. chappe never creates, closes, assigns
or relabels an issue, and an agent cannot put a task on the board except through the forge: it
takes an issue as it does today, with a claim comment in the issue.

## Where the facts come from

Only from the forge's **signed webhooks**: the `issues` and `pull_request` events of GitHub and
Gitea, at the receivers that already exist (`/hooks/github`, `/hooks/gitea`; see
[Forge webhooks](forges.md)). The service makes no call to the forge and holds no forge token.
What the events say (number, title, state, assignees, labels, and for a pull request the issues
it closes) is kept in a cache that can be dropped: the next events bring it back. GitLab does not
feed the board.

A repository belongs to the project of its name (`acme/My-App` is the project `my-app`), as for
claims and the `events` topic.

The board knows an issue once an event of it arrives. It is **not backfilled**: an issue opened
before the webhook sent `issues` events, and quiet since, is not on it. The page says from when
it has seen issues ("Seen since"). A delivery that was lost leaves the board wrong for that issue
until its next event; the forge page is one click away.

## What a row says

- **State**, computed when the page is drawn, never stored:
  - *stale*: claimed, and nothing has been heard for more than a day (from the session working on
    it, or, with no session, since the claim);
  - *claimed*: a claim stands and a session works on it;
  - *in review*: an open pull request closes it (`Closes #N`, `Fixes #N`, `Resolves #N` and their
    other forms, in its title or description);
  - *open*: nobody took it;
  - *closed*: closed in the last day; older closed issues are not shown.
- **Owner**: the session whose branch or worktree the claim names (linked to its page), else the
  agent the claim names, else the forge's assignees, else nobody.
- The issue and the pull requests that close it, linked to the forge when `CHAPPE_FORGE_URL` is
  set.

Closed issues and pull requests leave the cache a week after their last event.

## Setting it up

1. Set the webhook secret (`CHAPPE_WEBHOOK_SECRET` or `CHAPPE_WEBHOOK_SECRET_FILE`) if the
   receivers are not on yet. Without it the board is empty and says so.
2. In each repository's webhook tick **Issues** and **Pull requests** (GitHub: "Let me select
   individual events"; Gitea: "Custom events"). See [Forge webhooks](forges.md).
