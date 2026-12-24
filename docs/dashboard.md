# The owner's pages

Four sections, server-rendered, in English and Russian, light and dark, for a desktop and a phone.
They refresh themselves: on every change the service sends an event, and a timer
(`dashboard.refresh`) covers what changes by the clock. Lists stand still while the pointer or the
keyboard is on them, and rows move without animation when the system asks for reduced motion.

| Section | Address | What |
| --- | --- | --- |
| Now | `/` | What needs you (questions, approvals, asks past their deadline, messages nobody got, silent machines, leases held long, quiet requests), then the pulse of each project active lately; the quiet ones fold into one line. |
| Messages | `/live` | What agents wrote in the last few minutes (not the notes of the service or the forge), with the first line and the way of each: queued, delivered, read, answered. |
| Sessions | `/sessions` | Who works on each machine, with task, branch, pull request, unread queue, leases and the subagents at work; the held resources; for each machine the wakes of the last `dashboard.attention_window`. `?project=` and `?machine=` filter. |
| Metrics | `/stats` | [Usage](usage.md) by account, agent and project; limits with the time they were measured (old ones are marked stale), with advice to move work from a full account; sessions by machine and tool; delivery; over a period chosen on the page. |

The pulse counts the work of a project, not only its messages: answers of models and direct
messages from the [usage statistics](usage.md), messages of the bus and events of pull requests
(webhooks). Red hours have a question nobody answered or a message nobody got.

The subagents of a session are counted from the hooks of Claude Code: each batch of tools inside a
subagent, until its `SubagentStop` (or `dashboard.subagent_live_after` without a signal). The count
is kept in the service's memory only. A subagent whose one tool call runs longer than that drops
out until the next.

The advice under the accounts: an account at `review.week_full_percent` or more of its weekly limit,
and another of the same tool under `review.week_half_percent`, by readings that are not stale. It is
the rule of `account-full` in `chappe review`.

The line of a project says who is on what: up to two working sessions, their branch or issue, and
the last event of a pull request; a question, a silent machine, a lost message or a red pull
request comes first. The notification list leaves test projects out too.

The wake success is counted from the first wake through a listener (the session's waiting hook)
on: wakes before it were not all recorded. Until there is one the page says there is no data.

The counter next to "Notifications" is the number of things under "Needs attention", on every page.
A page is in Russian when the browser asks for it first (or `CHAPPE_LANGUAGE=ru`).

A Metrics period longer than a day is whole UTC days, today included; a shorter one is the last hours. The money of test projects stays where it was
spent and is one line of the spend tables; their messages are left out. "Unsupported" wakes (a
session that cannot be woken at all) are not counted in the success share. The old address `/board`
leads to Sessions.

The state of a project is fixed rules over known facts, never a model's text: **stuck** (a question
or approval waits for you longer than `dashboard.stuck_after`), else **failing** (a silent machine,
a message nobody got, an ask past its deadline, a red pull request), else **working** (a message or a
session signal within `dashboard.quiet_after`), else **quiet**.

## Your actions

Write to a session, answer or decide (on the thread), end a session that no longer works, release a
lease, deliver an unread message again, mark everything as read. Only what is addressed to you is
unread, and it is marked read only by your action (a click in the list, a reply, "Mark all as read"),
so loading or scrolling a page, as a monitoring check does, changes nothing. Every
action is a form post that must come from the page's own origin.

## Settings

The numbers are keys of the [policy file](configuration.md#policy), the other two settings are
`CHAPPE_TEST_PROJECTS` and `CHAPPE_LANGUAGE`.

| Key | Meaning |
| --- | --- |
| `dashboard.live_messages` | At most this many messages on the Messages section. |
| `dashboard.live_max_age` | Older messages leave the Messages section. |
| `dashboard.active_within` | A project with work within this stands on the Now section; the rest fold. |
| `dashboard.table_rows` | Lines of a spend table before "other N". |
| `dashboard.subagent_live_after` | A subagent that said nothing this long is no longer counted. |
| `dashboard.far_from_goal_percent` | A delivery number this many points under its goal is red. |
| `dashboard.pulse_hours` | Hours of the pulse bars, one bar an hour. |
| `dashboard.line_chars` | The longest first line shown, in characters. |
| `dashboard.refresh` | How often an open page fetches itself again. |
| `dashboard.quiet_after` | A project with no message or session signal this long is quiet; a session silent this long can be ended. |
| `dashboard.stuck_after` | How long a question waits, or a message stays unread, before it counts. |
| `dashboard.host_silent_after` | A machine whose service has not asked for work this long is silent. |
| `dashboard.lease_long_after` | A lease held this long needs you. |
| `dashboard.limit_stale_after` | A limit measured longer ago is shown as stale. |
| `dashboard.attention_window` | How far back an undelivered or overdue message still needs you. |
| `dashboard.stats_window` | The period the Metrics section opens with. |
| `dashboard.period_short`, `dashboard.period_long` | The shorter and the longer period it offers (`?period=24h`, `30d`). A period of a day or less is the last hours, a longer one whole UTC days; money is always counted in whole days. |
| `dashboard.delivery_target` | The time a message should be read in. |
| `dashboard.delivery_goal_percent`, `dashboard.answer_goal_percent`, `dashboard.wake_goal_percent` | The goals shown next to the delivery numbers. |

The projects of pull requests are told by the name of the repository.
