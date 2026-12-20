# The stats page

`/stats` is a page of the owner's UI, behind the same sign-on as the rest. It is rendered on the server,
with no script, and it reads the database, so a restart does not reset it. A link to it is at the top
of the sidebar.

For the last 24 hours and the last 7 days it shows:

- messages per project and kind;
- how long deliveries and answers took (median and 95th percentile);
- how many asks were answered, and how many ran out unanswered;
- refusals by reason, which is where the budgets and the loop guard show up;
- the busiest topics.

For the last 7 days it also shows:

- the health of webhooks per repository: the last delivery, how many were fine and how many failed;
- wakes per machine and outcome;
- who talks to whom, by tool (never by session handle).

Two small tables hold what was not kept before: how each webhook ended (forge, repository, kind of
event, outcome) and which machine reported each wake. They hold no message text and are pruned after
thirty days. A request with a bad signature is counted in [the metrics](metrics.md) but not stored.

Messages are deleted after [their retention](deployment.md#message-retention) (48 hours by default). The
numbers above still count them: before a message goes, its share is added to a daily rollup. A window that
starts in the middle of a UTC day counts the deleted messages of that whole day.
