//! A steward's notice that nobody would read: its branch has no session. For a red check, a
//! pull request that does not merge, unresolved review threads or a missing review marker, the notice is offered to
//! the project's developers instead of going to the owner at once. The first of them to run
//! `chappe take` owns it; nobody in [`DEADLINE_SECS`], or a taker that went silent, and the
//! owner gets it after all, once.

use std::cmp::Reverse;

use serde::Deserialize;

use super::super::*;
use super::{PullKey, canonical_pull};
use crate::storage::{Offer, PullTake};

/// At most this many developers are offered one notice.
pub const MAX_DEVS: usize = 5;
/// Nobody took an offered notice in this long: the owner gets it.
pub const DEADLINE_SECS: i64 = 15 * 60;
/// The session that took a notice is silent this long: the claim has expired, the owner gets it.
pub const CLAIM_SILENT_SECS: i64 = 2 * HOUR;

/// The role a notice is offered to.
const DEVELOPER: &str = "dev";

/// Whether a steward's notice with `reason`, to a branch nobody works on, is offered to the
/// project's developers. Not `main-red` (it has its own address, `@dev`) and not a hand-over
/// (always the owner's).
pub(in crate::messaging) fn offered_to_developers(reason: &str) -> bool {
    matches!(
        reason,
        "checks-red" | "not-merging" | "review-threads" | "awaiting-review"
    )
}

/// The developers a notice from `sender` is offered to, of the live `sessions` of the
/// project: role `dev`, not a steward, not gone and whose process the host did not find
/// missing (an idle session that is alive counts); the most recently heard first, at most
/// [`MAX_DEVS`].
pub(in crate::messaging) fn pick_developers(
    sessions: &[Session],
    sender: &str,
    now: i64,
) -> Vec<Session> {
    let mut picked: Vec<Session> = sessions
        .iter()
        .filter(|s| {
            s.handle != sender
                && !s.steward
                && s.state(now) != State::Gone
                && s.process_gone_at.is_none()
                && s.roles.iter().any(|r| r == DEVELOPER)
        })
        .cloned()
        .collect();
    picked
        .sort_by(|a, b| (Reverse(a.last_seen), &a.handle).cmp(&(Reverse(b.last_seen), &b.handle)));
    picked.truncate(MAX_DEVS);
    picked
}

/// The lines the developers get with an offered notice: why them, what to do, how to take it.
pub(in crate::messaging) fn developers_note(key: &PullKey, project: &str, address: &str) -> String {
    let todo = match key.reason {
        "not-merging" => "merge the default branch into the branch and see why it does not merge",
        "review-threads" => "answer the review threads and resolve them",
        "awaiting-review" => {
            "run /code-review on the head, fix the findings, post the review marker naming the full head"
        }
        _ => "fix the red check named above",
    };
    format!(
        "Offered to the developers of {project}: nobody works on {address}\nTo do: {todo}\nFirst to run `chappe take --pull {}` owns it; untaken in 15 minutes, it goes to the owner",
        key.pull
    )
}

/// Why an offered notice goes to the owner after all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FallbackReason {
    /// Nobody took it within [`DEADLINE_SECS`].
    NobodyTook,
    /// The session that took it ended or is silent for over [`CLAIM_SILENT_SECS`].
    TakerSilent,
}

impl FallbackReason {
    /// The line the owner's copy ends with.
    pub fn line(self) -> &'static str {
        match self {
            FallbackReason::NobodyTook => "Nobody took it",
            FallbackReason::TakerSilent => "The session that took it went silent",
        }
    }
}

/// What becomes of an offered notice now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fallback {
    /// Not yet: its deadline is ahead, or the session that took it is alive.
    Wait,
    /// The owner gets it now.
    FallbackToOwner(FallbackReason),
    /// Nothing more: the owner got it already, or it is not an offer. However late the check
    /// comes, an unclaimed offer or one whose taker is gone still reaches the owner, once.
    Done,
}

/// What becomes of `offer`, given who took it (`take`) and that session as stored (`taker`).
pub fn decide_fallback(
    offer: &Offer,
    take: Option<&PullTake>,
    taker: Option<&Session>,
    now: i64,
) -> Fallback {
    if offer.fell_back_at.is_some() || !offered_to_developers(&offer.reason) {
        return Fallback::Done;
    }
    let Some(take) = take else {
        return match now - offer.at >= DEADLINE_SECS {
            true => Fallback::FallbackToOwner(FallbackReason::NobodyTook),
            false => Fallback::Wait,
        };
    };
    let alive = taker.is_some_and(|s| {
        s.handle == take.handle
            && s.state(now) != State::Gone
            && now - s.last_seen <= CLAIM_SILENT_SECS
    });
    match alive {
        true => Fallback::Wait,
        false => Fallback::FallbackToOwner(FallbackReason::TakerSilent),
    }
}

