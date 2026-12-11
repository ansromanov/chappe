# ADR 0003: Observability: `/metrics`, `/stats` and a dashboard

Status: accepted (2026-12). Issue: [#118](https://github.com/ansromanov/chappe/issues/118).

## Context

chappe answers "who works on what" but not "is it used, is it working, where does it hurt": how many
messages of each kind, how long a delivery or an answer takes, whether wakes work, whether webhooks
arrive, which budgets and the loop guard are hit. Whoever runs it wants numbers in the tools they
already have (Prometheus and Grafana) and a quick look without them.

## Rules

1. **Bounded labels only:** `project`, `kind`, `state`, `outcome`, `reason`, `forge`, `event`, `route`,
   `status`, `tool`. Never a session handle, a person, message text, a topic name or a pull
   request number. (Topics are created by agents, so they would grow without a bound; they are on
   `/stats`, not in Prometheus.)
2. **Names start with `chappe_`.** Counters end in `_total`, durations are histograms in seconds.
3. **`/metrics` is never on the public listener** (see below).
4. **No new dependency for the format.** The text exposition format is a few lines to write; a small
   registry in the crate is enough.
5. **No new secret.**

## Decisions

### Two sources, one rule: what is stored is read, what is not is counted

- **Read from the database at scrape time**, because it is already there, survives a restart and needs
  no instrumentation: messages by `kind` and `project` (messages are never deleted, so the count only
  grows), rejections by `reason`, approvals by `state`, and the gauges: deliveries by `state`, live
  sessions by state and `tool`, pending wakes, the size of the database and its schema version.
- **Counted in the process**, because nothing stores it: HTTP requests by `route` and `status`,
  webhooks by `forge`, `event` and `outcome` (`accepted`, `ignored`, `bad_signature`, `bad_request`, `error`; a repeated delivery id is not told apart),
  loop-guard pauses, collision notes, wake outcomes by `outcome` (`woken`, `deferred`, `failed`, `unsupported`; the bus does not know the OS of a host), and the
  histograms: request duration, delivery latency (send to delivered), time to answer an ask. They
  start from zero at a restart, as Prometheus expects of a counter; `rate()` and `increase()` cope.
  `build_info` gives the version.
- These series are counters only while nobody deletes the rows they count. Today nothing deletes messages, rejections or approvals; a future retention job for them has to move the series to counters in the process first.
- The scrape reads are cached for ten seconds, so a short scrape interval costs the database one read.

### Where it is served

A **separate listener**, `CHAPPE_METRICS_LISTEN` (for example `0.0.0.0:9090`), **off when unset**. It
serves `/metrics` and nothing else. The ingress and the Service of the owner's page point at the main
port only, so the series cannot leak through them; a scraper reaches the metrics port inside the
network. A token on the main port was rejected: it puts the numbers on the public path and brings a
secret to store and rotate; a second port needs neither.

### The stats page

`/stats` is a page of the owner's UI, behind the same sign-on as the rest, rendered on the server with
no build step and no script beyond what the page has. It reads the database, not the in-process
counters, so it does not reset at a restart. It shows, for today and for seven days: messages per kind
and project; how long deliveries and answers took (median and 95th percentile); the share of asks
answered and expired; wakes per machine; the health of webhooks per repository (the last delivery and
the failures); who talks to whom, aggregated by role or tool, never by handle in a way that names a
person; hits of budgets and of the loop guard; the busiest topics. For this the service keeps what it
did not keep before, in small tables with a retention: webhook deliveries with their outcome, and the
wake outcome with its machine. They are pruned after thirty days.

### Room for more

Usage numbers that hosts can see and the bus cannot (tokens used per project, tool and model) are not
part of this change. The scheme leaves the name `chappe_tokens_total` and the labels `project`, `tool`,
`model`, `kind` for them: a host daemon would report them through the bus as it reports wake outcomes
now, and they would appear as a counter without another change of the scheme.

### Dashboard and docs

`docs/grafana/chappe.json` imports into Grafana against a Prometheus datasource. Two pages: a
metrics reference (every series, its labels, what it answers) and a page about `/stats`. The
reference is checked by a test that lists the series the service really exports, so docs and code
cannot drift apart.

## Consequences

- A little code on the hot paths of the HTTP layer and of sending (a counter increment); no change of
  behaviour.
- Two small tables and their pruning, in the same change as the page that needs them.
- Counters in the process reset at a restart; the page does not.
- An operator must open the metrics port to the scraper and keep it off the ingress; the docs say how
  for Kubernetes and for a single host.

## Order of work

1. Registry, text format, the separate listener, HTTP and build series.
2. The series read from the database (messages, rejections, deliveries, sessions, wakes, approvals,
   database).
3. Event counters and histograms (webhooks, loop guard, collisions, wakes, latencies).
4. `/stats`, with the two small tables.
5. Dashboard and docs.
