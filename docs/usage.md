# Usage statistics

How many tokens the sessions of all machines use, how many messages they send directly and
through chappe, what that costs of a subscription, and what to do about it. Numbers only.

Off by default. Switch it on with `CHAPPE_USAGE=on` on the service; the host daemon of each
machine then starts to read the logs within five minutes. A machine can keep out with
`CHAPPE_HOST_USAGE=off` in the settings of its daemon.

## Reading it

Every session token may read the numbers; nothing is ever pushed to anybody.

| Command | Endpoint | What |
|---|---|---|
| `chappe usage [--by account\|tool\|machine\|project\|session\|subagent\|model\|day] [--since 7d] [--project P] [--session me]` | `GET /v1/usage` | tokens, weighted usage, money, used limits |
| `chappe stats [--since 7d] [--project P] [--session me]` | `GET /v1/stats` | the usage by session and day, answer rates by project, messages, wakes, webhooks |
| `chappe review [--since 7d]` | `GET /v1/review` | findings by fixed rules |

`--since` takes hours, days or weeks (`24h`, `7d`, `4w`). `--json` prints the service's answer,
which carries `"version": 1`. The commands, the pages and `/metrics` read the same rows through
one query layer.

When to look: a coordinator at the start of a day and before it splits work (`chappe review`,
`chappe usage --by account`), an architect at a weekly review (`chappe stats --since 7d`).

## What leaves a machine

The daemon (`chappe-host`) reads the session logs that Claude Code and Codex write and posts a
report with a fixed schema. The service refuses a report with any other field, a value that is
not a short identifier, or a negative number.

- Per session, hour and model: the session id of the tool, the project (the name in
  `.chappe.yaml` of the working copy, else the name of the repository of the working directory;
  empty outside a git checkout), the type of the subagent, the model, and eight counters: input,
  cache read, cache write, of it kept for an hour, output, answers, direct messages, of them
  inside the session.
- Per account: a hash of its id salted by this service, the tool, and the kind of plan.
- Per account and limit window: the used share and the time of the reset.
- A tool and a version, when a log has a format the daemon does not know.

No text, prompt, file name, path, command, addressee, mail address, name or organisation id is
sent. The daemon keeps how far it has read, and the local account id, in
`usage-state.json` in its state directory (`~/.local/state/chappe`), readable by its owner only.

Update the service before the daemons: an older service refuses a report with a counter it does
not know (the daemon keeps it and sends it again). A daemon that gained a counter reads the logs
of the last 30 days once more; the rows are replaced, never added twice.

### Where a subagent works

The log of a subagent often keeps the directory of the session that started it. A subagent
counts for the repository it last worked in: a `cd` into an absolute path at the start of a
command, or a file it wrote with an edit tool; without either, the directory of its log line.
The paths stay on the machine. Subagents of one type in one session, model and hour are one row:
if they worked in different repositories, the one with the most tokens names it.

Sources per tool:

| Tool | Tokens | Direct messages | Account | Limits |
|---|---|---|---|---|
| Claude Code | `message.usage` of the answers in every config directory, `subagents/` included; each message id once | `SendMessage` tool calls, to own subagents counted apart | `oauthAccount` in `.claude.json` | the status line input (below) |
| Codex | differences of the cumulative `token_count` totals | no data | `creator_account_id` of the log | `rate_limits` of the log |
| other tools | no data | no data | no data | no data |

### Limits of Claude Code

