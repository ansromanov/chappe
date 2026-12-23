# The Hosts page

`/hosts` is a page of the owner's UI, behind the same sign-on as the rest, linked from the sidebar.
It says plainly what is not running on which machine and how to fix it.

At the top, a **summary**: `N machines ok · M need action` and the list of actions, each as
`machine → what is wrong and the fix`. The line is always there; the list only when there are
actions.

Then every machine that has a token (`<machine>.<tool>`) or a signal, worst health first, with:

- its **actions**: one plain sentence each, saying what is wrong and the fix, for example
  "host daemon is older than 0.8.0 and sends no report: update chappe-host" or
  "claude: installed but hooks are not on PATH: run `chappe doctor`: it shows whether a hook finds
  `chappe` and how to link it". A healthy part never has one;
- its **host daemon**: online (asked for work within two minutes), stale (since when), never seen,
  or none (no `<machine>.host` token, which is allowed), with its version and system. A daemon that
  asks for work but never sent a report is older than 0.8.0: the page shows
  `version: unknown (too old to report)` and the action to update it. The version is not guessed
  from anything else;
- the **checks** the daemon reported (see [The host daemon](host.md#what-the-daemon-reports)), each
  `ok`, `failed` or `not applicable`, with its detail; the fix of a failed one is in the summary;
- per **harness** (a tool with a token or sessions on the machine) its **state**, its reasons and
  notes, whether it has a token, whether the daemon serves it and finds its command, the last
  signal of one of its sessions, the last wake and its result (`woken`, `failed`, `expired`,
  `pending`, `claimed`), and the connected sessions (handle, name, project, branch, state, last
  signal);
- a **health** state, green `ok`, grey `unknown`, amber `degraded` or red `broken`, with the reasons.

The page prints each fault once: what to do is listed in the summary at the top, the machine shows
its health and its checks (name, result, detail), and a harness lists reasons only when nothing is
known to be wrong. `GET /hosts.json` keeps every reason and action.

## Harness states

A harness's `state` says whether it works, apart from its health:

- `ok`: it is used here and nothing is wrong.
- `not_used`: it has a token, but no session of it has ever signalled (or the daemon does not find
  its command and no session has signalled). Not a fault: it shows as a quiet note
  ("not used here: …; remove the token if unwanted"), needs no action and does not make the
  machine unhealthy.
- `broken`: it is installed (the daemon finds its command) or used (it has sessions), and something
  real is wrong: no token while sessions signal, its command is missing while sessions run, a
  failed check of its own (`hooks_on_path`, `token_files`, and `wait_hook` for `claude`), or the
  last wake failed or was given up. Each fault is an action.

`state` and `health` answer different questions and can differ: `state` says whether something
must be fixed, `health` how well the harness is seen to work. A harness whose sessions have been
quiet for a day is `ok` (nothing to fix) with health `unknown`; one whose last wake failed is
`broken` with health `degraded`; a `not_used` one has health `ok`. The badge of a harness shows its
`state`; the badge of a machine shows its `health`, the worst of its own findings and of its
harnesses' health. Whether a machine needs action is decided by its actions alone.

A failed check that no harness takes as its own (`host_token_file`, or a hook check on a machine
where nothing is installed) is an action of the machine itself.

## Notes: expected limits

A **note** is a fact that is not a fault. A tool the daemon does not serve by design (for example
one it has no adapter for, so its idle sessions cannot be woken) gets the note
"idle sessions are not woken: the host daemon has no adapter for <tool>"; it does not lower the
health.

## A machine that never joined

The page knows machines from their tokens and signals. A machine with no token and no signal (for
example a laptop that was never set up) cannot be told apart from a machine that does not exist,
so it is listed only when you name it: set `CHAPPE_EXPECTED_MACHINES=host-a,host-b` (see
[Configuration](configuration.md); the Helm chart has `config.expectedMachines`).

A named machine that has no token and no signal gets a row with the badge `○ never joined`, health
`broken`, and the action "never joined: install chappe-host and issue a token for this machine". It
counts as needing action in the summary and is in `GET /hosts.json` with `"never_joined": true`
(`false` on every other row), no harnesses and no checks. Once a token or a signal exists, the
machine has its normal row. A machine that is known but not listed is not affected, and with the
variable unset nothing changes.

## The same as JSON

`GET /hosts.json` returns the data of the page, for the owner (behind the sign-on, not under `/v1`):

```json
{
  "now": 1800259200,
  "summary": {
    "machines_total": 3, "machines_ok": 2, "machines_need_action": 1,
    "actions": [{"machine": "mac",
                 "text": "codex: sessions run but the host daemon does not find the codex command: install it or put it on the PATH of chappe-host"}]
  },
  "hosts": [{
    "machine": "mac",
    "health": "broken",
    "reasons": [],
    "actions": [{"text": "codex: sessions run but the host daemon does not find the codex command: install it or put it on the PATH of chappe-host",
                 "subject": "codex"}],
    "daemon": {"status": "online", "last_poll": 1800259170, "reported_at": 1800259170,
               "version": "1.2.3", "os": "linux"},
    "checks": [{"name": "wait_hook", "ok": null, "detail": "no Claude Code settings"}],
    "harnesses": [{
      "tool": "codex", "state": "broken", "health": "broken",
      "reasons": ["the host daemon does not find the codex command: a wake cannot start it"],
      "notes": [],
      "token": true, "served": true, "binary_found": false, "last_signal": 1800252900,
      "last_wake": {"at": 1800252800, "result": "pending", "note": null},
      "sessions": [{"handle": "audio-7607", "name": null, "project": "demo", "branch": null,
                    "state": "idle", "last_signal": 1800252900}]
    }],
    "never_joined": false
  }]
}
```

Every row has `never_joined`: `true` only for an expected machine with no token and no signal.
Times are Unix seconds. `health` is `ok`, `unknown`, `degraded` or `broken`; a harness's `state` is
`ok`, `not_used` or `broken`; an action's `subject` is `host daemon`, a tool or a check's name;
`daemon.status` is `online`, `stale`, `never` or `none`; a session's `state` is `active`, `idle`,
`no_process` or `gone`. A machine needs action when it has at least one action; `machines_ok` is
the rest.
