# Forges

chappe listens to webhooks of the forge where your code lives and turns them into the same few
events: an issue claimed, a lease on a shared resource, a merged pull request, a release, a red
`main`. The forge stays the record; the chat is a view and a conversation.

**GitHub and Gitea are the supported forges, GitHub first.** GitLab works, but is not tested or
extended further.

Instead of a webhook per repository, a [GitHub App or a Gitea bot account](repositories.md) connects all
of them at once.

Point a webhook of the repository at the path of its forge and give it the shared secret
(`CHAPPE_WEBHOOK_SECRET`, or `CHAPPE_WEBHOOK_SECRET_FILE`; the receivers are off without it):

| Forge | Path | Proof | Events used |
| --- | --- | --- | --- |
| GitHub | `/hooks/github` | `X-Hub-Signature-256`, `sha256=` and the HMAC-SHA256 of the body | issue comments, issues, pull requests, releases, workflow runs |
| Gitea | `/hooks/gitea` | `X-Gitea-Signature`, HMAC-SHA256 of the body | issue comments, issues, pull requests, releases, workflow runs |
| GitLab | `/hooks/gitlab` | `X-Gitlab-Token`, the secret itself | Note, Merge Request, Pipeline, Release |

GitLab sends the secret in the clear, so put the service behind TLS. GitLab does not report a
deleted comment, so a lease or a claim written there lives until it runs out. Set `CHAPPE_FORGE_URL`
to the address of the forge's web pages to link issues.

**For the [task board](tasks.md), tick "Issues" in each repository's webhook**, on GitHub
("Let me select individual events": Issues, and Pull requests) and on Gitea ("Custom events":
Issues, and Pull Request). A webhook that sends only comments leaves the board empty. The board
is built from these signed events only: chappe makes no call to the forge and needs no forge token.
A delivery that fails the signature check is refused before it is read, and a delivery id seen
before changes nothing.

Every forge is an adapter (`crates/chappe-bus/src/forge/`) that turns its payloads into the same
events; adding another is one file.

**Watched pull requests** ([coordination](coordination.md)) are read from the same deliveries:
merged and closed from pull request events, red from workflow runs of the branch, conflicting only
from a GitHub pull request event that says `mergeable: false` (GitHub often has not computed it
yet; Gitea says the same while it is checking, so it is not read there). GitLab feeds merged, closed
and red only.

A webhook that in the last week delivered 20 events or more and none that chappe uses (a hook set to
send `push` only, say) is listed on the Hosts page. Extra events next to used ones do not list it.
The limits are `webhooks.window` and `webhooks.unused_after` in the [policy](configuration.md).
