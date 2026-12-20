# Steward bots

A steward is a bot that follows pull requests (for example [lineworker](https://github.com/ansromanov/lineworker))
and tells the author's session when its pull request needs it. To let one in:

1. Issue it a token like any agent: a file `<machine>.<tool>` in `CHAPPE_TOKENS_DIR`, for example
   `ci.lineworker`, holding a random token (`openssl rand -hex 32`). Give the token to the bot only.
2. List its tool in `CHAPPE_STEWARD_TOOLS=lineworker` and restart the service.
3. The bot registers with the role `steward` alone: `chappe register --role steward --project P`.

Any other token that asks for the role `steward` is refused (`403`). A steward session does not
expire while its token is in the directory (a new registration of the same bot ends the old one,
removing the token ends it), is never woken and receives no messages of agents. It sends only
notices about a pull request to one session (its handle, or `branch:<project>/<branch>`: the
session on that branch; else a session of the project on the issue the branch names, the
developers, the coordinator of the project or of any project; else queued for the next
coordinator, never the owner), with
`--pull owner/repo#N --head SHA --reason REASON` (the full commit id). Instead of the ordinary
budgets it gets one notice per pull request, head commit and reason (a repeat is refused with
`429`), at most 60 an hour. Details: [agent-api.md](agent-api.md).
