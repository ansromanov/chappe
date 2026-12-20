//! Routing a message to a session or topic, and the budgets that keep the chat quiet.

use super::*;

/// Where a message goes and who gets it.
pub(super) struct Route {
    pub(super) project: String,
    pub(super) topic: String,
    pub(super) target: String,
    pub(super) to_handle: Option<String>,
    pub(super) answers: Option<i64>,
    pub(super) receivers: Vec<Session>,
    /// For a message to a branch: who got it.
    pub(super) branch_route: Option<BranchRoute>,
    /// A line the service adds to the text (where a message to a branch was meant to go).
    pub(super) note: Option<String>,
}

pub(super) fn receiver_of(s: &Session, now: i64) -> Receiver {
    Receiver {
        handle: s.handle.clone(),
        agent: s.agent(),
        roles: s.roles.clone(),
        issue: s.issue.clone(),
        active: s.state(now) == State::Active,
        wake: None,
    }
}

/// Where a message goes, read from its fields alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Address<'a> {
    /// An announcement: every session.
    All,
    /// The owner: a message to the owner, an approval request.
    Owner,
    /// `branch:<project>/<branch>`.
    Branch { project: &'a str, branch: &'a str },
    /// A steward's hand-over: the owner, whoever works on the branch it may be meant for.
    HandOver(Option<(&'a str, &'a str)>),
    /// `@role`, in the sender's project.
    Role(&'a str),
    /// `project:<name>`.
    Project(&'a str),
    /// A session handle.
    Handle(&'a str),
    /// The sender of ask `id`.
    Answer(i64),
}

/// The address of a message of `kind` from `me`; the refusals that need nothing stored.
pub(super) fn address<'a>(kind: Kind, me: &Session, f: &'a Fields) -> Result<Address<'a>> {
    match kind {
        Kind::Announce => Ok(Address::All),
        Kind::Owner | Kind::Approve => Ok(Address::Owner),
        Kind::Answer => Ok(Address::Answer(f.ask.unwrap_or_default())),
        Kind::Ask | Kind::Notice => {
            let to = f.to.as_deref().unwrap_or_default();
            if f.pull
                .as_ref()
                .is_some_and(|k| k.reason == super::steward::digest::DIGEST)
            {
                return super::steward::digest::address(to);
            }
            if let Some(key) = &f.pull
                && let Some(address) = super::steward::handover::address(key.reason, to)?
            {
                return Ok(address);
            }
            if let Some(place) = to.strip_prefix("branch:") {
                if kind != Kind::Notice {
                    return invalid("--to branch:... is for a notice only");
                }
                let (project, branch) = branch_address(place)?;
                return Ok(Address::Branch { project, branch });
            }
            if let Some(role) = to.strip_prefix('@') {
                let valid = role.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                    && role
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
                if !valid {
                    return invalid(
                        "--to: @role (lowercase letters, digits, '-') or a session handle",
                    );
                }
                if role == crate::registry::STEWARD {
                    return Err(SendError::Unavailable(
                        "@steward: stewards are bots that follow pull requests and take no messages; nothing was posted".into(),
                    ));
                }
                return Ok(Address::Role(role));
            }
            if let Some(project) = to.strip_prefix("project:") {
                return Ok(Address::Project(project));
            }
            if to == me.handle {
                return invalid("a message to yourself is not sent");
            }
            Ok(Address::Handle(to))
        }
    }
}

/// `<project>/<branch>` of `branch:<project>/<branch>`.
pub(super) fn branch_address(place: &str) -> Result<(&str, &str)> {
    let bad = || {
        SendError::Invalid(
            "--to branch:<project>/<branch>: a project (lowercase letters, digits, '-') and a branch, for example branch:demo/feat/login".into(),
        )
    };
    // Control characters were refused with the field already.
    let (project, branch) = place.split_once('/').ok_or_else(bad)?;
    if !crate::registry::valid_project(project)
        || branch.trim().is_empty()
        || branch.chars().count() > 100
    {
        return Err(bad());
    }
    Ok((project, branch))
}

/// The project whose topic the message goes to, when it has to exist before anything else
/// is looked at; an answer goes to the topic of its ask.
fn topic_project(kind: Kind, me: &Session) -> Option<&str> {
    match kind {
        Kind::Announce => Some("all"),
        Kind::Owner | Kind::Approve | Kind::Ask | Kind::Notice => Some(&me.project),
        Kind::Answer => None,
    }
}

