//! Routing a message to a session or topic, and the budgets that keep the chat quiet.

use super::*;
use crate::policy::{
    DUPLICATE_WINDOW, MAX_ANNOUNCE_PER_TOPIC, MAX_ASKS_PER_HOUR, MAX_PER_HOUR, Policy,
};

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
    /// For a message to a branch: the address it was meant for (`branch:<project>/<branch>`),
    /// stored with the message so that the page need not read it from the text (#228).
    pub(super) meant_for: Option<String>,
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
    /// For a notice to a branch nobody works on: the live sessions of its project that work on
    /// the issue the branch names ([`branch_issue`]).
    pub(super) issue_sessions: Vec<Session>,
    /// For a notice to a branch nobody works on: the live coordinators of its project.
    pub(super) coordinators: Vec<Session>,
    /// The same, when the project has none: the live coordinators of any project (a
    /// coordinator is registered under one project but serves them all).
    pub(super) any_coordinators: Vec<Session>,
    /// For a handle address that has ended: the live sessions of its project, to find the one
    /// that took its place ([`successor`]).
    pub(super) successors: Vec<Session>,
    /// The session of a handle address, or the asker of the ask an answer is for.
    pub(super) session: Option<Session>,
    /// The ask an answer is for.
    pub(super) ask: Option<AskRecord>,
    /// The sender of an answer was given that ask.
    pub(super) shown: bool,
}

/// The role a notice falls back to when nobody on the branch, its issue or among the developers
/// can take it.
const COORDINATOR: &str = "coordinator";

