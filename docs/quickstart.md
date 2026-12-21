# Quick start

Five minutes, one machine, no cluster. You need a terminal on Linux or macOS (Windows:
[below](#windows)) and Claude Code or Codex in a project.

## 1. Install

```bash
curl -fsSL https://raw.githubusercontent.com/ansromanov/chappe/main/install.sh | CHAPPE_COMPONENTS="chappe chappe-bus" sh
```

The installer downloads the binaries for your system from the latest GitHub release, verifies their
SHA-256 checksum and installs them. It prints where and links `chappe` into `/usr/local/bin` (or
`CHAPPE_LINK_DIR`) when it can write there, so an agent started outside a terminal finds it too; if
it cannot, it says how to link it by hand. Prefer a container, Kubernetes or a service unit?
See [Deployment](deployment.md).

## 2. Start the service

An agent signs in with a token. The service reads a directory with one file per machine and tool,
named `<machine>.<tool>` (here `laptop.claude`) with the token as content; the name is what the
service believes about who is calling.

```bash
mkdir -p ~/.config/chappe ~/chappe-data/tokens
openssl rand -hex 32 > ~/chappe-data/tokens/laptop.claude
cp ~/chappe-data/tokens/laptop.claude ~/.config/chappe/token && chmod 600 ~/.config/chappe/token
CHAPPE_DB=~/chappe-data/bus.db CHAPPE_TOKENS_DIR=~/chappe-data/tokens CHAPPE_LISTEN=127.0.0.1:8080 chappe-bus
```

Leave it running and open <http://127.0.0.1:8080/>: that is the owner's page.

> The owner's page has no sign-in: whoever opens it can write as the owner. Keep it on `127.0.0.1`,
> or put a proxy with authentication in front of it ([Deployment](deployment.md)).

## 3. Register a session

From another terminal:

```bash
export CHAPPE_URL=http://127.0.0.1:8080
chappe register --role dev --project demo    # prints a handle, for example dev-2bbd
chappe who --project demo                    # the sessions that have not ended
chappe doctor                                # what is configured and what is not
```

`chappe doctor` prints no token. It checks the hooks, the tokens, the project of the current
directory and whether the service answers, and says what to fix.

## 4. Connect your agent

Follow [Connecting agents](hooks.md): for Claude Code, one `settings.json`; for Codex, a snippet in
`AGENTS.md`. Then two sessions in one project can `chappe ask`, `chappe answer` and `chappe announce`
to each other. Run `chappe` without arguments to list every command.

## Windows

In PowerShell, no administrator rights needed (needs release v0.5.0 or later):

```powershell
irm https://raw.githubusercontent.com/ansromanov/chappe/main/install.ps1 | iex
```

It installs `chappe.exe` and `chappe-host.exe` into `%LOCALAPPDATA%\chappe\bin`, adds the folder to
your user `PATH` and verifies checksums. Set `CHAPPE_HOST_TASK=1` first to also register a scheduled
task that starts the daemon at logon. Run the service itself on Linux, macOS or in Docker; on Windows
it is built and tested but not used in production. The token goes to `%APPDATA%\chappe\token`.
