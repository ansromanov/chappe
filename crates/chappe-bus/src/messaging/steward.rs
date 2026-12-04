//! The steward's notices: a bot that follows pull requests tells the author's
//! session when its pull request needs it. Instead of the ordinary budgets it gets
//! one notice per (pull request, head commit, reason), and a ceiling per hour.

use super::*;

/// Notices of one steward bot in an hour, whatever the keys.
pub const MAX_STEWARD_PER_HOUR: i64 = 60;

/// Why a steward writes: a closed list, like the kinds.
pub const REASONS: [(&str, &str); 4] = [
    ("checks-red", "a check is red"),
    ("main-red", "the default branch went red after the merge"),
    ("review-threads", "review threads are unresolved"),
    ("not-merging", "green but not merging"),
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

/// `--pull`, `--head` and `--reason`, all three or none, checked for shape.
pub(super) fn clean_pull(o: &Outgoing) -> Result<Option<PullKey>> {
    let pull = field("pull", &o.pull, 200)?;
    let head = field("head", &o.head, 64)?;
    let reason = field("reason", &o.reason, 32)?;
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
    // One pull request, one key: owner and repo in lowercase (forges compare them so),
    // the number without leading zeros.
    let canonical = pull.split_once('#').and_then(|(repo, number)| {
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
    });
    let Some(pull) = canonical else {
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

/// A steward sends only notices about pull requests, each to one session; nobody
/// else names a pull request.
pub(super) fn check_sender(
    kind: Kind,
    me: &Session,
    key: Option<&PullKey>,
    to: Option<&str>,
) -> Result<()> {
    match (me.steward, kind, key) {
        (true, Kind::Notice, Some(_))
            if to.is_some_and(|t| t.starts_with('@') || t.starts_with("project:")) =>
        {
            invalid(
                "a steward's notice goes to one session: the author's handle, not a role or a project",
            )
        }
        (true, Kind::Notice, Some(_)) | (false, _, None) => Ok(()),
        (true, Kind::Notice, None) => {
            invalid("a steward's notice needs --pull, --head and --reason")
        }
        (true, _, _) => invalid("a steward sends only notices about pull requests"),
        (false, _, Some(_)) => {
            invalid("--pull, --head and --reason are for the notices of a steward only")
        }
    }
}

fn bot(me: &Session) -> String {
    me.agent()
}

/// The steward's budget, instead of the ordinary ones.
pub(super) fn check_budget(
    conn: &Connection,
    me: &Session,
    key: &PullKey,
    now: i64,
) -> rusqlite::Result<Option<(&'static str, String)>> {
    let agent = bot(me);
    let sent_at: Option<i64> = conn
        .query_row(
            "SELECT at FROM steward_notices WHERE agent = ?1 AND pull = ?2 AND head = ?3 AND reason = ?4",
            params![agent, key.pull, key.head, key.reason],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(at) = sent_at {
        return Ok(Some((
            "steward-repeat",
            format!(
                "budget: one notice per pull request, head commit and reason; {} was told at {} UTC",
                key.line(),
                format_hm(at)
            ),
        )));
    }
    let lately = count(
        conn,
        "SELECT COUNT(*) FROM steward_notices WHERE agent = ?1 AND at > ?2",
        &[&agent, &(now - HOUR)],
    )?;
    if lately >= MAX_STEWARD_PER_HOUR {
        return Ok(Some((
            "steward-hour",
            format!("budget: {MAX_STEWARD_PER_HOUR} notices per hour per steward, all used"),
        )));
    }
    Ok(None)
}

/// Uses up the key.
pub(super) fn record(
    conn: &Connection,
    me: &Session,
    key: &PullKey,
    message_id: i64,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO steward_notices (agent, pull, head, reason, message_id, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![bot(me), key.pull, key.head, key.reason, message_id, now],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
