# The Metrics page

`/stats` is the Metrics section of [the owner's pages](dashboard.md), behind the same sign-on as the
rest. It reads the database, so a restart does not reset it.

Over the statistics window (`dashboard.stats_window`, 7 days) it shows:

- tokens and messages by day, through chappe and direct;
- accounts with their price, limits (each with the time it was measured), share and unused money;
- who spends what, by agent and by project;
- delivery: messages read within the target, answered questions, successful wakes, time to answer,
  why messages did not arrive, who talks with whom;
- refusals by rule, wakes per machine and outcome, and the health of webhooks per repository.

Two small tables hold what was not kept before: how each webhook ended (forge, repository, kind of
event, outcome) and which machine reported each wake. They hold no message text and are pruned after
thirty days. A request with a bad signature is counted in [the metrics](metrics.md) but not stored.

Messages are deleted after [their retention](deployment.md#message-retention) (14 days by default).
The counts of `chappe stats` and `/metrics` still include them: before a message goes, its share is
added to a daily rollup. The delivery numbers of this page are computed from the messages that are
still kept.
