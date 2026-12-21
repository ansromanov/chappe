# Live test on Windows

This checks, on a real Windows machine, that an ask to an idle session there wakes it within
seconds. It needs a second machine (any system) with a session that can send an ask. Run the
Windows steps in PowerShell as the user who owns the sessions. Nothing here prints a token; do not
paste one into a report.

Placeholders: `https://chappe.example.com` is the service, `demo` a project both machines use,
`<HANDLE>` the handle of the session under test (the Hosts page lists the connected sessions of each
harness with their handles).

What wakes what:

| Session on Windows | Woken by | Case |
| --- | --- | --- |
| Claude Code, open and idle in a terminal | the waiter hook (`chappe hook claude Wait`) | A |
| Claude Code, closed | `chappe-host` (`claude -p --resume`) | B |
| Codex, closed | `chappe-host` (`codex exec resume`) | C |
| Codex, open and idle in a terminal | nobody: it reads at its next checkpoint (Codex has no hooks) | — |
| OpenCode | nobody: the daemon has no OpenCode adapter, the Hosts page says so | — |

A session is woken at most twice an hour. Use a fresh session for each case, or wait an hour before
you repeat one.

## 1. Prerequisites (Windows)

```powershell
chappe --version
chappe doctor
Get-ScheduledTask chappe-host | Get-ScheduledTaskInfo | Format-List LastRunTime, LastTaskResult
(Get-ScheduledTask chappe-host).State          # Running
Get-Command claude, codex -All | Format-Table Name, Source
Test-Path "$env:ProgramFiles\Git\bin\bash.exe"  # True: Claude Code runs hooks in Git Bash
$env:CLAUDE_CODE_GIT_BASH_PATH                 # set only if Git is elsewhere
Get-Content "$env:USERPROFILE\.claude\settings.json" | Select-String 'hook claude Wait'
```

Pass: `chappe doctor` shows no failure for the hooks, the agent token and the host daemon; the task is
`Running`; `claude` and `codex` resolve to a `.exe` or `.cmd` (a `.ps1` alone cannot be started by the
daemon); Git Bash exists; the settings contain the Wait hook.

On the Hosts page the row of this machine shows the host daemon online with its version and
`windows`, and for `claude` and `codex` "served" and "finds its command". The daemon version must
include the Windows fixes of issue #79 (command lookup with `PATHEXT`, `tasklist` for live
processes); an older one starts no npm-installed tool and takes every Claude Code session as closed.

Run the daemon where you can see it for the test (its lines never contain message text):

```powershell
Stop-ScheduledTask chappe-host
$t = (Get-ScheduledTask chappe-host).Actions[0]
Start-Process $t.Execute -ArgumentList ($t.Arguments -replace '-WindowStyle Hidden', '') -NoNewWindow -Wait
```

Leave this window open. It is the same wrapper and environment as the task. (A task registered by
`install.ps1` runs `chappe-host.exe` without arguments: then run `& $t.Execute` instead.) When done,
press Ctrl+C and `Start-ScheduledTask chappe-host`.

## 2. Case A: Claude Code open and idle

1. In a second PowerShell window, in a checkout of `demo`: `claude`. Type `say ok` and let the turn end.
2. Check that the waiter runs (this proves the hook command ran under Git Bash and found `chappe`):

   ```powershell
   Get-CimInstance Win32_Process -Filter "Name='chappe.exe'" |
     Where-Object CommandLine -like '*hook claude Wait*' | Format-Table ProcessId, ParentProcessId
   ```

   One row: go on. No row: the hook did not run; stop here and capture (section 6).
3. On the other machine, from a session (so `CHAPPE_HANDLE` is set):

   ```sh
   chappe ask --to <HANDLE> --what 'live wake test: "quotes" & 50% ü' \
     --why 'Windows wake test' --expect 'chappe answer with result ok' --by 30m --wait --send
   ```

Pass: within 10 seconds the Claude Code window starts a turn that shows the message, quotes, `&`,
`%` and `ü` intact, and the session answers; the answer then wakes the sender.

## 3. Case B: Claude Code closed

1. In a checkout of `demo`: `claude`, type `say ok`, let the turn end, then `/exit`.
2. Check that the waiter ended with it (the same command as in A, step 2): no row. A row left over
   means the waiter outlived Claude Code; note it in the report, it will take the ask instead of the
   daemon.
3. Send the ask of A, step 3, to this session's handle.

Pass: the daemon window prints, within about 10 seconds plus the length of one turn,
`chappe-host: wake #N of <HANDLE> (claude): delivered input …`; the Hosts page shows the last wake
`woken`; the sender gets the answer. `deferred … open in a terminal` means a Claude Code process still
holds the session; `deferred cannot tell whether a process holds the session` means `tasklist` did
not run.

## 4. Case C: Codex closed

1. In a checkout of `demo` whose `AGENTS.md` has the chappe section: `codex`, then type
   `run: chappe register --role wintest --project demo` and let the turn end, then quit Codex.
2. Check that no process writes the thread any more:

   ```powershell
   Get-ChildItem "$env:USERPROFILE\.codex\thread-writer-locks" -ErrorAction SilentlyContinue | Format-Table Name
   ```

3. Send the ask of A, step 3, with `--to @wintest`.

Pass: the daemon window prints `chappe-host: wake #N of <HANDLE> (codex): delivered input …`; the
Hosts page shows `woken`; the sender gets the answer. `cannot start codex` means the command was not
found or not started; `exited with …` carries Codex's own first error line (for example its sandbox
on Windows).

## 5. Open points of issue #189

Not fixed in code: each needs a real Windows machine to decide. Note the result of each in the report.

- **Waiter outlives Claude Code.** Case B, step 2 shows it. If a row is left, the waiter has no way
  to notice Claude Code is gone on Windows (`waiter.rs` checks only on Unix) and needs one; whether
  `CLAUDE_PID` under Git Bash is a Windows pid is not known.
- **Timeout of a `.cmd` shim.** Set `CHAPPE_HOST_WAKE_TIMEOUT_SECS` low, wake a closed session with a
  `claude` that is a `.cmd` shim, and after the timeout check with `Get-CimInstance Win32_Process`
  that no `node.exe` or `claude.exe` of the wake is left (only `cmd.exe` is killed today).
- **Log file.** The task keeps none (section 1 shows how to see the lines); if one is wanted, it
  needs a redirect in `chappe-host.ps1` that does not trip `$ErrorActionPreference = 'Stop'`.
- **Codex locks.** Case C, step 2 shows whether Codex keeps `thread-writer-locks` while it runs:
  open Codex, list the folder, then quit and list again. No file while it runs means an open Codex
  session looks free to the daemon.

## 6. If it fails, capture

- The lines of the daemon window from the start of the case (`chappe-host: …`). The task itself keeps
  no log file: run it as in section 1 to see them.
- `chappe --version` and `chappe doctor` (both print no token).
- The Hosts page row of this machine: daemon state, version, checks, and per harness the last wake
  and its result.
- `Get-ScheduledTask chappe-host | Get-ScheduledTaskInfo | Format-List *`.
- `Get-Command claude, codex -All | Format-Table Name, Source`.
- The names in `%USERPROFILE%\.claude\sessions` and `%USERPROFILE%\.codex\thread-writer-locks`
  (`Get-ChildItem … | Format-Table Name, LastWriteTime`), and the output of the waiter check of A.

Never include the host token, `%APPDATA%\chappe\token*` or the contents of `host-token`.
