//! Agreements between sessions (#307): leases on shared resources, decided by the bus, with a
//! queue; quiet requests ("is everyone done?"); watched pull requests. What a session asked to
//! be told goes to it as a notice of the service in the `events` topic of its project, and
//! wakes it when it is idle.

use std::collections::BTreeSet;

use crate::forge::EVENTS;
use crate::message::{CHAPPE, Kind, format_hm, looks_like_secret};
use crate::policy::{self, Policy};
use crate::registry::{Filter, Session, SessionError, owned_in};
use crate::storage::{BusLease, LeaseWait, Mode, NewRecord, Quiet, Tx};
use crate::store::{Agent, Result as StoreResult, Store};
use crate::wakes::decide_wake_in;

mod decide;
use decide::{Decision, decide};
mod quiet;
pub use quiet::QuietAsked;
mod watch;
pub use watch::Watched;
pub(crate) use watch::on_forge_in;

/// The prefix of a resource that is a machine.
const HOST: &str = "host:";
/// Records nobody needs are forgotten after this long.
const KEEP_SECS: i64 = 30 * 86_400;

/// A request for a lease.
#[derive(Clone, Copy, Debug)]
pub struct LeaseRequest<'a> {
    pub resource: &'a str,
    pub mode: Mode,
    /// How long to hold it.
    pub secs: i64,
    /// How long to queue for it when it is busy; `None` does not queue.
    pub wait_secs: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lent {
    Granted { until: i64 },
    Refused { why: String },
    Queued { why: String },
}

/// Pages that changed: `msg:<project>/events`, `board`.
#[derive(Default)]
pub(crate) struct Pages(BTreeSet<String>);

impl Pages {
    fn events(&mut self, project: &str) {
        self.0.insert(format!("msg:{project}/{EVENTS}"));
    }

    pub(crate) fn into_vec(self) -> Vec<String> {
        self.0.into_iter().collect()
    }
}

/// `Name (handle)`, or the handle alone.
fn who(tx: &dyn Tx, handle: &str) -> StoreResult<String> {
    Ok(match tx.session(handle)?.and_then(|s| s.name) {
        Some(name) => format!("{name} ({handle})"),
        None => handle.to_string(),
    })
}

fn record<'a>(project: &'a str, text: &'a str, wakes: bool, now: i64) -> NewRecord<'a> {
    NewRecord {
        wakes,
        ..NewRecord::plain(project, EVENTS, CHAPPE, Kind::Notice, text, now)
    }
}

/// A line on the project page that goes to nobody. A machine belongs to every project.
fn note(tx: &dyn Tx, scope: &str, text: &str, now: i64, pages: &mut Pages) -> StoreResult<()> {
    let project = if scope.is_empty() { "all" } else { scope };
    tx.ensure_project(project)?;
    tx.add_message(&record(project, text, false, now))?;
    pages.events(project);
    Ok(())
}

/// Tells the sessions `to` that have not ended. `urgent`: they asked for it (or must answer),
/// so it wakes them when idle and is not held back.
fn tell(
    tx: &dyn Tx,
    to: &[Session],
    text: &str,
    urgent: bool,
    now: i64,
    policy: &Policy,
    pages: &mut Pages,
) -> StoreResult<()> {
    let live: Vec<&Session> = to.iter().filter(|s| !s.ended(now)).collect();
    let projects: BTreeSet<&str> = live.iter().map(|s| s.project.as_str()).collect();
    for project in projects {
        tx.ensure_project(project)?;
        let max = policy.get(project, policy::MAX_TEXT_CHARS) as usize;
        let cut: String = text.chars().take(max).collect();
        let id = tx.add_message(&record(project, &cut, urgent, now))?;
        let handles: Vec<String> = live
            .iter()
            .filter(|s| s.project == project)
            .map(|s| s.handle.clone())
            .collect();
        tx.queue_message(id, &handles)?;
        pages.events(project);
    }
    if urgent {
        for receiver in live {
            decide_wake_in(tx, receiver, now, false, true, policy)?;
        }
    }
    Ok(())
}

fn tell_one(
    tx: &dyn Tx,
    handle: &str,
    text: &str,
    urgent: bool,
    now: i64,
    policy: &Policy,
    pages: &mut Pages,
) -> StoreResult<()> {
    match tx.session(handle)? {
        Some(s) => tell(tx, &[s], text, urgent, now, policy, pages),
        None => Ok(()),
    }
}

/// Tells the session `handle` something that concerns a message it sent, waking it if idle.
pub(crate) fn notify_in(
    tx: &dyn Tx,
    handle: &str,
    text: &str,
    now: i64,
    policy: &Policy,
) -> StoreResult<()> {
    tell_one(tx, handle, text, true, now, policy, &mut Pages::default())
}