/// The issue a branch names: its last number of up to nine digits, set off by `/`, `-`, `_` or `.`
/// (`fix/handover-live-gate-229` and `feat/229-handover` are both issue 229).
pub(super) fn branch_issue(branch: &str) -> Option<String> {
    branch
        .rsplit(['/', '-', '_', '.'])
        .find(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
        .filter(|n| n.len() <= 9)
        .map(|n| n.trim_start_matches('0').to_string())
        .filter(|n| !n.is_empty())
}

/// An issue as a session registered it (`229`, `#229`), without the mark.
fn issue_number(issue: &str) -> &str {
    issue.trim().trim_start_matches('#').trim_start_matches('0')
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
            if facts.sessions.is_empty() {
                let project_filter = Filter {
                    project: Some(project),
                    ..Filter::default()
                };
                if let Some(issue) = branch_issue(branch) {
                    facts.issue_sessions = live(tx, project_filter, now)?
                        .into_iter()
                        .filter(|s| s.issue.as_deref().map(issue_number) == Some(issue.as_str()))
                        .collect();
                }
                if offered && me.steward {
                    let filter = Filter {
                        role: Some("dev"),
                        ..project_filter
                    };
                    facts.developers = live(tx, filter, now)?;
                }
                let filter = Filter {
                    role: Some(COORDINATOR),
                    ..project_filter
                };
                facts.coordinators = live(tx, filter, now)?;
                let any = Filter {
                    role: Some(COORDINATOR),
                    ..Filter::default()
                };
                facts.any_coordinators = live(tx, any, now)?;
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
        Address::Handle(handle) => {
            facts.session = tx.session(handle)?;
            if let Some(ended) = facts.session.as_ref().filter(|s| s.ended(now)) {
                let filter = Filter {
                    project: Some(&ended.project),
                    ..Filter::default()
                };
                facts.successors = live(tx, filter, now)?;
                if let Some(branch) = ended
                    .branch
                    .as_deref()
                    .filter(|b| crate::dormant::names_work(b))
                {
                    facts.dormant = crate::dormant::claim_on(tx, &ended.project, branch, now)?;
                }
            }
        }
        Address::Answer(id) => {
            facts.ask = tx.ask_record(id)?;
            facts.shown = tx.delivery_handles(id)?.contains(&me.handle);
            if let Some(ask) = &facts.ask {
                facts.session = tx.session(&ask.sender)?;
            }
            if let Some(ended) = facts.session.as_ref().filter(|s| s.ended(now)) {
                let filter = Filter {
                    project: Some(&ended.project),
                    ..Filter::default()
                };
                facts.successors = live(tx, filter, now)?;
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
        meant_for: None,
    };
    let address = address(kind, me, f)?;
    if f.queue && !matches!(address, Address::Handle(_)) {
        return invalid("--queue keeps a message for one session: give its handle to --to");
    }
    match address {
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
            let meant = address.clone();
            let claim = facts.dormant.iter().find(|s| s.handle != me.handle);
            let issue = branch_issue(branch);
            let mut same_issue: Vec<Session> = facts
                .issue_sessions
                .iter()
                .filter(|s| s.handle != me.handle)
                .cloned()
                .collect();
            same_issue.truncate(1);
            let others_of = |sessions: &[Session]| -> Vec<Session> {
                sessions
                    .iter()
                    .filter(|s| s.handle != me.handle)
                    .cloned()
                    .collect()
            };
            // The project's coordinators first, then any live one.
            let mut coordinator = others_of(&facts.coordinators);
            if coordinator.is_empty() {
                coordinator = others_of(&facts.any_coordinators);
            }
            coordinator.sort_by_key(|s| (Reverse(s.last_seen), s.handle.clone()));
            coordinator.truncate(1);
            let route = match there.first() {
                Some(_) => Route {
                    branch_route: Some(BranchRoute::Session),
                    ..to_sessions(address, there)
                },
                None if claim.is_some() => Route {
                    branch_route: Some(BranchRoute::Dormant),
                    ..to_sessions(address, claim.cloned().into_iter().collect())
                },
                None if !same_issue.is_empty() => Route {
                    branch_route: Some(BranchRoute::Issue),
                    note: Some(same_issue_note(
                        &address,
                        issue.as_deref().unwrap_or_default(),
                    )),
                    ..to_sessions(address, same_issue)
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
                        _ if !coordinator.is_empty() => Route {
                            branch_route: Some(BranchRoute::Coordinator),
                            note: Some(format!(
                                "{}; sent to the coordinator",
                                nobody_works_on(&address)
                            )),
                            ..to_sessions(address, coordinator)
                        },
                        // Nobody is live: a steward's notice waits for the next coordinator,
                        // never the owner.
                        _ if f.pull.is_some() => Route {
                            branch_route: Some(BranchRoute::Queued),
                            note: Some(format!(
                                "{}; queued for the coordinator",
                                nobody_works_on(&address)
                            )),
                            ..to_sessions(format!("@{COORDINATOR}"), vec![])
                        },
                        _ => Route {
                            branch_route: Some(BranchRoute::Owner),
                            note: Some(nobody_works_on(&address)),
                            ..to_sessions(OWNER.into(), there)
                        },
                    }
                }
            };
            Ok(Route {
                meant_for: Some(meant),
                ..route
            })
        }
        Address::Role(role) => {
            let mut holders = others();
            if holders.is_empty() {
                // Kept for the next holder, never for the owner.
                return Ok(queued_for_role(me, f, role));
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
            Some(s) if s.steward => Err(SendError::Unavailable(format!(
                "{to} is a steward (a bot that follows pull requests) and takes no messages; nothing was posted"
            ))),
            // Its successor is the live session with its session id, else one of its
            // project on its branch (never another of its role, never the owner).
            Some(s) if s.ended(now) && successor(s, &me.handle, &facts.successors).is_some() => {
                let next =
                    successor(s, &me.handle, &facts.successors).expect("checked in the guard");
                Ok(Route {
                    branch_route: f.queue.then_some(BranchRoute::Kept),
                    note: Some(format!("{to} has ended; forwarded to {}", next.handle)),
                    ..to_sessions(next.handle.clone(), vec![next.clone()])
                })
            }
            // It holds a branch: its host resumes it, as for a message to the branch.
            Some(s)
                if s.ended(now)
                    && !f.queue
                    && facts.dormant.as_ref().is_some_and(|d| d.handle == s.handle) =>
            {
                Ok(Route {
                    branch_route: Some(BranchRoute::Dormant),
                    ..to_sessions(s.handle.clone(), vec![s.clone()])
                })
            }
            Some(s) if s.ended(now) && f.queue => Ok(Route {
                branch_route: Some(BranchRoute::Kept),
                to_handle: Some(s.handle.clone()),
                ..to_sessions(s.handle.clone(), vec![])
            }),
            Some(s) if s.ended(now) => Err(SendError::Unavailable(closed_refusal(
                to,
                &s.project,
                &facts.successors,
                &me.handle,
            ))),
            Some(s) => Ok(Route {
                branch_route: f.queue.then_some(BranchRoute::Kept),
                ..to_sessions(s.handle.clone(), vec![s.clone()])
            }),
        },
        Address::Answer(id) => answer_route(me, id, facts, now),
    }
}

/// The live session that took the place of `ended`: the one with its session id, else one
/// on its branch (the same project is the caller's to ensure); the latest signal first.
/// A default branch names no piece of work and makes nobody a successor.
pub(super) fn successor<'a>(
    ended: &Session,
    sender: &str,
    live: &'a [Session],
) -> Option<&'a Session> {
    let same_id = |s: &Session| ended.session_id.is_some() && s.session_id == ended.session_id;
    let branch = ended
        .branch
        .as_deref()
        .filter(|b| crate::dormant::names_work(b));
    live.iter()
        .filter(|s| s.handle != ended.handle && s.handle != sender && !s.steward)
        .filter(|s| same_id(s) || (branch.is_some() && s.branch.as_deref() == branch))
        .max_by_key(|s| (same_id(s), s.last_seen))
}

