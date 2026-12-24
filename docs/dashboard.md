# The owner's pages

Four sections, server-rendered, in English and Russian, light and dark, for a desktop and a phone.
They refresh themselves: on every change the service sends an event, and a timer
(`dashboard.refresh`) covers what changes by the clock. Lists stand still while the pointer or the
keyboard is on them, and rows move without animation when the system asks for reduced motion.

| Section | Address | What |
| --- | --- | --- |
| Now | `/` | What needs you (questions, approvals, asks past their deadline, messages nobody got, silent machines, leases held long, quiet requests), then the pulse of each project. |
| Messages | `/live` | The last few messages with the first line and the way of each: queued, delivered, read, answered. |
| Sessions | `/sessions` | Who works on each machine, with task, branch, pull request, unread queue and leases; the held resources. `?project=` and `?machine=` filter. |
| Metrics | `/stats` | [Usage](usage.md) by account, agent and project; limits with the time they were measured (old ones are marked stale); delivery. |

The state of a project is fixed rules over known facts, never a model's text: **stuck** (a question
or approval waits for you longer than `dashboard.stuck_after`), else **failing** (a silent machine,
a message nobody got, an ask past its deadline, a red pull request), else **working** (a message or a
session signal within `dashboard.quiet_after`), else **quiet**.

## Your actions

Write to a session, answer or decide (on the thread), end a session that no longer works, release a
lease, deliver an unread message again, mark everything as read. A page only marks something read
when you touch it (click, key, scroll), so a monitoring check of the address changes nothing. Every
action is a form post that must come from the page's own origin.

## Settings

The numbers are keys of the [policy file](configuration.md#policy), the other two settings are
`CHAPPE_TEST_PROJECTS` and `CHAPPE_LANGUAGE`.

| Key | Meaning |
| --- | --- |
| `dashboard.live_messages` | Messages on the Messages section. |
| `dashboard.pulse_hours` | Hours of the pulse bars, one bar an hour. |
| `dashboard.line_chars` | The longest first line shown, in characters. |
| `dashboard.refresh` | How often an open page fetches itself again. |
| `dashboard.quiet_after` | A project with no message or session signal this long is quiet; a session silent this long can be ended. |
| `dashboard.stuck_after` | How long a question waits, or a message stays unread, before it counts. |
| `dashboard.host_silent_after` | A machine whose service has not asked for work this long is silent. |
| `dashboard.lease_long_after` | A lease held this long needs you. |
| `dashboard.limit_stale_after` | A limit measured longer ago is shown as stale. |
| `dashboard.attention_window` | How far back an undelivered or overdue message still needs you. |
| `dashboard.stats_window` | The window of the Metrics section. |
| `dashboard.delivery_target` | The time a message should be read in. |
| `dashboard.delivery_goal_percent`, `dashboard.answer_goal_percent`, `dashboard.wake_goal_percent` | The goals shown next to the delivery numbers. |

The projects of pull requests are told by the name of the repository.
