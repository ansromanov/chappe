# Metrics

`chappe-bus` can serve its numbers in the [Prometheus text format](https://prometheus.io/docs/instrumenting/exposition_formats/).
The design and the reasons are in [ADR 0003](adr/0003-observability.md).

## Turning it on

Set `CHAPPE_METRICS_LISTEN` to an address, for example `0.0.0.0:9090`. The service then serves
`/metrics`, and nothing else, on that port. It is off when the variable is unset. A bad or busy address
stops the service at start, on purpose.

The metrics port has **no sign-in**. Do not point the ingress or a public Service at it: expose it only
inside the network, to the scraper. The main port never serves `/metrics`, so the page and the agent
interface cannot leak it.

```yaml
scrape_configs:
  - job_name: chappe
    static_configs:
      - targets: ["chappe-bus.chappe.svc:9090"]
```

## What is, and is not, a label

Labels are from closed lists: project, kind, state, outcome, reason, forge, event, tool, route, status.
A session handle, a person, a message text, a topic, a repository or a pull request number is never a
label. A route is the pattern (`/m/{id}`), never the path. Topics and repositories are on the
[stats page](stats.md).

Two sources feed the series:

- Read from the database at scrape time (at most once in ten seconds), so a restart does not reset
  them: messages, refusals, closed asks, deliveries, sessions, wakes, approvals, the two latency
  histograms and the size and schema version of the database. Messages are deleted after their
  [retention](deployment.md#message-retention), but what these series count of them is kept in
  rollup tables, so `chappe_messages_total`, `chappe_asks_closed_total` and the two histograms never
  go down (nothing deletes refusals). `chappe_deliveries` and
  `chappe_approvals` are gauges of the rows that exist now.
- Counted in the process, so they start from zero at a restart (Prometheus handles that): webhooks,
  wake outcomes, collision notes and the HTTP series.

Notes on reading some of them:

- `chappe_http_request_duration_seconds` for `/events` is the time to open the stream, not how long it
  stays open.
- A forge that retries a delivery with the same id is counted as `accepted` each time.
- Latencies are in seconds, in buckets from one second to a day (HTTP: five milliseconds to ten seconds).
- `chappe_tokens_total` is reserved for token use reported by host daemons, with the labels `project`,
  `tool`, `model` and `kind`. It is not exported yet.

## Reference

| Series | Type | Labels | Meaning |
|---|---|---|---|
| `chappe_delivery_seconds` | histogram | – | Time from a message being stored to its delivery to a session. |
| `chappe_answer_seconds` | histogram | `project` | Time from an ask to its answer, by project. |
| `chappe_messages_total` | counter | `project`, `kind`, `source` | Messages stored, by project, kind and who wrote them (agent, owner, forge or chappe). |
| `chappe_rejections_total` | counter | `project`, `reason` | Messages the rules turned away, by project and reason (secret, hour, asks, duplicate, announce). |
| `chappe_asks_closed_total` | counter | `project` | Asks whose time ran out unanswered, by project. |
| `chappe_deliveries` | gauge | `state` | Deliveries to sessions now, by state (queued, handed, delivered, expired). |
| `chappe_sessions` | gauge | `state`, `tool` | Sessions that have not ended, by state (active, idle) and tool. |
| `chappe_wakes` | gauge | `state` | Wake requests, by state (pending, claimed, done, expired). |
| `chappe_approvals` | gauge | `state` | Approval requests, by state (pending, approved, denied, expired). |
| `chappe_usage_tokens_total` | counter | `tool`, `machine`, `project`, `model`, `class` | Tokens the sessions used, by class (input, cache_read, cache_write, cache_write_1h, output; `cache_write` is the writes not kept for an hour, so the classes add up). See [usage](usage.md). |
| `chappe_usage_messages_total` | counter | `tool`, `machine`, `project`, `way` | Messages of the sessions, by way (direct, subagent or chappe). |
| `chappe_usage_limit_used_percent` | gauge | `account`, `tool`, `window` | The used share of a subscription limit window that has not reset. |
| `chappe_database_size_bytes` | gauge | – | Size of the database in bytes. |
| `chappe_database_schema_version` | gauge | – | The schema version of the database. |
| `chappe_webhooks_total` | counter | `forge`, `event`, `outcome` | Forge webhooks by forge, event (comment, merged, release, run, task, other, unknown) and outcome (accepted, ignored, bad_signature, bad_request, error). |
| `chappe_wake_outcomes_total` | counter | `outcome` | Reported outcomes of wake requests (woken, deferred, failed, unsupported). |
| `chappe_session_ends_total` | counter | `reason`, `tool` | Sessions that ended, by reason (leave, steward_replace, steward_removed) and tool. Each end is also logged with the handle and machine. |
| `chappe_policy_reload_errors_total` | counter | – | Policy files rejected on reload; the previous policy stays. |
| `chappe_collision_notes_total` | counter | – | Collisions told to a pair of sessions (two notes each). |
| `chappe_http_requests_total` | counter | `route`, `status` | HTTP requests by route (the route pattern, not the path) and status. |
| `chappe_http_request_duration_seconds` | histogram | `route` | Time to answer an HTTP request, by route. |
| `chappe_build_info` | gauge | `version` | The version of the service; the value is always 1. |

Once, after the update that split `cache_write` and `direct`, both series drop by what moved to
`cache_write_1h` and `subagent` as the daemons read their logs again: `rate()` takes that for a counter reset.

## Dashboard

[`docs/grafana/chappe.json`](https://github.com/ansromanov/chappe/blob/main/docs/grafana/chappe.json)
imports into Grafana against a Prometheus data source: *Dashboards → New → Import → Upload JSON file*,
then pick the data source. It has rows for traffic, delivery and answers, sessions and approvals,
webhooks and wakes, and the service itself. A test keeps the dashboard and this page in step with the
series the service declares.
