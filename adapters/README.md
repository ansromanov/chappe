# Adapters

Templates for connecting a tool to chappe-bus. Nothing here is installed by the repository:
copying a template into a project or onto a machine is a decision of its owner.

| Path | For |
| --- | --- |
| `claude/settings.json` | `.claude/settings.json` of a project: the hooks of Claude Code (each command sets its own `PATH`, because a session not started from a terminal has no `~/.local/bin`) and the project and roles of its sessions |
| `antigravity/hooks.json` | `.agents/hooks.json` of a project: the hooks of the Antigravity CLI (register at start, inbox before each model call; checked with `agy` 1.5, see docs/antigravity.md) |
| `codex/AGENTS.snippet.md` | the `AGENTS.md` of a project whose agents work in Codex (no hooks there) |
| `projects/AGENTS.section.md` | the end of the `AGENTS.md` of the projects root of each machine (not in git: copy it there) |
| `host/chappe-host.service`, `host/com.example.chappe-host.plist` | the user service of `chappe-host` on Linux and on macOS |

Hooks that fire inside a Claude Code subagent (their input carries `agent_id`) do nothing: the subagent shares the `session_id` of its parent, so what it took from the inbox the parent would never see. The message waits for the parent's next hook.
