//! Quiet requests: "is everyone done?" before something that cuts off the sessions of a
//! machine. The asker is woken once, when all are ready or at the deadline.

use std::collections::BTreeSet;

use super::*;
use crate::storage::QuietMember;

/// A quiet request as it was made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuietAsked {
    pub id: i64,
    /// The sessions asked. None: everyone is ready already.
    pub asked: Vec<String>,
    pub by_at: i64,
}

fn all_ready(q: &Quiet) -> String {
    format!("Quiet #{} host:{}: all ready.", q.id, q.host)
}

/// Reports every open quiet that is complete or past its deadline to its asker, once.
pub(super) fn settle(tx: &dyn Tx, now: i64, policy: &Policy, pages: &mut Pages) -> StoreResult<()> {
    for q in tx.quiets(0)? {
        if q.reported_at.is_some() {
            continue;
        }
        let mut not_ready = Vec::new();
        for m in tx.quiet_members(q.id)? {
            // A session that ended is done.
            if m.ready || tx.session(&m.handle)?.is_none_or(|s| s.ended(now)) {
                continue;
            }
            let state = match m.busy_until {
                Some(t) => format!("busy until {}", format_hm(t)),
                None => "no answer".to_string(),
            };
            not_ready.push(format!("{} ({state})", who(tx, &m.handle)?));
        }
        let text = if not_ready.is_empty() {
            all_ready(&q)
        } else if now >= q.by_at {
            format!(
                "Quiet #{} host:{}: deadline passed, not ready: {}.",
                q.id,
                q.host,
                not_ready.join(", ")
            )
        } else {
            continue;
        };
        tell_one(tx, &q.asker, &text, true, now, policy, pages)?;
        tx.report_quiet(q.id, now)?;
    }
    Ok(())
}

impl Store {
    /// Asks every live session on `host`, and every holder of a lease on it, to finish within
    /// `secs`.
    pub fn quiet(
        &self,
        agent: &Agent,
        handle: &str,
        host: &str,
        secs: i64,
        why: &str,
        now: i64,
    ) -> Result<QuietAsked, SessionError> {
        let why = clean_why(why)?;
        let policy = self.policy();
        let max = policy.global(policy::QUIET_MAX_BY);
        if !(60..=max).contains(&secs) {
            return Err(SessionError::Invalid(format!(
                "--by: from 1m to {}m",
                max / 60
            )));
        }
        let host = host.strip_prefix(HOST).unwrap_or(host);
        let mut pages = Pages::default();
        let asked = self.atomic_write(|tx| {
            if let Err(e) = caller(tx, agent, handle, now)? {
                return Ok(Err(e));
            }
            if !known_machine(tx, host, self.expected_machines(), now)? {
                return invalid(format!("host:{host}: no such machine"));
            }
            let open = tx.quiets(now)?;
            if let Some(q) = open
                .iter()
                .find(|q| q.host == host && q.reported_at.is_none() && q.asker != handle)
            {
                return invalid(format!(
                    "{} asked for quiet on host:{host} already, until {} UTC",
                    who(tx, &q.asker)?,
                    format_hm(q.by_at)
                ));
            }
            let resource = format!("{HOST}{host}");
            let holders: BTreeSet<String> = of_resource(tx, "", &resource)?
                .into_iter()
                .filter(|l| l.until > now)
                .map(|l| l.holder)
                .collect();
            let members: Vec<Session> = tx
                .live_sessions(Filter::default(), now)?
                .into_iter()
                .filter(|s| {
                    !s.steward
                        && !s.ended(now)
                        && s.handle != handle
                        && (s.machine == host || holders.contains(&s.handle))
                })
                .collect();
            let by_at = now + secs;
            let mut quiet = Quiet {
                id: 0,
                host: host.to_string(),
                asker: handle.to_string(),
                why: why.clone(),
                at: now,
                by_at,
                reported_at: None,
            };
            quiet.id = tx.add_quiet(&quiet)?;
            let asked: Vec<String> = members.iter().map(|s| s.handle.clone()).collect();
            if members.is_empty() {
                // The reply itself says so.
                tx.report_quiet(quiet.id, now)?;
            }
            for handle in &asked {
                tx.put_quiet_member(
                    quiet.id,
                    &QuietMember {
                        handle: handle.clone(),
                        ready: false,
                        busy_until: None,
                    },
                )?;
            }
            let text = format!(
                "Quiet #{id}: {} asks everyone on host:{host} to finish by {} UTC: {why}. Answer `chappe quiet ready {id}`, or `chappe quiet busy {id} --for 30m` if you cannot.",
                who(tx, handle)?,
                format_hm(by_at),
                id = quiet.id,
            );
            tell(tx, &members, &text, true, now, &policy, &mut pages)?;
            Ok(Ok(QuietAsked {
                id: quiet.id,
                asked,
                by_at,
            }))
        });
        self.keep_changed(pages.into_vec());
        asked?
    }

    /// The session answers the quiet `id`, or every one that waits for it: ready
    /// (`busy_secs` is none) or busy for that long. Returns their numbers.
    pub fn quiet_answer(
        &self,
        agent: &Agent,
        handle: &str,
        id: Option<i64>,
        busy_secs: Option<i64>,
        now: i64,
    ) -> Result<Vec<i64>, SessionError> {
        let policy = self.policy();
        let max = policy.global(policy::QUIET_MAX_BY);
        if busy_secs.is_some_and(|s| !(60..=max).contains(&s)) {
            return Err(SessionError::Invalid(format!(
                "--for: from 1m to {}m",
                max / 60
            )));
        }
        let mut pages = Pages::default();
        let answered = self.atomic_write(|tx| {
            if let Err(e) = caller(tx, agent, handle, now)? {
                return Ok(Err(e));
            }
            let mut answered = Vec::new();
            for q in tx.quiets(0)? {
                if q.reported_at.is_some() || id.is_some_and(|id| id != q.id) {
                    continue;
                }
                if tx.quiet_members(q.id)?.iter().any(|m| m.handle == handle) {
                    tx.put_quiet_member(
                        q.id,
                        &QuietMember {
                            handle: handle.to_string(),
                            ready: busy_secs.is_none(),
                            busy_until: busy_secs.map(|s| now + s),
                        },
                    )?;
                    answered.push(q.id);
                }
            }
            if answered.is_empty() {
                return invalid("no quiet request waits for your answer");
            }
            settle(tx, now, &policy, &mut pages)?;
            Ok(Ok(answered))
        });
        self.keep_changed(pages.into_vec());
        answered?
    }

    /// The one line a session that starts on `machine` gets after a quiet there: who asked
    /// and why. The bus does not see a restart, only the request before it.
    pub fn restart_note(
        &self,
        machine: &str,
        handle: &str,
        now: i64,
    ) -> StoreResult<Option<String>> {
        let tell_after = self.policy().global(policy::QUIET_TELL_AFTER);
        self.atomic(|tx| {
            let quiets = tx.quiets(now - tell_after)?;
            let Some(q) = quiets
                .iter()
                .rfind(|q| q.host == machine && q.asker != handle)
            else {
                return Ok(None);
            };
            Ok(Some(format!(
                "host:{machine}: {} asked everyone to be quiet until {} UTC ({}). If the machine was restarted, that is why.",
                who(tx, &q.asker)?,
                format_hm(q.by_at),
                q.why
            )))
        })
    }
}
