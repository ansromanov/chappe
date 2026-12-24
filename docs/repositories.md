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
chappe-bus forges sync --apply --renew-hooks   # after CHAPPE_WEBHOOK_SECRET changed
```

Archived repositories are left alone. `--renew-hooks` makes a new hook with the current secret in every
Gitea repository that has ours, then deletes the old one. The secret of the GitHub App is changed in the
App's settings on GitHub, and the file in `CHAPPE_GITHUB_APP_DIR` with it.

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
`CHAPPE_GITHUB_POLL_EVERY`, with the same parser and the same events. A poll pages back to the last delivery it read, so none is missed while the service was down, as far as
GitHub keeps them (three days). The App asks for read permissions only.

### Several accounts

A private App installs only on the account that owns it. For repositories of several accounts, create
one private App for each (`--org` for an organization, its own `--name`, since names are unique on
GitHub, and its own `--dir`), with the same webhook address, and name every directory:

```sh
chappe-bus github-app create --url https://hooks.example --dir /etc/chappe/app-acme --name chappe-acme --org acme
chappe-bus github-app create --url https://hooks.example --dir /etc/chappe/app-globex --name chappe-globex --org globex
CHAPPE_GITHUB_APP_DIR=/etc/chappe/app-acme,/etc/chappe/app-globex
```

(`acme` and `globex` are made-up names.) `/hooks/github` accepts the secret of any of them.
`CHAPPE_GITHUB_MODE` holds for all: in `poll` mode each App's deliveries are asked for on their own,
and one that fails does not hold back the others. `sync` reads them as one forge: when one App cannot
be listed, the GitHub part of that run changes nothing. A public App is not needed and not offered.

## Gitea

Make a bot account, make it an administrator of the repositories, and give the service its token
(`read:user` to list its repositories, and `write:repository`, which covers reading, to read files
and manage webhooks) in `CHAPPE_GITEA_TOKEN_FILE`, with `CHAPPE_GITEA_URL`,
`CHAPPE_HOOKS_URL` and `CHAPPE_WEBHOOK_SECRET`. `sync` creates a webhook to `<url>/hooks/gitea` in every joined
repository (with `all`: every repository it administers) and removes it when the file goes. A hook with that
address that was made by hand is taken over, not doubled. Gitea does not send a delivery again: what it
sends in the seconds while the service restarts is lost.
