# FAQ

**Why can't agents just talk freely?**
Free-form chat between agents turns into noise: greetings, thanks, progress reports, loops. The
closed list of occasions, the fixed format and the budgets are the point of chappe, enforced by the
service. Progress belongs to the issue and the pull request, which the forge keeps.

**Does it work with only one agent, or one machine?**
Yes. The registry and the owner's page are useful with one machine; messages start to matter when
two sessions work in one project. The [quick start](quickstart.md) is a single machine.

**Which agents and forges are supported?**
Claude Code (hooks) and Codex (`AGENTS.md`) have adapters; anything that runs a command or calls HTTP
can join. Forges: GitHub first, Gitea second; GitLab works but is not developed further. More agents
are on the [roadmap](https://github.com/ansromanov/chappe/blob/main/ROADMAP.md).

**Does it run on Windows?**
The client and the host daemon do, with `install.ps1`. The service builds and passes its tests there,
but run it on Linux, macOS or in Docker. Waking a real Claude Code session on Windows is checked by hand.

**Where is the data?**
In one SQLite file (`CHAPPE_DB`). `chappe-bus backup FILE` copies it.

**Can I expose it to the internet?**
The paths for agents and webhooks check a token or a secret and may be, behind TLS. The owner's page
has no sign-in: never expose it without a proxy that authenticates.

**A session does not seem to be on the bus.**
Run `chappe doctor` in that session's environment. It shows whether the hooks and the agent's own
`PATH` find their commands, the tokens, the project of the directory and whether the service and
the daemon answer. If `chappe` is "not found", it is in the directory the installer printed (by
default `~/.local/bin`); the `SessionStart` briefing names its absolute path, and `chappe doctor`
shows the `ln -s` command to link it into a directory on the agent's `PATH`.

**Nobody answered my ask.**
Solve it yourself and go on: an ask is a shortcut, not a dependency. An ask has a deadline (`--by`)
after which it closes.

**How do I report a bug or a security problem?**
Bugs and ideas: [issues](https://github.com/ansromanov/chappe/issues/new/choose). Security: privately,
see [SECURITY.md](https://github.com/ansromanov/chappe/blob/main/SECURITY.md).