/// What routing a message needs to know, read for its address.
#[derive(Clone, Debug, Default)]
pub(super) struct RouteFacts {
    /// The topic the message goes to exists (always, for an answer).
    pub(super) topic_exists: bool,
    /// The project of a branch address exists.
    pub(super) project_exists: bool,
    /// The live sessions the address picks from (all, a role, a project, a branch):
    /// active first, then by latest signal.
    pub(super) sessions: Vec<Session>,
    /// For a message to a branch nobody works on: the session that held it and ended less
    /// than a day ago ([`crate::dormant`]).
    pub(super) dormant: Option<Session>,
    /// For a steward's notice to a branch nobody works on that may be offered to developers
    /// ([`super::steward::offer::offered_to_developers`]): the live developers of its project.
    pub(super) developers: Vec<Session>,
    /// The session of a handle address, or the asker of the ask an answer is for.
    pub(super) session: Option<Session>,
    /// The ask an answer is for.
    pub(super) ask: Option<AskRecord>,
}

/// Live sessions matching `filter`, active first, then by latest signal.
fn live(tx: &dyn Tx, filter: Filter<'_>, now: i64) -> crate::store::Result<Vec<Session>> {
    let mut sessions = tx.live_sessions(filter, now)?;
    crate::registry::sort_sessions(&mut sessions, now);
    Ok(sessions)
}

/// Reads what [`decide_route`] needs for a message of `kind` from `me`.
pub(super) fn route_facts(
    tx: &dyn Tx,
    kind: Kind,
    me: &Session,
    f: &Fields,
    now: i64,
) -> crate::store::Result<RouteFacts> {
    let mut facts = RouteFacts {
        topic_exists: match topic_project(kind, me) {
            Some(project) => tx.topic_exists(project, &f.topic)?,
            None => true,
        },
        ..RouteFacts::default()
    };
    let Ok(address) = address(kind, me, f) else {
        return Ok(facts);
    };
    if !facts.topic_exists {
        return Ok(facts);
    }
    match address {
        Address::All => facts.sessions = live(tx, Filter::default(), now)?,
        Address::Owner | Address::HandOver(None) => {}
        Address::HandOver(Some((project, _))) => {
            facts.project_exists = tx.project_exists(project)?
        }
        Address::Branch { project, branch } => {
            facts.project_exists = tx.project_exists(project)?;
            let filter = Filter {
                project: Some(project),
                branch: Some(branch),
                ..Filter::default()
            };
            facts.sessions = live(tx, filter, now)?;
            let offered = f
                .pull
                .as_ref()
                .is_some_and(|k| super::steward::offer::offered_to_developers(k.reason));
            facts.dormant = crate::dormant::claim_on(tx, project, branch, now)?;
            if offered && me.steward && facts.sessions.is_empty() {
                let filter = Filter {
                    project: Some(project),
                    role: Some("dev"),
                    ..Filter::default()
                };
                facts.developers = live(tx, filter, now)?;
            }
        }
        Address::Role(role) => {
            let filter = Filter {
                project: Some(&me.project),
                role: Some(role),
                ..Filter::default()
            };
            facts.sessions = live(tx, filter, now)?;
        }
        Address::Project(project) => {
            let filter = Filter {
                project: Some(project),
                ..Filter::default()
            };
            facts.sessions = live(tx, filter, now)?;
        }
        Address::Handle(handle) => facts.session = tx.session(handle)?,
        Address::Answer(id) => {
            facts.ask = tx.ask_record(id)?;
            if let Some(ask) = &facts.ask {
                facts.session = tx.session(&ask.sender)?;
            }
        }
    }
    Ok(facts)
}