/// Why nothing was posted to the closed session `to`, and whom to write to instead.
pub(super) fn closed_refusal(to: &str, project: &str, live: &[Session], sender: &str) -> String {
    let there: Vec<&str> = live
        .iter()
        .filter(|s| !s.steward && s.handle != sender && s.handle != to)
        .map(|s| s.handle.as_str())
        .collect();
    let there = match there.is_empty() {
        true => "none".to_string(),
        false => there.join(", "),
    };
    format!(
        "{to}: the session is closed; nothing was posted. Live sessions of {project}: {there}; or write to @role (anybody of a role). --queue keeps it for later."
    )
}

/// A message nobody can take now: kept for the next session that registers with `role` in the
/// sender's project ([`super::QUEUE_TTL`]).
fn queued_for_role(me: &Session, f: &Fields, role: &str) -> Route {
    Route {
        project: me.project.clone(),
        topic: f.topic.clone(),
        target: format!("@{role}"),
        to_handle: None,
        receivers: vec![],
        answers: None,
        branch_route: Some(BranchRoute::Queued),
        note: None,
        meant_for: None,
    }
}

/// The owner instead of the developers a notice to a branch was offered to (`r`).
pub(super) fn to_owner_instead(r: Route) -> Route {
    let meant_for = r
        .meant_for
        .clone()
        .or_else(|| r.target.starts_with("branch:").then(|| r.target.clone()));
    Route {
        meant_for,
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

/// The line a session of the same issue gets with a notice meant for `address`.
fn same_issue_note(address: &str, issue: &str) -> String {
    format!("Meant for: {address}, where nobody works now; you work on the same issue {issue}")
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

/// An answer goes to the session that asked, in the topic of the ask. One that comes after
/// the deadline is not dropped: it is marked late, the deadline being a hint for the asker.
fn answer_route(me: &Session, id: i64, facts: &RouteFacts, now: i64) -> Result<Route> {
    let Some(ask) = &facts.ask else {
        return Err(SendError::Unavailable(format!("there is no message #{id}")));
    };
    if ask.kind != Kind::Ask {
        return Err(SendError::Unavailable(format!(
            "message #{id} is not an ask"
        )));
    }
    // Whoever was given the ask may answer it: a successor of its addressee among them.
    if ask.to_handle.as_deref() != Some(me.handle.as_str()) && !facts.shown {
        return Err(SendError::Unavailable(
            "that ask was not addressed to you".into(),
        ));
    }
    if ask.answered {
        return Err(SendError::Unavailable(
            "that ask is already answered; one answer, final".into(),
        ));
    }
    // An asker that ended is followed to the session that took its place (#284), if any.
    let ended = || SendError::Unavailable("the asker's session has ended".into());
    let (asker, forwarded) = match facts.session.as_ref() {
        Some(s) if !s.ended(now) => (s, None),
        Some(s) => {
            let next = successor(s, &me.handle, &facts.successors).ok_or_else(ended)?;
            let note = format!("{} has ended; forwarded to {}", s.handle, next.handle);
            (next, Some(note))
        }
        None => return Err(ended()),
    };
    let late = ask
        .reply_by
        .filter(|by| *by < now)
        .map(|by| format!("Late: the deadline was {} UTC", format_hm(by)));
    Ok(Route {
        project: ask.project.clone(),
        topic: ask.topic.clone(),
        target: asker.handle.clone(),
        to_handle: Some(asker.handle.clone()),
        answers: Some(id),
        receivers: vec![asker.clone()],
        branch_route: None,
        note: match (late, forwarded) {
            // The late line stays the last line, as documented.
            (Some(late), Some(fwd)) => Some(format!("{fwd}\n{late}")),
            (late, fwd) => late.or(fwd),
        },
        meant_for: None,
    })
}

/// What the budgets of a message along `r` from `sender` count, at `now`.
pub(super) fn budget_query<'a>(
    sender: &'a str,
    r: &'a Route,
    text: &'a str,
    now: i64,
    duplicate_window: i64,
) -> BudgetQuery<'a> {
    BudgetQuery {
        sender,
        target: &r.target,
        text,
        project: &r.project,
        topic: &r.topic,
        duplicate_since: now - duplicate_window,
        hour_since: now - HOUR,
        day_since: now - DAY,
    }
}

/// The budgets of a sender's project.
#[derive(Clone, Copy, Debug)]
pub(super) struct Budget<'a> {
    pub(super) project: &'a str,
    pub(super) per_hour: i64,
    pub(super) asks_per_hour: i64,
    pub(super) announce_per_topic: i64,
    pub(super) duplicate_window: i64,
}

