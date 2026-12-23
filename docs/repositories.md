# `.chappe.yaml` and connecting the forges

A repository says itself how it uses chappe, in `.chappe.yaml` in its root. Everything it does not say comes from
defaults. `chappe.yaml` is accepted too; having both is an error.

```yaml
# yaml-language-server: $schema=chappe.schema.json
version: 1
project: web            # default: the name of the repository
events: [pull_request, workflow_run, issues, issue_comment, release]   # default: all of these; [] = none
resources: [staging-db]  # names that can be leased, added to those of the installation
limits: {messages_per_hour: 60}
notify: {merged: author, red: author, conflict: author}                # author | none
```

Every key is optional. The [JSON schema](chappe.schema.json) helps editors; `chappe config check [FILE]` tests a
file locally, `chappe config show [--repo OWNER/NAME]` prints the values in force and where each comes from.

## Precedence

1. The built-in default.
2. The settings of the service: environment variables, then the [policy file](configuration.md#policy).
3. The repository's `.chappe.yaml`, only the one on the **default branch**. The copy in a working tree is used by the
   client for one thing, the name of the project, so a branch cannot change rules.

`resources` add to those of the service. `limits` may make a limit tighter freely, and looser only up to
`repositories.max_messages_per_hour` (or the service's own value, when that is higher). When several repositories
of one project set a limit, the tightest counts.

A repository **cannot** override: tokens and secrets; permissions, roles and who may do what; guards (rate limits
of other kinds, duplicate windows, retention, body sizes); prices, currency and account labels of the usage
statistics; settings of other projects; addresses. Such keys are unknown keys and refuse the file.

An unknown key or a wrong value: the last good version stays in force; the Hosts page, `chappe doctor`,
`chappe config show` and `forges sync` name the file, the line and the reason.

## Joining and leaving

`CHAPPE_REPOSITORIES` decides for repositories without a file: `all` (default) takes their events, `opt-in` drops
them. With `opt-in`, a repository joins by adding an empty `.chappe.yaml` and leaves by removing it. GitLab is not
synced, so with `opt-in` its events are dropped.

The service reads the files every `CHAPPE_FORGES_SYNC_EVERY`. By hand:

```sh
chappe-bus forges sync           # prints the plan
chappe-bus forges sync --apply
```

It takes the same `CHAPPE_*` variables as the service and uses its database.

## GitHub: a GitHub App

One webhook for all repositories; no hook and no token per repository.

1. Choose the public https address of the receiver and route only `/hooks/*` to it, best to its own listener
   (`CHAPPE_HOOKS_LISTEN`).
2. Run on a machine with a browser (or through `ssh -L 8765:127.0.0.1:8765 HOST`):

   ```sh
   chappe-bus github-app create --url https://hooks.example --dir ./github-app   # --org NAME for an organization
   ```

3. Open the printed address, continue to GitHub and confirm there. The App asks to **read** metadata, contents,
   pull requests, checks, actions and issues, and subscribes to issues, issue comments, pull requests, releases and
   workflow runs. Its webhook is `<url>/hooks/github`.
4. `./github-app` now holds `app-id`, `private-key.pem` and `webhook-secret` (mode 0600, never overwritten, never
   printed). Move the directory into your secret store, mount it into the service and set `CHAPPE_GITHUB_APP_DIR`.
   Do not commit it or paste it anywhere.
5. Install the App on the account or organization (the last page of the flow links there) and choose the
   repositories. Remove the webhooks you made by hand in those repositories, or events arrive twice.

`/hooks/github` is then checked with the App's webhook secret; `/hooks/gitea` and `/hooks/gitlab` keep
`CHAPPE_WEBHOOK_SECRET`.

When nothing can reach the service, set `CHAPPE_GITHUB_MODE=poll`: it asks for the App's deliveries every
`CHAPPE_GITHUB_POLL_EVERY`, with the same parser and the same events. One poll reads the latest 100 deliveries:
with more than that between two polls, the older ones are missed.

## Gitea

Make a bot account, make it an administrator of the repositories, and give the service its token
(`read:repository` and `write:repository`) in `CHAPPE_GITEA_TOKEN_FILE`, with `CHAPPE_GITEA_URL`,
`CHAPPE_HOOKS_URL` and `CHAPPE_WEBHOOK_SECRET`. `sync` creates a webhook to `<url>/hooks/gitea` in every joined
repository (with `all`: every repository it administers) and removes it when the file goes. A hook with that
address that was made by hand is taken over, not doubled.
