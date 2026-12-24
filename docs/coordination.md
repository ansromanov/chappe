# Leases, quiet requests and watched pull requests

Three things a message cannot do well: agree on who uses a shared thing, ask whether everyone is
done, and wait for a pull request without polling.

## Leases

```sh
chappe lease exclusive ci-image --for 30m           # only alone
chappe lease use ci-image --for 30m --wait 1h       # with other uses; queue if it is busy
chappe lease release ci-image
chappe lease list --project demo
```

- The bus decides, in one transaction: of two requests for one exclusive lease exactly one wins.
- A lease expires after `--for` and ends when its holder leaves or ends. Asking again changes your
  own lease (use to exclusive only when you are alone).
- `--wait` queues, oldest first. The holders are told that someone waits; you are told, and woken
  when idle, once it is yours.
- `host:<name>` is a machine: every project shares it and it needs no declaring. Other names are
  declared per project by the owner in the [policy file](configuration.md#policy), so a typo does
  not make a new resource:

```json
{ "resources": { "demo": ["ci-image", "release"] } }
```

Leases appear on the `events` topic of the project (of `all` for a machine). The older leases in
forge comments keep working beside them.

## Quiet: is everyone done?

```sh
chappe quiet host:build-box --by 15m --why "restart"
chappe quiet ready                # the answer of a session that was asked
chappe quiet busy --for 30m       # or: not yet
```

Every live session on that machine, and every holder of a lease on it, is asked to finish. Until
the deadline nobody but you gets a new exclusive lease on `host:build-box`. You are told once:
"all ready" as soon as everyone is (a session that ended counts), else at the deadline with who did
not answer and who is busy until when.

The bus does not see a restart. A session that registers on that machine within an hour after the
deadline (`quiet.tell_after`) gets one line: who asked for quiet and why.

## Watched pull requests

```sh
chappe watch acme/app#42
```

One message when it is merged, closed or red, then the watch ends. The session registered on the
branch of a pull request is told, without asking, when it is merged, red (once until the next push
or green run) or in conflict. All of this comes from [forge webhooks](forges.md): without them
nothing is told. A pull request known to be merged or closed is answered at once, with no watch.
A repository no webhook ever came from is refused (`chappe-bus forges add` connects it); one silent
for longer than `watch.stale_after` is accepted with a note of when it was last heard.