/// Where a message of `kind` from `me` goes and who gets it, or why it goes nowhere.
/// Stewards are left out of `facts.sessions` by the filter: a bot is not offered as a
/// receiver.
pub(super) fn decide_route(
    kind: Kind,
    me: &Session,
    f: &Fields,
    facts: &RouteFacts,
    now: i64,
) -> Result<Route> {
    if let Some(project) = topic_project(kind, me)
        && !facts.topic_exists
    {
        return invalid(format!(
            "no topic {} in {project}: make it with `chappe topic create`, or use general",
            f.topic
        ));
    }
    let others = || -> Vec<Session> {
        let mut there = facts.sessions.clone();
        there.retain(|s| s.handle != me.handle);
        there
    };
    let to_sessions = |target: String, receivers: Vec<Session>| Route {
        project: me.project.clone(),
        topic: f.topic.clone(),
        target,
        to_handle: (receivers.len() == 1).then(|| receivers[0].handle.clone()),
        answers: None,
        receivers,
        branch_route: None,
        note: None,
    };
    match address(kind, me, f)? {
        Address::All => Ok(Route {
            project: "all".into(),
            target: "all".into(),
            to_handle: None,
            ..to_sessions(String::new(), others())
        }),
        Address::Owner => Ok(to_sessions(OWNER.into(), vec![])),
        Address::HandOver(meant) => {
            if let Some((project, _)) = meant {
                no_project(project, facts)?;
            }
            Ok(Route {
                branch_route: Some(BranchRoute::Owner),
                note: meant.map(|(p, b)| super::steward::handover::meant_for(p, b)),
                ..to_sessions(OWNER.into(), vec![])
            })
        }
        Address::Branch { project, branch } => {
            no_project(project, facts)?;
            let mut there = others();
            // "The session on the branch": a working one before an idle one, the latest signal first.
            there.truncate(1);
            let address = format!("branch:{project}/{branch}");
            let claim = facts.dormant.iter().find(|s| s.handle != me.handle);
            Ok(match there.first() {
                Some(_) => Route {
                    branch_route: Some(BranchRoute::Session),
                    ..to_sessions(address, there)
                },
                None if claim.is_some() => Route {
                    branch_route: Some(BranchRoute::Dormant),
                    ..to_sessions(address, claim.cloned().into_iter().collect())
                },
                None => {
                    use super::steward::offer;
                    let developers = match &f.pull {
                        Some(key) if offer::offered_to_developers(key.reason) => {
                            offer::pick_developers(&facts.developers, &me.handle, now)
                        }
                        _ => vec![],
                    };
                    match (&f.pull, developers.is_empty()) {
                        (Some(key), false) => Route {
                            branch_route: Some(BranchRoute::Developers),
                            note: Some(offer::developers_note(key, project, &address)),
                            ..to_sessions(address, developers)
                        },
                        _ => Route {
                            branch_route: Some(BranchRoute::Owner),
                            note: Some(nobody_works_on(&address)),
                            ..to_sessions(OWNER.into(), there)
                        },
                    }
                }
            })
        }
        Address::Role(role) => {
            let mut holders = others();
            if holders.is_empty() {
                return Err(SendError::Unavailable(format!(
                    "nobody is working on @{role} in {}; nothing was posted",
                    me.project
                )));
            }
            if kind == Kind::Ask {
                // Two sessions hold the role: the one with the latest signal gets the ask.
                holders.sort_by_key(|s| (Reverse(s.last_seen), s.handle.clone()));
                holders.truncate(1);
            }
            Ok(to_sessions(format!("@{role}"), holders))
        }
        Address::Project(project) => {
            // Something only the people of another project know: one session of it,
            // a working one before an idle one, the latest signal first.
            let mut there = others();
            if there.is_empty() {
                return Err(SendError::Unavailable(format!(
                    "nobody is working in the project {project}; nothing was posted"
                )));
            }
            if kind == Kind::Ask {
                there.truncate(1);
            }
            Ok(to_sessions(format!("project:{project}"), there))
        }
        Address::Handle(to) => match &facts.session {
            None => Err(SendError::Unavailable(format!("there is no session {to}"))),
            Some(s) if s.ended(now) => Err(SendError::Unavailable(format!(
                "{to} has ended; nothing was posted"
            ))),
            Some(s) if s.steward => Err(SendError::Unavailable(format!(
                "{to} is a steward (a bot that follows pull requests) and takes no messages; nothing was posted"
            ))),
            Some(s) => Ok(to_sessions(s.handle.clone(), vec![s.clone()])),
        },
        Address::Answer(id) => answer_route(me, id, facts, now),
    }
}

/// The owner instead of the developers a notice to a branch was offered to (`r`).
pub(super) fn to_owner_instead(r: Route) -> Route {
    Route {
        note: Some(nobody_works_on(&r.target)),
        target: OWNER.into(),
        to_handle: None,
        receivers: vec![],
        branch_route: Some(BranchRoute::Owner),
        ..r
    }
}

/// The line the owner gets with a notice meant for `address` (`branch:<project>/<branch>`).
pub(super) fn nobody_works_on(address: &str) -> String {
    format!("Meant for: {address}, where nobody works now")
}

/// A project of a branch address that does not exist is refused, so that a typo does not
/// reach the owner.
fn no_project(project: &str, facts: &RouteFacts) -> Result<()> {
    if facts.project_exists {
        return Ok(());
    }
    Err(SendError::Unavailable(format!(
        "there is no project {project}; nothing was posted"
    )))
}

