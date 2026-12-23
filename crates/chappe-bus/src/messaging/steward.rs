//! The steward's notices: a bot that follows pull requests tells the author's
//! session when its pull request needs it. Instead of the ordinary budgets it gets
//! one notice per (pull request, head commit, reason), and a ceiling per hour.

use super::*;

/// Notices of one steward bot in an hour, whatever the keys.
pub const MAX_STEWARD_PER_HOUR: i64 = 60;

/// Why a steward writes: a closed list, like the kinds.
pub const REASONS: [(&str, &str); 7] = [
    ("checks-red", "a check is red"),
    ("main-red", "the default branch went red after the merge"),
    ("review-threads", "review threads are unresolved"),
    ("not-merging", "green but not merging"),
    ("awaiting-review", "only the review marker is missing"),
    // Goes to the owner, see [`handover`].
    (
        handover::HANDED_OVER,
        "the steward gives up on the pull request",
    ),
    // Goes to the owner and names no pull request, see [`digest`].
    (digest::DIGEST, "a summary of the pull requests it follows"),
];

/// What a steward's notice is about.
#[derive(Clone, Debug)]
pub(super) struct PullKey {
    /// `owner/repo#number`.
    pub(super) pull: String,
    /// The head commit, lowercase hex.
    pub(super) head: String,
    pub(super) reason: &'static str,
}

impl PullKey {
    /// The line of the message text.
    pub(super) fn line(&self) -> String {
        let label = REASONS
            .iter()
            .find(|(r, _)| *r == self.reason)
            .map_or("", |(_, l)| l);
        let short: String = self.head.chars().take(12).collect();
        format!("{} at {short}: {label}", self.pull)
    }
}

fn valid_repo_part(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// One pull request, one key: owner and repo in lowercase (forges compare them so), the
/// number without leading zeros. `None`: not `owner/repo#number`.
pub(crate) fn canonical_pull(pull: &str) -> Option<String> {
    let (repo, number) = pull.split_once('#')?;
    let (owner, name) = repo.split_once('/')?;
    let digits = number.trim_start_matches('0');
    let ok = valid_repo_part(owner)
        && valid_repo_part(name)
        && !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit())
        && (1..=9).contains(&digits.len());
    let number: u32 = digits.parse().ok().filter(|_| ok)?;
    Some(format!(
        "{}/{}#{number}",
        owner.to_ascii_lowercase(),
        name.to_ascii_lowercase()
    ))
}

/// `--pull`, `--head` and `--reason`, all three or none, checked for shape.
pub(super) fn clean_pull(o: &Outgoing) -> Result<Option<PullKey>> {
    let pull = field("pull", &o.pull, 200)?;
    let head = field("head", &o.head, 64)?;
    let reason = field("reason", &o.reason, 32)?;
    if reason.as_deref() == Some(digest::DIGEST) {
        if pull.is_some() || head.is_some() {
            return invalid(
                "a digest (--reason digest) is about no pull request: no --pull, no --head",
            );
        }
        return Ok(Some(PullKey {
            pull: digest::DIGEST.into(),
            head: String::new(),
            reason: digest::DIGEST,
        }));
    }
    let (pull, head, reason) = match (pull, head, reason) {
        (None, None, None) => return Ok(None),
        (Some(p), Some(h), Some(r)) => (p, h, r),
        (p, h, r) => {
            let missing: Vec<&str> = [
                ("--pull", p.is_none()),
                ("--head", h.is_none()),
                ("--reason", r.is_none()),
            ]
            .into_iter()
            .filter(|(_, m)| *m)
            .map(|(n, _)| n)
            .collect();
            return invalid(format!(
                "a notice about a pull request needs --pull, --head and --reason; missing {}",
                missing.join(", ")
            ));
        }
    };
    let Some(pull) = canonical_pull(&pull) else {
        return invalid("--pull: owner/repo#number, for example acme/app#7");
    };
    // The full commit id, so that one commit is one key.
    let head = head.to_ascii_lowercase();
    if !matches!(head.len(), 40 | 64) || !head.chars().all(|c| c.is_ascii_hexdigit()) {
        return invalid("--head: the full head commit id, 40 (or 64) hex digits");
    }
    let Some((reason, _)) = REASONS.iter().find(|(r, _)| *r == reason) else {
        let all: Vec<&str> = REASONS.iter().map(|(r, _)| *r).collect();
        return invalid(format!("--reason: one of {}", all.join(", ")));
    };
    Ok(Some(PullKey { pull, head, reason }))
}

/// The reason that may go to the project's developers (`@dev`, or `project:<name>`): the
/// default branch is red, which every developer of the project needs to know, not only
/// the author of the pull request that was merged.
pub(super) const MAIN_RED: &str = "main-red";

/// The role `main-red` may be sent to.
const DEVELOPERS: &str = "@dev";

/// Whether a steward's notice with `reason` may go `to` this address: one session (a handle
/// or a branch) for every reason, and `main-red` also to `@dev` or `project:<name>`.
fn check_address(reason: &str, to: Option<&str>) -> Result<()> {
    let Some(to) = to else { return Ok(()) };
    let group = to.starts_with('@') || to.starts_with("project:");
    match (group, reason == MAIN_RED, to) {
        (false, _, _) => Ok(()),
        (true, true, DEVELOPERS) => Ok(()),
        (true, true, t) if t.starts_with("project:") => Ok(()),
        (true, true, _) => invalid(
            "a main-red notice goes to a session, @dev (the developers of your project) or project:<name>, not to another role",
        ),
        (true, false, _) => invalid(
            "a steward's notice goes to one session: the author's handle, not a role or a project (only main-red may go to @dev or project:<name>)",
        ),
    }
}

/// A steward sends only notices about pull requests, each to one session (but `main-red`,
/// see [`check_address`]); nobody else names a pull request.
pub(super) fn check_sender(
    kind: Kind,
    me: &Session,
    key: Option<&PullKey>,
    to: Option<&str>,
) -> Result<()> {
    match (me.steward, kind, key) {
        (true, Kind::Notice, Some(key)) => check_address(key.reason, to),
        (false, _, None) => Ok(()),
        (true, Kind::Notice, None) => {
            invalid("a steward's notice needs --pull, --head and --reason")
        }
        (true, _, _) => invalid("a steward sends only notices about pull requests"),
        (false, _, Some(_)) => {
            invalid("--pull, --head and --reason are for the notices of a steward only")
        }
    }
}

impl PullKey {
    /// The key as it is stored, for the bot `agent` (`tool@machine` of the steward).
    pub(super) fn notice<'a>(&'a self, agent: &'a str) -> StewardNotice<'a> {
        StewardNotice {
            agent,
            pull: &self.pull,
            head: &self.head,
            reason: self.reason,
        }
    }
}

/// The steward's budget, instead of the ordinary ones: one notice per key, and
/// [`MAX_STEWARD_PER_HOUR`] in an hour.
pub(super) fn budget_refusal(key: &PullKey, facts: StewardFacts) -> Option<(&'static str, String)> {
    if let Some(at) = facts.told_at {
        return Some((
            "steward-repeat",
            format!(
                "budget: one notice per pull request, head commit and reason; {} was told at {} UTC",
                key.line(),
                format_hm(at)
            ),
        ));
    }
    if facts.in_hour >= MAX_STEWARD_PER_HOUR {
        return Some((
            "steward-hour",
            format!("budget: {MAX_STEWARD_PER_HOUR} notices per hour per steward, all used"),
        ));
    }
    None
}

pub(super) mod digest;
pub(super) mod handover;
pub(super) mod offer;

#[cfg(test)]
mod tests;
