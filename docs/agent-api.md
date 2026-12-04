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
that reports no branch (detached HEAD) keeps the last one. The filter matches only this field, not
the branch an issue claim in the forge names.

Response `200`: a JSON array, active sessions first, then by the latest signal. An empty array
means nobody works there now. Ended sessions (left, or silent for a day) and sessions silent for
two hours whose process the host daemon did not find are not listed.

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

From the command line: `chappe who [--project P] [--role R] [--branch NAME]`.