/// An answer goes to the session that asked, in the topic of the ask.
fn answer_route(me: &Session, id: i64, facts: &RouteFacts, now: i64) -> Result<Route> {
    let Some(ask) = &facts.ask else {
        return Err(SendError::Unavailable(format!("there is no message #{id}")));
    };
    if ask.kind != Kind::Ask {
        return Err(SendError::Unavailable(format!(
            "message #{id} is not an ask"
        )));
    }
    if ask.to_handle.as_deref() != Some(me.handle.as_str()) {
        return Err(SendError::Unavailable(
            "that ask was not addressed to you".into(),
        ));
    }
    if ask.answered {
        return Err(SendError::Unavailable(
            "that ask is already answered; one answer, final".into(),
        ));
    }
    if let Some(by) = ask.reply_by.filter(|by| *by < now) {
        return Err(SendError::Unavailable(format!(
            "the asker stopped waiting at {} UTC",
            format_hm(by)
        )));
    }
    let Some(asker) = facts.session.as_ref().filter(|s| !s.ended(now)) else {
        return Err(SendError::Unavailable(
            "the asker's session has ended".into(),
        ));
    };
    Ok(Route {
        project: ask.project.clone(),
        topic: ask.topic.clone(),
        target: ask.sender.clone(),
        to_handle: Some(asker.handle.clone()),
        answers: Some(id),
        receivers: vec![asker.clone()],
        branch_route: None,
        note: None,
    })
}

/// What the budgets of a message along `r` from `sender` count, at `now`.
pub(super) fn budget_query<'a>(
    kind: Kind,
    sender: &'a str,
    r: &'a Route,
    text: &'a str,
    now: i64,
) -> BudgetQuery<'a> {
    BudgetQuery {
        sender,
        target: &r.target,
        text,
        project: &r.project,
        topic: &r.topic,
        peer: r
            .to_handle
            .as_deref()
            .filter(|_| matches!(kind, Kind::Ask | Kind::Answer | Kind::Notice)),
        duplicate_since: now - DUPLICATE_WINDOW,
        hour_since: now - HOUR,
        day_since: now - DAY,
    }
}

/// The first budget or rule the message breaks: a short code for the noise numbers and
/// the reason for the agent. `approvals` is what an approval request counts.
pub(super) fn budget_refusal(
    kind: Kind,
    q: &BudgetQuery<'_>,
    facts: &BudgetFacts,
    approvals: Option<ApprovalCounts>,
) -> Option<(&'static str, String)> {
    if facts.duplicate {
        return Some((
            "duplicate",
            "the same text was already sent to the same receiver in the last 30 minutes".into(),
        ));
    }
    if facts.sent_in_hour >= MAX_PER_HOUR {
        let oldest = facts.oldest_in_hour.unwrap_or(q.hour_since);
        return Some((
            "hour",
            format!(
                "budget: {MAX_PER_HOUR} messages per hour per session, all used; the next slot opens at {} UTC",
                format_hm(oldest + HOUR)
            ),
        ));
    }
    if kind == Kind::Ask && facts.asks_in_hour >= MAX_ASKS_PER_HOUR {
        return Some((
            "asks",
            format!(
                "budget: {MAX_ASKS_PER_HOUR} asks per hour per session, all used; look at the board and the issue before asking"
            ),
        ));
    }
    if kind == Kind::Approve
        && let Some(refusal) = approvals.and_then(super::approvals::approvals_refusal)
    {
        return Some(refusal);
    }
    if kind == Kind::Announce && facts.announced_in_day >= MAX_ANNOUNCE_PER_TOPIC {
        return Some((
            "announce",
            format!(
                "budget: {MAX_ANNOUNCE_PER_TOPIC} announcements per topic: one when you start, one with the result"
            ),
        ));
    }
    if let Some(peer) = q.peer
        && facts.pair >= MAX_PAIR
    {
        return Some((
            "pair",
            format!(
                "budget: {MAX_PAIR} messages between you and {peer} in this topic without the owner; use `chappe owner` if you are stuck"
            ),
        ));
    }
    let run = facts.agent_run;
    // A message to the owner is how a stuck topic asks for the pause to be lifted, and an answer
    // is bounded by its ask.
    if run >= MAX_AGENT_RUN && !matches!(kind, Kind::Owner | Kind::Approve | Kind::Answer) {
        return Some((
            "paused",
            format!(
                "this topic is paused: {run} messages of agents in a row without the owner; \
                 `chappe owner` asks for a decision, and the owner's next message lifts the pause"
            ),
        ));
    }
    None
}

#[cfg(test)]
mod dormant_tests;
#[cfg(test)]
mod tests;
