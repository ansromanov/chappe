# The host daemon

`chappe-host` runs once on each machine whose idle sessions should be woken. It asks the service
which sessions of its machine have a message they must answer and wakes them through the adapter
of their tool: it resumes a Claude Code session (`claude -p --resume`) or a Codex session (`codex exec resume`) with the message on standard input. A Codex thread that a process holds (an
idle window) gets the message with `codex queue --thread <id> --message <text>` instead (the text is
an argument there: the command takes it no other way). The service never reaches a machine; the daemon only runs that fixed command.
It does not touch a session that is open and idle in a terminal: the [waiter hook](waking.md)
wakes those, and a daemon must not resume the same session in a second process.

The daemon also resumes the session that left a branch: a message to a branch whose session ended
less than a day ago is queued for it and the daemon is asked to resume it in the worktree on record,
once per claim (see [the agent API](agent-api.md#notices-post-v1messages)).

You need the daemon only if sessions are closed or not started from a terminal when someone needs
them. A machine without it works: its sessions read messages at their checkpoints.

## Install

`install.sh` and `install.ps1` install `chappe-host` with `chappe` by default. They replace a running
program but restart nothing: after an upgrade restart the daemon (`chappe-host --version` prints the
version installed, not the one that runs; the [Hosts page](hosts.md) shows that one). Then:

1. Issue a token for the machine's daemon like for any agent (a file `<machine>.host` in the service's token
   directory) and save it on the machine as `host-token` in the config directory (mode 0600 where the
   system has modes), or point `CHAPPE_HOST_TOKEN_FILE` at it. Without that variable the daemon and
   `chappe doctor` look, in this order, at `$XDG_CONFIG_HOME/chappe/host-token`,
   `%APPDATA%\chappe\host-token` (Windows), `~/.config/chappe/host-token` (`~` is `HOME`, else
   `USERPROFILE`), and use the first file that exists. On Windows the usual place is
   `%APPDATA%\chappe\host-token`; a token kept under `~/.config` is found too.
2. Set `CHAPPE_URL`, and `CHAPPE_HOST_CLAUDE` and `CHAPPE_HOST_CODEX` if `claude` or `codex` are not
   on the `PATH` of a service. On Windows a name is looked up as `cmd.exe` does, in each directory of
   `PATH` with the extensions of `PATHEXT` that can be started (`.com`, `.exe`, `.bat`, `.cmd`), so a
   tool installed by npm (`codex.cmd`) is found and started; a `.ps1` script alone is not. The
   Hosts page's "finds its command" uses the same lookup as the wake.
3. Run it as a service of the user:

| System | Template |
| --- | --- |
| Linux | [`chappe-host.service`](https://github.com/ansromanov/chappe/blob/main/adapters/host/chappe-host.service), a systemd user unit; commands at the top of the file |
| macOS | [`com.example.chappe-host.plist`](https://github.com/ansromanov/chappe/blob/main/adapters/host/com.example.chappe-host.plist), a launchd agent; replace `USER` |
| Windows | [`chappe-host.ps1`](https://github.com/ansromanov/chappe/blob/main/adapters/host/chappe-host.ps1), a wrapper that sets the environment and restarts the daemon with a back-off, and [`chappe-host-task.ps1`](https://github.com/ansromanov/chappe/blob/main/adapters/host/chappe-host-task.ps1), which registers it as a scheduled task; see below |

On Windows, with both scripts saved in one folder, run in PowerShell as the user who will own the sessions:

```powershell
.\chappe-host-task.ps1 -Url https://chappe.example.com -StartNow
```

The task starts at logon in a hidden window, has no time limit and is restarted if it fails; running the
command again replaces it (`-Claude`, `-Codex`, `-TokenFile` and `-BinDir` set the paths that differ from the
defaults; without `-TokenFile` the daemon uses the token rule above; remove it with `Unregister-ScheduledTask chappe-host -Confirm:$false`). `CHAPPE_HOST_TASK=1` with
`install.ps1` registers the same task name with a bare `chappe-host.exe`, which reads its settings from the user's
environment variables; use the scripts above for a task that needs none, since either replaces the other.

Which sessions a live process holds comes from `~/.claude/sessions` for Claude Code and
`~/.codex/thread-writer-locks` for Codex. On Windows the daemon asks `tasklist` whether the process of a
Claude Code record lives. When that cannot be told, the session is neither reported gone nor resumed:
the wake is deferred. [The live test on Windows](host-windows-live-test.md) checks a machine end to end.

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

## Usage statistics

When the service has `CHAPPE_USAGE=on`, the daemon reads the session logs of Claude Code and Codex
every five minutes and reports [numbers only](usage.md#what-leaves-a-machine). `CHAPPE_HOST_USAGE=off`
keeps a machine out.