/// Gives the owner the offered notices whose time has come ([`decide_fallback`]), each once.
/// Returns the topic of each message posted, as `msg:<project>/<topic>`, for the owner's page.
pub(crate) fn sweep_offers_in(tx: &dyn Tx, now: i64) -> crate::store::Result<Vec<String>> {
    let mut posted = Vec::new();
    for offer in tx.open_offers()? {
        let taker = match &offer.take {
            Some(t) => tx.session(&t.handle)?,
            None => None,
        };
        let Fallback::FallbackToOwner(why) =
            decide_fallback(&offer, offer.take.as_ref(), taker.as_ref(), now)
        else {
            continue;
        };
        // The mark is the guard: a second sweep, or one running at the same time, posts nothing.
        let taker = match why {
            FallbackReason::NobodyTook => None,
            FallbackReason::TakerSilent => offer.take.as_ref().map(|t| t.handle.as_str()),
        };
        if !tx.mark_fell_back(offer.message_id, taker, now)? {
            continue;
        }
        // The owner has it now: no developer gets it any more, and no wake delivers it.
        tx.withdraw_offer(offer.message_id, None)?;
        let text = format!("{}\n{}", offer.text, why.line());
        tx.add_message(&NewRecord {
            target: Some(OWNER),
            from_project: Some(&offer.project),
            route: Some(crate::messaging::BranchRoute::Owner.as_str()),
            meant_for: offer.meant_for.as_deref(),
            ..NewRecord::plain(
                &offer.project,
                &offer.topic,
                &offer.sender,
                Kind::Notice,
                &text,
                now,
            )
        })?;
        let event = PullEvent::Returned {
            notice: offer.message_id,
            why,
        };
        let told = follow_up_in(tx, &offer.pull, &event, now)?;
        let topic = format!("msg:{}/{}", offer.project, offer.topic);
        for topic in std::iter::once(topic).chain(told) {
            if !posted.contains(&topic) {
                posted.push(topic);
            }
        }
    }
    Ok(posted)
}

/// `POST /v1/pulls/take`: a session takes a notice offered to it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakeRequest {
    pub handle: String,
    /// `owner/repo#N`.
    pub pull: String,
    /// Which notice, when several about the pull request were offered to the session.
    pub head: Option<String>,
    pub reason: Option<String>,
}

/// A notice the session holds now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Taken {
    /// The message that carried it.
    pub id: i64,
    pub pull: String,
    pub head: String,
    pub reason: String,
    pub project: String,
    pub topic: String,
    /// Topics that got a message of the service on the way, for the owner's page.
    pub swept: Vec<String>,
}

#[derive(Debug)]
pub enum TakeError {
    /// The request is wrong; the text says how.
    Invalid(String),
    /// No such notice was offered to anyone.
    NotFound(String),
    /// It was offered, but not to this session.
    NotYours(String),
    /// Somebody else took it, or the owner got it.
    Taken(String),
    Session(SessionError),
    Store(StoreError),
}

impl fmt::Display for TakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TakeError::Invalid(s)
            | TakeError::NotFound(s)
            | TakeError::NotYours(s)
            | TakeError::Taken(s) => f.write_str(s),
            TakeError::Session(e) => write!(f, "{e}"),
            TakeError::Store(e) => write!(f, "{e}"),
        }
    }
}

impl From<SessionError> for TakeError {
    fn from(e: SessionError) -> Self {
        TakeError::Session(e)
    }
}