impl<'a> Budget<'a> {
    pub(super) fn of(policy: &Policy, project: &'a str) -> Budget<'a> {
        Budget {
            project,
            per_hour: policy.get(project, MAX_PER_HOUR),
            asks_per_hour: policy.get(project, MAX_ASKS_PER_HOUR),
            announce_per_topic: policy.get(project, MAX_ANNOUNCE_PER_TOPIC),
            duplicate_window: policy.get(project, DUPLICATE_WINDOW),
        }
    }

    /// `messaging.max_per_hour=60 for project demo`.
    fn named(&self, name: &str, value: i64) -> String {
        format!("{name}={value} for project {}", self.project)
    }
}

/// The first budget or rule the message breaks: a short code for the noise numbers and
/// the reason for the agent, naming the setting. `approvals` is what an approval request
/// counts.
pub(super) fn budget_refusal(
    kind: Kind,
    q: &BudgetQuery<'_>,
    facts: &BudgetFacts,
    approvals: Option<ApprovalCounts>,
    b: &Budget<'_>,
) -> Option<(&'static str, String)> {
    // An answer is a duplicate only as a second answer to one ask, which the routing refuses:
    // two asks may well have the same answer.
    if facts.duplicate && kind != Kind::Answer {
        return Some((
            "duplicate",
            format!(
                "the same text was already sent to the same receiver lately ({} seconds)",
                b.named(DUPLICATE_WINDOW, b.duplicate_window)
            ),
        ));
    }
    // An answer is exempt from the hour and ask limits: refusing one loses it.
    if kind != Kind::Answer && facts.sent_in_hour >= b.per_hour {
        let oldest = facts.oldest_in_hour.unwrap_or(q.hour_since);
        return Some((
            "hour",
            format!(
                "budget: {} messages per hour per session, all used; the next slot opens at {} UTC",
                b.named(MAX_PER_HOUR, b.per_hour),
                format_hm(oldest + HOUR)
            ),
        ));
    }
    if kind == Kind::Ask && facts.asks_in_hour >= b.asks_per_hour {
        return Some((
            "asks",
            format!(
                "budget: {} asks per hour per session, all used; look at the board and the issue before asking",
                b.named(MAX_ASKS_PER_HOUR, b.asks_per_hour)
            ),
        ));
    }
    if kind == Kind::Approve
        && let Some(refusal) = approvals.and_then(super::approvals::approvals_refusal)
    {
        return Some(refusal);
    }
    if kind == Kind::Announce && facts.announced_in_day >= b.announce_per_topic {
        return Some((
            "announce",
            format!(
                "budget: {} announcements per topic: one when you start, one with the result",
                b.named(MAX_ANNOUNCE_PER_TOPIC, b.announce_per_topic)
            ),
        ));
    }
    None
}

#[cfg(test)]
mod dormant_tests;
#[cfg(test)]
mod tests;
