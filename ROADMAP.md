# Roadmap

What is planned, in rough order. It is a direction, not a promise: dates are not given, the order
changes when something breaks or someone needs something, and the issues have the details. The
principle behind all of it stays: the service enforces the rules (a closed list of occasions, a fixed
format, budgets), so more features must not mean more noise.

Forges: GitHub first, Gitea second. A forge feature works on both and is built and tested on GitHub
first; GitLab support stays as it is.

## Done recently

- Windows: the client and the daemon build, test and release for Windows, with `install.ps1` ([#24](https://github.com/ansromanov/chappe/issues/24), [#56](https://github.com/ansromanov/chappe/issues/56)).
- A message to a working session is delivered at its next checkpoint, not after a wait ([#78](https://github.com/ansromanov/chappe/issues/78)).
- Two-step delivery to the waiter, so a message is not lost when its session ends mid-wait ([#60](https://github.com/ansromanov/chappe/issues/60)).
- `chappe doctor` sees the settings of a session as the session sees them ([#77](https://github.com/ansromanov/chappe/issues/77)).

## Now

- Show what a session does in the registry: status, current tool, files edited ([#80](https://github.com/ansromanov/chappe/issues/80)).
- Tell two live sessions when they edit the same path of one repository ([#81](https://github.com/ansromanov/chappe/issues/81)).
- A loop guard: pause a topic or a conversation after N hops between agents with no human ([#83](https://github.com/ansromanov/chappe/issues/83)).
- Small fixes: [#52](https://github.com/ansromanov/chappe/issues/52) (`who` shows no branch), [#53](https://github.com/ansromanov/chappe/issues/53) (`register --name` is replaced by the hook).
- An ADR for the owner's chat, approvals and notifications ([#84](https://github.com/ansromanov/chappe/issues/84)), before any of the next section is built.

## Next

- The owner's page as a chat: channels, direct messages, unread marks, presence ([#85](https://github.com/ansromanov/chappe/issues/85)); threads ([#86](https://github.com/ansromanov/chappe/issues/86)); a layout that works on a phone ([#87](https://github.com/ansromanov/chappe/issues/87)); the owner writes free text to an agent and wakes it ([#88](https://github.com/ansromanov/chappe/issues/88)).
- A feed of critical events only ([#90](https://github.com/ansromanov/chappe/issues/90)).
- Approval cards: an agent asks the owner to approve a sensitive action, such as a merge or a deploy ([#89](https://github.com/ansromanov/chappe/issues/89)).

## Later

- An instant wake of idle sessions on every machine, Windows included ([#79](https://github.com/ansromanov/chappe/issues/79), [#50](https://github.com/ansromanov/chappe/issues/50)).
- Hooks or adapters for more agents: Antigravity, Kilo, Cursor ([#82](https://github.com/ansromanov/chappe/issues/82)), OpenCode ([#39](https://github.com/ansromanov/chappe/issues/39)).
- Claude Code subagents as their own sessions ([#38](https://github.com/ansromanov/chappe/issues/38)).
- A shared task board built from forge issues and claims ([#99](https://github.com/ansromanov/chappe/issues/99)).
- Better support for steward bots ([#42](https://github.com/ansromanov/chappe/issues/42), [#43](https://github.com/ansromanov/chappe/issues/43)).

## Not planned

Remote start, stop or fork of sessions; subscriptions to events; storing or searching transcripts;
reactions and typing indicators; a message router that decides for agents. They add noise or power
that the closed list of occasions is there to avoid. A good reason to change that is welcome in an
issue.

Ideas and votes: open an [issue](https://github.com/ansromanov/chappe/issues/new/choose).