/// The one offer of `offers` (each with whether it was queued for the caller `me`) that
/// `me` may take, given the optional `head` and `reason`; or why there is none.
pub fn choose_offer(
    offers: Vec<(Offer, bool)>,
    me: &str,
    pull: &str,
    head: Option<&str>,
    reason: Option<&str>,
) -> std::result::Result<Offer, TakeError> {
    let matching: Vec<(Offer, bool)> = offers
        .into_iter()
        .filter(|(o, _)| head.is_none_or(|h| o.head == h) && reason.is_none_or(|r| o.reason == r))
        .collect();
    if matching.is_empty() {
        return Err(TakeError::NotFound(format!(
            "no notice about {pull} was offered to developers"
        )));
    }
    let mut mine: Vec<Offer> = matching
        .into_iter()
        .filter_map(|(o, queued)| queued.then_some(o))
        .collect();
    if mine.is_empty() {
        return Err(TakeError::NotYours(format!(
            "the notice about {pull} was not offered to you"
        )));
    }
    let open = |o: &Offer| o.fell_back_at.is_none() && o.take.is_none();
    let open_count = mine.iter().filter(|o| open(o)).count();
    if open_count > 1 {
        let which: Vec<String> = mine
            .iter()
            .filter(|o| open(o))
            .map(|o| format!("--head {} --reason {}", o.head, o.reason))
            .collect();
        return Err(TakeError::Invalid(format!(
            "several notices about {pull} were offered to you; say which: {}",
            which.join("; ")
        )));
    }
    // The open one; else the latest, to say what became of it.
    let pick = match mine.iter().position(open) {
        Some(i) => mine.swap_remove(i),
        None => mine.pop().expect("not empty"),
    };
    match (&pick.take, pick.fell_back_at) {
        (Some(t), _) if t.handle == me => Ok(pick),
        (Some(t), _) => Err(TakeError::Taken(format!("taken by {}", t.handle))),
        (None, Some(at)) => Err(TakeError::Taken(format!(
            "nobody took it in time: it went to the owner at {} UTC",
            format_hm(at)
        ))),
        (None, None) => Ok(pick),
    }
}

/// Takes a notice in `tx`: read, decide ([`choose_offer`]), then one conditional update of
/// the offer's row that the first caller wins, against another take or the owner's fallback.
fn take_in(
    tx: &dyn Tx,
    agent: &Agent,
    req: &TakeRequest,
    now: i64,
) -> crate::store::Result<std::result::Result<Taken, TakeError>> {
    let me = match owned_in(tx, agent, &req.handle)? {
        Ok(me) => me,
        Err(e) => return Ok(Err(e.into())),
    };
    if me.closed(now) {
        return Ok(Err(SessionError::Gone.into()));
    }
    let Some(pull) = canonical_pull(req.pull.trim()) else {
        return Ok(Err(TakeError::Invalid(
            "pull: owner/repo#number, for example acme/app#7".into(),
        )));
    };
    let head = req.head.as_deref().map(|h| h.trim().to_ascii_lowercase());
    // A take after the deadline finds the notice with the owner already.
    let swept = sweep_offers_in(tx, now)?;
    let offers = tx.offers_of(&pull, &me.handle)?;
    let offer = match choose_offer(
        offers,
        &me.handle,
        &pull,
        head.as_deref(),
        req.reason.as_deref(),
    ) {
        Ok(o) => o,
        Err(e) => return Ok(Err(e)),
    };
    let mine = offer.take.as_ref().is_some_and(|t| t.handle == me.handle);
    if !mine && !tx.take_offer(offer.message_id, &me.handle, now)? {
        // Somebody else's take or the owner's fallback came first: say which, as read now.
        let now_read = tx.offers_of(&pull, &me.handle)?;
        let lost = now_read
            .into_iter()
            .filter(|(o, _)| o.message_id == offer.message_id);
        let why = match choose_offer(lost.collect(), &me.handle, &pull, None, None) {
            Err(e) => e,
            Ok(_) => TakeError::Taken("taken by another session".into()),
        };
        return Ok(Err(why));
    }
    // The others no longer get it at their next checkpoint.
    tx.withdraw_offer(offer.message_id, Some(&me.handle))?;
    tx.touch(&me.handle, now)?;
    let mut swept = swept;
    if !mine {
        let event = PullEvent::Taken {
            notice: offer.message_id,
            by: session_label(&me),
        };
        swept.extend(follow_up_in(tx, &offer.pull, &event, now)?);
    }
    Ok(Ok(Taken {
        id: offer.message_id,
        pull: offer.pull,
        head: offer.head,
        reason: offer.reason,
        project: offer.project,
        topic: offer.topic,
        swept,
    }))
}

impl Store {
    /// A session takes a notice that was offered to it: the first wins.
    pub fn take_pull(
        &self,
        agent: &Agent,
        req: &TakeRequest,
        now: i64,
    ) -> std::result::Result<Taken, TakeError> {
        self.atomic(|tx| take_in(tx, agent, req, now))
            .map_err(TakeError::Store)?
    }

    /// Gives the owner the offered notices whose time has come. Returns the topics that got a
    /// message, as `msg:<project>/<topic>`.
    pub fn sweep_offers(&self, now: i64) -> crate::store::Result<Vec<String>> {
        self.atomic(|tx| sweep_offers_in(tx, now))
    }
}

#[cfg(test)]
mod tests;
