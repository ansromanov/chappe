# The host daemon

`chappe-host` runs once on each machine whose idle sessions should be woken. It asks the service
which sessions of its machine have a message they must answer and wakes them through the adapter
of their tool: it resumes a Claude Code session (`claude -p --resume`) or a Codex session (`codex exec resume`) with the message on standard input. The service never reaches a machine; the daemon only runs that fixed command.
It does not touch a session that is open and idle in a terminal: the [waiter hook](waking.md)
wakes those, and a daemon must not resume the same session in a second process.

You need the daemon only if sessions are closed or not started from a terminal when someone needs
them. A machine without it works: its sessions read messages at their checkpoints.

## Install

`install.sh` and `install.ps1` install `chappe-host` with `chappe` by default. Then:

1. Issue a token for the machine's daemon like for any agent (a file `<machine>.host` in the service's token
   directory) and save it on the machine as `~/.config/chappe/host-token`, mode 0600
   (`%APPDATA%\chappe\host-token` on Windows), or point `CHAPPE_HOST_TOKEN_FILE` at it.
2. Set `CHAPPE_URL`, and `CHAPPE_HOST_CLAUDE` and `CHAPPE_HOST_CODEX` if `claude` or `codex` are not
   on the `PATH` of a service.
3. Run it as a service of the user:

| System | Template |
| --- | --- |
| Linux | [`chappe-host.service`](https://github.com/ansromanov/chappe/blob/main/adapters/host/chappe-host.service), a systemd user unit; commands at the top of the file |
| macOS | [`com.example.chappe-host.plist`](https://github.com/ansromanov/chappe/blob/main/adapters/host/com.example.chappe-host.plist), a launchd agent; replace `USER` |
| Windows | `CHAPPE_HOST_TASK=1` with `install.ps1` registers a scheduled task that starts it at logon |

## What the daemon reports

Once a minute, with the sessions that have a live process, the daemon reports its own setup to the
service, which shows it on the [Hosts page](hosts.md): its version and system, the tools it serves
and whether it finds their commands, and four checks: the mode of the host token file
(`host_token_file`), whether `chappe` is on the daemon's `PATH`, as a hook of a session not started
from a terminal would need (`hooks_on_path`), whether the Claude Code settings run the Wait hook
(`wait_hook`), and which agent token files exist, by tool name only (`token_files`). The report holds
no token, no contents of a file and no path; the service scrubs and bounds it again. A service older
than the report refuses the field: the daemon then sends its claims without it.

`chappe doctor` reports whether the daemon of this machine has asked the service for work. The
settings are in [Configuration](configuration.md#the-host-daemon-chappe-host). A wake is limited to
two an hour per session, so two agents cannot keep each other awake.