The session log has none. Claude Code documents them as `rate_limits` in the
[status line input](https://code.claude.com/docs/en/statusline), for Pro and Max subscribers,
after the first answer of a session. To collect them, put `chappe statusline` into the status
line of the settings; a status line you have already stays, after `--`:

```json
{ "statusLine": { "type": "command", "command": "chappe statusline -- your-status-command" } }
```

It writes only the two percentages and reset times, for the host daemon to read. Without it the
limit of a Claude account is shown as not known; nothing is estimated.

A Remote Control session runs headless (`--print`) and draws no status line, so it never
reports them. We know of no other documented source (the hooks and the session log carry none):
an account used only that way stays not known.

## Definitions

Every number is counted from the rows of the reports; hours are kept 30 days, then one row a day,
for ever. Days are UTC.

| Number | Counted | Source | Missing |
|---|---|---|---|
| `input` | input tokens not read from or written to the cache | Claude `input_tokens`; Codex `input_tokens` less cached and cache write | other tools |
| `cache_read` | tokens read from the cache | `cache_read_input_tokens`, `cached_input_tokens` | other tools |
| `cache_write` | tokens written to the cache | `cache_creation_input_tokens`, `cache_write_input_tokens` | other tools |
| `cache_write_1h` | of `cache_write`, kept for an hour (the rest for 5 minutes) | `cache_creation.ephemeral_1h_input_tokens` | every tool but Claude Code: 0 |
| `output` | tokens the model wrote, reasoning included | `output_tokens` | other tools |
| `total` | the four above | | |
| `subagent_tokens` | of `total`, used by subagents (counted for their parent session) | `subagents/`, Codex thread spawns | |
| `calls` | answers of the model | one per message id (Claude) or per growth of the totals (Codex) | |
| `direct` | messages an agent sent past chappe to another session | `SendMessage` calls whose `recipient_kind` is not `agent` or `main`; older logs: not to `main` or a subagent id | every tool but Claude Code: "no data" |
| `direct_subagent` | messages between a session and its own subagents | the other `SendMessage` calls; rows older than the counter show them in `direct` | the same |
| `bus` | messages from a registered session to another through chappe (not to the owner, a bot, everyone or oneself; test projects left out) | counted from the messages; for deleted ones from the counters written when stored | has no model and no subagent: the row `-` |
| `weighted` | the tokens priced per class at the model's list price (USD) | the price table | a model without a price gets assumed weights, marked `*` |
| `list_price` | the same, only where the model has a list price | the price table | empty for a model without one |
| share (`share_cents`) | the part of the subscriptions | below | empty without a price |
| `paid, not used` | the price of days on which an account had no usage | below | |
| used limit | the last reading of a window that has not reset | above | not known |
| answer rate | asks sent in the window that have an answer | messages of the service, kept 14 days by default | older asks |

A session that never registered on the bus is counted as `not registered (<project>)`; a review
finding adds the start of its session id, to tell them apart.

## Money

Two numbers that are never mixed:

1. **Share of the subscription.** The monthly price is spread evenly over the days of the
   month. The price of a day is divided among the rows of that account and day in proportion to
   their weighted usage, to the cent. A day without usage is `paid, not used` and belongs to
   nobody. Shares and unused money of a month add up to the price.
2. **The same usage at list prices**, to see how many times over the subscription pays for itself.

Prices are configuration: `CHAPPE_USAGE_FILE` names a JSON file, read when it is needed. No
subscription price is shipped. List prices are shipped (Anthropic as read on 2026-12-24, Claude
Haiku 5.5 at the rate for prompts up to 100,000 tokens; OpenAI as read on 2026-12-23, standard
tier, short context); cache writes kept for 5 minutes and for an hour have their own prices
(`cache_write` and, optional in the file, `cache_write_1h`). They are also the weights.
An entry of the file replaces the shipped one from its `from` date on. A model
newer than the shipped table has no list price until the file gives it one.

```json
{
  "currency": "EUR",
  "accounts": {
    "0123456789abcdef": { "label": "work", "monthly": [{ "from": "2026-12-01", "price": 90 }] }
  },
  "models": [
    { "model": "example-model", "from": "2026-12-01",
      "input": 1, "cache_read": 0.1, "cache_write": 1.25, "cache_write_1h": 2, "output": 5 }
  ]
}
```

The hash of an account is what `chappe usage --by account` shows before it has a label.

## Review

Each finding has its number, the limit it passed and what to do, and names sessions, projects,
machines and account labels only. The limits are `review.*` of the
[policy](configuration.md#policy).

The test projects (`CHAPPE_TEST_PROJECTS`) are left out of the review. `--since` holds for every
rule: a reading or log format older than it is not reported (at most two days for formats,
and `account-idle` needs its third week to end inside it); `host` and `resource-wait` describe
the present. Sessions that show under one name are one `long-context` finding.

| Rule | Found when | Setting (default) |
|---|---|---|
| `long-context` | a session reads this many times more cache per answer than the median of three or more sessions | `review.cache_factor` (3), `review.cache_min_calls` (20) |
| `asks-unanswered` | less than this share of a project's asks is answered | `review.answer_percent` (70), `review.min_asks` (3) |
| `asks-late` | less than that share of the answers came before the deadline | the same |
| `wakes-failing` | more wakes than this failed for one reason on a machine and tool | `review.wake_failures` (3) |
| `host` | a host daemon is silent or older than the service | |
| `format-not-known` | a log format the daemon cannot read (also on the Hosts page) | |
| `resource-wait` | a session waits longer than this for a resource of `chappe lease` | `review.wait_after` (30m) |
| `refused-by-limit` | messages were refused by a limit | |
| `account-full` | an account reached its weekly limit while another of the same tool used little | `review.week_full_percent` (95), `review.week_half_percent` (50) |
| `account-idle` | an account used less than this of its weekly limit three weeks in a row | `review.week_low_percent` (20) |
| `session-takes-the-day` | one of several sessions has more than this of an account's day | `review.day_share_percent` (40) |
| `dear-model` | a subagent type of a project, mostly run on one model, also ran on one this many times as dear | `review.dear_factor` (2) |

Rules that were proposed and are not there, because the data does not show them reliably: a pair
of sessions that writes mostly direct across machines (addressees are not collected), subagents
that end without a commit or a report.
