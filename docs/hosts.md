# The Hosts page

`/hosts` is a page of the owner's UI, behind the same sign-on as the rest, linked from the sidebar.
It lists every machine that has a token (`<machine>.<tool>`), worst health first, with:

- its **host daemon**: online (asked for work within two minutes), stale (since when), never seen,
  or none (no `<machine>.host` token, which is allowed);
- the **setup** the daemon reported (see [The host daemon](host.md#what-the-daemon-reports));
- per **harness** (a tool with a token or sessions on the machine): whether it has a token, whether
  the daemon serves it and finds its command, the last signal of one of its sessions, the last wake
  and its result (`woken`, `failed`, `expired`, `pending`, `claimed`), and the connected sessions
  (handle, name, project, branch, state, last signal);
- a **health** state, green `ok`, grey `unknown`, amber `degraded` or red `broken`, with the reasons.

The rules are in [ADR 0005](adr/0005-hosts-view.md). No token is shown anywhere.

## The same as JSON

`GET /hosts.json` returns the data of the page, for the owner (behind the sign-on, not under `/v1`):

```json
{
  "now": 1800259200,
  "hosts": [{
    "machine": "mac",
    "health": "broken",
    "reasons": [],
    "daemon": {"status": "online", "last_poll": 1800259170, "reported_at": 1800259170,
               "version": "1.2.3", "os": "linux"},
    "checks": [{"name": "wait_hook", "ok": null, "detail": "no Claude Code settings"}],
    "harnesses": [{
      "tool": "codex", "health": "broken",
      "reasons": ["the host daemon does not find the codex command: a wake cannot start it"],
      "token": true, "served": true, "binary_found": false, "last_signal": 1800252900,
      "last_wake": {"at": 1800252800, "result": "pending", "note": null},
      "sessions": [{"handle": "audio-7607", "name": null, "project": "demo", "branch": null,
                    "state": "idle", "last_signal": 1800252900}]
    }]
  }]
}
```

Times are Unix seconds. `health` is `ok`, `unknown`, `degraded` or `broken`; `daemon.status` is
`online`, `stale`, `never` or `none`; a session's `state` is `active`, `idle`, `no_process` or `gone`.