/// The session making a request: its own, and not ended. It counts as a signal of it.
fn caller(
    tx: &dyn Tx,
    agent: &Agent,
    handle: &str,
    now: i64,
) -> StoreResult<Result<Session, SessionError>> {
    let me = match owned_in(tx, agent, handle)? {
        Ok(me) => me,
        Err(e) => return Ok(Err(e)),
    };
    if me.closed(now) {
        return Ok(Err(SessionError::Gone));
    }
    tx.touch(handle, now)?;
    Ok(Ok(me))
}

fn invalid<T>(why: impl Into<String>) -> StoreResult<Result<T, SessionError>> {
    Ok(Err(SessionError::Invalid(why.into())))
}

/// Whether the service knows the machine: it has a token, is expected, or has a session.
fn known_machine(tx: &dyn Tx, machine: &str, expected: &[String], now: i64) -> StoreResult<bool> {
    Ok(expected.iter().any(|m| m == machine)
        || tx.stored_tokens()?.iter().any(|t| t.machine == machine)
        || tx
            .live_sessions(Filter::default(), now)?
            .iter()
            .any(|s| s.machine == machine))
}

/// The scope of `resource` for a session of `project`: empty for a machine, else the project,
/// which must declare the name.
fn scope_of(
    tx: &dyn Tx,
    resource: &str,
    project: &str,
    policy: &Policy,
    expected: &[String],
    now: i64,
) -> StoreResult<Result<String, SessionError>> {
    if let Some(machine) = resource.strip_prefix(HOST) {
        return match known_machine(tx, machine, expected, now)? {
            true => Ok(Ok(String::new())),
            false => invalid(format!("{resource}: no such machine")),
        };
    }
    let declared = policy.resources(project);
    if declared.iter().any(|r| r == resource) {
        return Ok(Ok(project.to_string()));
    }
    let known = match declared.is_empty() {
        true => "none is declared".to_string(),
        false => declared.join(", "),
    };
    invalid(format!(
        "no resource \"{resource}\" in project {project} ({known}; a machine is host:<name>). The owner declares them in the policy file."
    ))
}

/// The quiet that keeps the resource from new exclusive leases.
fn quiet_on(tx: &dyn Tx, scope: &str, resource: &str, now: i64) -> StoreResult<Option<Quiet>> {
    let Some(machine) = resource.strip_prefix(HOST).filter(|_| scope.is_empty()) else {
        return Ok(None);
    };
    Ok(tx.quiets(now)?.into_iter().find(|q| q.host == machine))
}

fn of_resource(tx: &dyn Tx, scope: &str, resource: &str) -> StoreResult<Vec<BusLease>> {
    let mut leases = tx.bus_leases()?;
    leases.retain(|l| l.scope == scope && l.resource == resource);
    Ok(leases)
}

fn mode_word(mode: Mode) -> &'static str {
    match mode {
        Mode::Use => "in use by",
        Mode::Exclusive => "held exclusively by",
    }
}

fn why_not(tx: &dyn Tx, resource: &str, decision: &Decision) -> StoreResult<String> {
    Ok(match decision {
        Decision::Grant => String::new(),
        Decision::Held(l) => format!(
            "{resource} is {} {} until {} UTC",
            mode_word(l.mode),
            who(tx, &l.holder)?,
            format_hm(l.until)
        ),
        Decision::Behind(handle) => {
            format!("{} waits for {resource} already", who(tx, handle)?)
        }
        Decision::Quiet(q) => format!(
            "{} asked for quiet on {resource} until {} UTC ({})",
            who(tx, &q.asker)?,
            format_hm(q.by_at),
            q.why
        ),
    })
}

fn grant(tx: &dyn Tx, lease: &BusLease, now: i64, pages: &mut Pages) -> StoreResult<()> {
    tx.put_lease(lease)?;
    tx.drop_wait(&lease.scope, &lease.resource, &lease.holder)?;
    let text = format!(
        "{} is {} {} until {} UTC.",
        lease.resource,
        mode_word(lease.mode),
        who(tx, &lease.holder)?,
        format_hm(lease.until)
    );
    note(tx, &lease.scope, &text, now, pages)
}

