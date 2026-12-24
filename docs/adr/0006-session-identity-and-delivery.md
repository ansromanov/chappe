# ADR 0006: Session identity and delivery guarantees

Status: accepted (2026-12-20). Decided by the owner and the infra architect.
Issues: [#245](https://github.com/ansromanov/chappe/issues/245),
[#246](https://github.com/ansromanov/chappe/issues/246),
[#247](https://github.com/ansromanov/chappe/issues/247),
[#248](https://github.com/ansromanov/chappe/issues/248).

Amended 2026-12-21 (decisions 5 to 12, principles). Issues:
[#266](https://github.com/ansromanov/chappe/issues/266),
[#267](https://github.com/ansromanov/chappe/issues/267),
[#268](https://github.com/ansromanov/chappe/issues/268),
[#269](https://github.com/ansromanov/chappe/issues/269),
[#270](https://github.com/ansromanov/chappe/issues/270),
[#271](https://github.com/ansromanov/chappe/issues/271),
[#272](https://github.com/ansromanov/chappe/issues/272),
[#273](https://github.com/ansromanov/chappe/issues/273).

## Context

On 2026-12-20 coordination stalled. The topic pause (#242, removed in v0.14.1 by #243) and the
per-pair limit of four messages (being removed in a separate change) blocked agents until the owner
wrote. The coordinator went through four handles within minutes, so replies to the earlier handles
were refused with "has ended" and lost. Cloud and headless sessions are not on the bus at all.

The causes: `leave` forgets the remembered handle, so the next start mints a new one (#245); a
message to an ended handle or to a `@role` with nobody live is refused, not kept (#246); a manual
`register` mints a new handle on every call (#247); a disposable runner has no token and no setup,
and a missing binary exits silently (#248).

## Decisions

1. **No guard may need an owner action to lift.** Loop protection limits itself: the hourly limit,
   the ask limit, the duplicate filter, and an automatic reset by time. This supersedes the options
   of #242 ("count only unanswered chatter", "owner lifts from any surface"); both were rejected in
   favour of removal. A guard that waits for the owner stops the whole team while the owner is away.

2. **Session identity.** The identity of a session is the harness `session_id` for a session
   registered by a hook, and (machine, tool, project, role, name) for a manual one. Without a name
   a manual registration has no identity, so every such call creates a new session; the CLI warns
   about it on stderr and asks for a stable `--name`. `leave` does not
   destroy it. A session that acts again with the same identity (a hook, or `chappe` with the
   remembered id) revives the same handle: `left_at` is cleared, the handle is kept, and the inbox
   hook re-registers when the handle is missing or the service answers 410 (#245). A manual
   `register` is idempotent: it reuses `CHAPPE_HANDLE` or the remembered handle, or matches the
   identity of a live or recently ended row, instead of minting a new one (#247).

3. **Delivery never silently drops.** A message to an ended handle goes to the live successor with
   the same identity (same `session_id`, else the same project, role and name). With no live
   successor, and for `@role` with nobody live, it is queued for `QUEUE_TTL` (1 day) and delivered
   to the next registrant that matches. The sender is told where the message went: delivered to
   a successor, queued, or expired (#246). A steward's notice for a branch nobody works on ends
   the same way: queued for `@coordinator`, never the owner (#264).
   *Amended 2026-12-23 (#326):* a successor is a session with the same `session_id`, or the same
   project and branch; the same role or name is not enough, and nothing is queued for another
   session of a role. A message to a closed handle without a successor is refused unless sent
   with `--queue`; a closed session that holds a branch is resumed.

4. **Ephemeral and cloud runners.** A token scoped to a tool with a variable machine name (a new
   kind next to the per-machine token), provisioned once as an environment secret and labelled
   `ephemeral` on registration. The binary and `CHAPPE_URL` are set up by a documented setup-script
   snippet that fetches the release binary. A missing binary or token produces a visible warning
   (hook output, `chappe doctor`), never a silent exit (#248). That the cloud sandbox allows
   outbound traffic to the host is not verified.

5. **Subagents share the parent's identity but cannot end it.** A subagent inherits the parent's
   session id and `CHAPPE_HANDLE`, so it acts as the parent. The hooks only withhold inbox delivery
   from it (`chappe-hooks/src/hook.rs:117-121`, payload field `agent_id`); they do not stop a
   subagent from registering, leaving or sending. `leave` from a non-top-level caller does not
   end the session; with decision 2 a stray leave is then harmless (#273). (This corrects the
   earlier text, which said the hooks keep subagents off the bus.)

6. **Hand-set fields are sticky.** Roles and project set by `register` are kept by a per-field
   `by_hand` flag, as the name is. A hook never overrides them; an explicit `register` does (#266).

7. **Answers are never dropped.** A late answer is delivered and marked late, not refused (#267).
   `answer` is exempt from the hour and ask limits, because an answer refused for budget is lost
   (#268).

8. **The agent can find the binary.** The installer also links `chappe` into a directory on the
   default PATH when it can; the SessionStart briefing gives the absolute path; `chappe doctor`
   checks the PATH an agent process sees, not only the hook PATH (#269).

9. **Every Claude config directory gets the hooks.** The installer and `chappe doctor` cover each
   config directory they find, or the one given by a flag (#270).

10. **Short-lived runs expire.** `register --ephemeral`, set automatically for headless runs, gives
    a short TTL from the last beat; after it the session is not picked for role or project
    routing. Launchers should use `chappe run --` (#271, with #248).

11. **Session ends are observable.** Every end logs and counts its reason (leave, steward replace,
    timeout) and the caller, including whether it came from a subagent (#272).

## Principles

- Delivery never waits for the owner, and nothing a peer or a subagent does may end another
  session's identity.
- Answers are never dropped.

## Consequences

- Handles are stable across `leave`, compaction and `/clear`; a session cannot split its inbox.
- A reply to an asker whose handle changed is kept and reaches the successor, at the cost of
  queued messages being delivered to a later session of the same identity or role, possibly after
  the context moved on. The TTL bounds this.
- Without owner-lifted guards, loop protection can be wrong only in the direction of delay, and
  clears itself.
- A new token kind widens what one secret can do: a leaked runner token can register under any
  machine name. It is scoped to one tool and carries no host or owner rights.
- Message routing grows a successor lookup and a role queue; both are bounded by `QUEUE_TTL`.

## Alternatives rejected

- **Keep the pause and the pair limit, add an owner override** (`/lift` from any surface): still
  blocks until the owner acts.
- **Count only unanswered chatter against the limit:** keeps a guard that can stall a long exchange
  and needs a definition of "answered".
- **Refuse messages to ended handles** (the old behaviour): loses answers whenever the asker's
  handle changes.
- **A new handle per `register`, resolved by the sender via role:** splits the inbox and relies on
  every sender addressing by role.
- **Subagents as separate members:** each would need a handle and a lifecycle for a short-lived
  helper; the parent already speaks for them.
- **One token per cloud session, issued by hand:** does not scale to disposable runners.