/// Ends the leases that ran out or whose holder ended, then gives each resource to who has
/// waited longest, as far as it goes.
fn settle_leases(tx: &dyn Tx, now: i64, policy: &Policy, pages: &mut Pages) -> StoreResult<()> {
    let ended = |handle: &str| -> StoreResult<bool> {
        Ok(tx.session(handle)?.is_none_or(|s| s.ended(now)))
    };
    for l in tx.bus_leases()? {
        let gone = ended(&l.holder)?;
        if gone || l.until <= now {
            tx.drop_lease(&l.scope, &l.resource, &l.holder)?;
            let why = if gone {
                "its holder ended"
            } else {
                "it expired"
            };
            let text = format!(
                "{} released: {} held it, {why}.",
                l.resource,
                who(tx, &l.holder)?
            );
            note(tx, &l.scope, &text, now, pages)?;
        }
    }
    let mut blocked = BTreeSet::new();
    for w in tx.lease_waits()? {
        if ended(&w.holder)? {
            tx.drop_wait(&w.scope, &w.resource, &w.holder)?;
            continue;
        }
        if w.give_up <= now {
            tx.drop_wait(&w.scope, &w.resource, &w.holder)?;
            let text = format!(
                "You did not get {}: the time to wait for it ran out.",
                w.resource
            );
            tell_one(tx, &w.holder, &text, true, now, policy, pages)?;
            continue;
        }
        let key = (w.scope.clone(), w.resource.clone());
        let leases = of_resource(tx, &w.scope, &w.resource)?;
        // A holder changes its lease past the queue, as in `decide`.
        if blocked.contains(&key) && !leases.iter().any(|l| l.holder == w.holder) {
            continue;
        }
        let quiet = quiet_on(tx, &w.scope, &w.resource, now)?;
        if decide(&w.holder, w.mode, now, &leases, &[], quiet.as_ref()) != Decision::Grant {
            blocked.insert(key);
            continue;
        }
        let lease = BusLease {
            scope: w.scope,
            resource: w.resource,
            holder: w.holder,
            mode: w.mode,
            since: now,
            until: now + w.secs,
        };
        grant(tx, &lease, now, pages)?;
        let text = format!(
            "{} is yours ({}) until {} UTC. Release it when done: `chappe lease release {}`.",
            lease.resource,
            lease.mode.as_str(),
            format_hm(lease.until),
            lease.resource
        );
        tell_one(tx, &lease.holder, &text, true, now, policy, pages)?;
    }
    Ok(())
}

/// A short text of the caller: one line, no secrets.
fn clean_why(why: &str) -> Result<String, SessionError> {
    let why = why.trim();
    if why.is_empty() || why.chars().count() > 200 || why.chars().any(char::is_control) {
        return Err(SessionError::Invalid(
            "why: one line of 1 to 200 characters".into(),
        ));
    }
    if looks_like_secret(why) {
        return Err(SessionError::Invalid(
            "why: looks like a secret and is not stored".into(),
        ));
    }
    Ok(why.to_string())
}

impl Store {
    /// Takes, changes or queues for a lease. Exactly one of two requests for the same
    /// exclusive lease wins: it is one write transaction.
    pub fn lease(
        &self,
        agent: &Agent,
        handle: &str,
        request: LeaseRequest<'_>,
        now: i64,
    ) -> Result<Lent, SessionError> {
        let policy = self.policy();
        let max = policy.global(policy::LEASE_MAX_FOR);
        let max_wait = policy.global(policy::LEASE_MAX_WAIT);
        if !(60..=max).contains(&request.secs) {
            return Err(SessionError::Invalid(format!(
                "--for: from 1m to {}m",
                max / 60
            )));
        }
        if request
            .wait_secs
            .is_some_and(|w| !(60..=max_wait).contains(&w))
        {
            return Err(SessionError::Invalid(format!(
                "--wait: from 1m to {}m",
                max_wait / 60
            )));
        }
        let mut pages = Pages::default();
        let lent = self.atomic_write(|tx| {
            let me = match caller(tx, agent, handle, now)? {
                Ok(me) => me,
                Err(e) => return Ok(Err(e)),
            };
            let resource = request.resource;
            let expected = self.expected_machines();
            let scope = match scope_of(tx, resource, &me.project, &policy, expected, now)? {
                Ok(scope) => scope,
                Err(e) => return Ok(Err(e)),
            };
            settle_leases(tx, now, &policy, &mut pages)?;
            let leases = of_resource(tx, &scope, resource)?;
            let mut waits = tx.lease_waits()?;
            waits.retain(|w| w.scope == scope && w.resource == resource);
            let mine = waits.iter().position(|w| w.holder == handle);
            let ahead = &waits[..mine.unwrap_or(waits.len())];
            let quiet = quiet_on(tx, &scope, resource, now)?;
            let decision = decide(handle, request.mode, now, &leases, ahead, quiet.as_ref());
            if decision == Decision::Grant {
                let lease = BusLease {
                    scope,
                    resource: resource.to_string(),
                    holder: handle.to_string(),
                    mode: request.mode,
                    since: now,
                    until: now + request.secs,
                };
                grant(tx, &lease, now, &mut pages)?;
                return Ok(Ok(Lent::Granted { until: lease.until }));
            }
            let why = why_not(tx, resource, &decision)?;
            let Some(wait) = request.wait_secs else {
                return Ok(Ok(Lent::Refused { why }));
            };
            tx.put_wait(&LeaseWait {
                scope,
                resource: resource.to_string(),
                holder: handle.to_string(),
                mode: request.mode,
                secs: request.secs,
                since: now,
                give_up: now + wait,
            })?;
            if mine.is_none() {
                let text = format!(
                    "{} waits for {resource}: release it when done (`chappe lease release {resource}`).",
                    who(tx, handle)?
                );
                for l in &leases {
                    tell_one(tx, &l.holder, &text, false, now, &policy, &mut pages)?;
                }
            }
            Ok(Ok(Lent::Queued { why }))
        });
        self.keep_changed(pages.into_vec());
        lent?
    }

    /// Gives up the session's lease on `resource`, and its place in the queue for it. Says
    /// whether it held one.
    pub fn release(
        &self,
        agent: &Agent,
        handle: &str,
        resource: &str,
        now: i64,
    ) -> Result<bool, SessionError> {
        let policy = self.policy();
        let mut pages = Pages::default();
        let held = self.atomic_write(|tx| {
            let me = match caller(tx, agent, handle, now)? {
                Ok(me) => me,
                Err(e) => return Ok(Err(e)),
            };
            let scope = match resource.starts_with(HOST) {
                true => String::new(),
                false => me.project.clone(),
            };
            settle_leases(tx, now, &policy, &mut pages)?;
            tx.drop_wait(&scope, resource, handle)?;
            let held = tx.drop_lease(&scope, resource, handle)?;
            if held {
                let text = format!("{resource} released by {}.", who(tx, handle)?);
                note(tx, &scope, &text, now, &mut pages)?;
            }
            settle_leases(tx, now, &policy, &mut pages)?;
            Ok(Ok(held))
        });
        self.keep_changed(pages.into_vec());
        held?
    }

    /// The owner releases the lease of `holder` on `resource` of `scope`; says whether
    /// there was one.
    pub fn owner_release(
        &self,
        scope: &str,
        resource: &str,
        holder: &str,
        now: i64,
    ) -> StoreResult<bool> {
        let policy = self.policy();
        let mut pages = Pages::default();
        let held = self.atomic_write(|tx| {
            tx.drop_wait(scope, resource, holder)?;
            let held = tx.drop_lease(scope, resource, holder)?;
            if held {
                let text = format!("{resource} released by the owner.");
                note(tx, scope, &text, now, &mut pages)?;
            }
            settle_leases(tx, now, &policy, &mut pages)?;
            Ok(held)
        });
        self.keep_changed(pages.into_vec());
        held
    }

    /// The leases in force: of `project` and of the machines, or all.
    pub fn bus_leases_of(&self, project: Option<&str>, now: i64) -> StoreResult<Vec<BusLease>> {
        self.atomic(|tx| {
            let mut out = Vec::new();
            for l in tx.bus_leases()? {
                let shown = project.is_none_or(|p| l.scope.is_empty() || l.scope == p);
                if shown && l.until > now && tx.session(&l.holder)?.is_some_and(|s| !s.ended(now)) {
                    out.push(l);
                }
            }
            Ok(out)
        })
    }

    /// Who waits for a resource: of `project` and of the machines, or all.
    pub fn lease_queue(&self, project: Option<&str>, now: i64) -> StoreResult<Vec<LeaseWait>> {
        self.atomic(|tx| {
            let mut waits = tx.lease_waits()?;
            waits.retain(|w| {
                w.give_up > now && project.is_none_or(|p| w.scope.is_empty() || w.scope == p)
            });
            Ok(waits)
        })
    }

    /// What time alone changes: leases that ran out, queued requests, quiets past their
    /// deadline and old records. The service runs it every few seconds. Returns the pages to
    /// refresh.
    pub fn sweep_coordination(&self, now: i64) -> StoreResult<Vec<String>> {
        let policy = self.policy();
        let mut changed = self.atomic_write(|tx| {
            let mut pages = Pages::default();
            settle_leases(tx, now, &policy, &mut pages)?;
            quiet::settle(tx, now, &policy, &mut pages)?;
            tx.purge_coord(now - KEEP_SECS)?;
            Ok(pages.into_vec())
        })?;
        changed.extend(self.take_changed());
        changed.sort();
        changed.dedup();
        Ok(changed)
    }
}

#[cfg(test)]
mod tests;
