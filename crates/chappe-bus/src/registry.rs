//! The registry of agent sessions: who works on what, and whether they are
//! still there.
//!
//! A session registers when it starts work and leaves when it ends. Its state
//! is never stored: it follows from the time of the last signal, so there is
//! nothing to expire and no background task. `agent` and `host` come from the
//! token, never from the client, so a session cannot claim another machine.

use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hasher};

use serde::Deserialize;

use crate::message::looks_like_secret;
use crate::policy::globals;
use crate::storage::Tx;
use crate::store::{Agent, Result as StoreResult, Store, StoreError};

/// A signal this recent makes a session `active`.
pub const ACTIVE_WINDOW_SECS: i64 = 10 * 60;
/// Without a signal for this long a session is `gone` (the default of `sessions.gone_after`).
pub const GONE_AFTER_SECS: i64 = 24 * 60 * 60;
/// A session silent for this long whose process is gone (the host daemon says so) has
/// ended (the default of `sessions.process_gone_after`).
pub const PROCESS_GONE_AFTER_SECS: i64 = 30;
/// An ephemeral session (a headless run: `claude -p`, `codex exec`, a CI job) silent for this
/// long is `gone` by default: it is not picked for role or project messages. Its next signal
/// brings it back. `sessions.ephemeral_ttl` changes it.
pub const DEFAULT_EPHEMERAL_TTL_SECS: i64 = 30 * 60;

/// How long an ephemeral session lives after its last signal.
pub fn ephemeral_ttl() -> i64 {
    crate::policy::globals::ephemeral_ttl()
}

/// Records of finished sessions are deleted after this long.
const KEEP_GONE_SECS: i64 = 7 * 24 * 60 * 60;

const MAX_ROLES: usize = 8;
/// The role of a bot that follows pull requests; see [`Session::steward`].
pub const STEWARD: &str = "steward";
/// Characters in a session name.
pub const MAX_NAME: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Active,
    Idle,
    Gone,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Active => "active",
            State::Idle => "idle",
            State::Gone => "gone",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            State::Active => crate::i18n::t("active", "работает"),
            State::Idle => crate::i18n::t("idle", "свободна"),
            State::Gone => crate::i18n::t("ended", "завершена"),
        }
    }
}

/// The state of a session at `now`.
pub fn state(last_seen: i64, left_at: Option<i64>, now: i64) -> State {
    let age = now - last_seen;
    if left_at.is_some() || age >= globals::gone_after() {
        State::Gone
    } else if age < ACTIVE_WINDOW_SECS {
        State::Active
    } else {
        State::Idle
    }
}

/// Whether the session has ended for good: it left, or was silent for a day. Such a
/// session cannot send, read or be written to; a session that is only `gone` because
/// its process disappeared can (its next signal brings it back).
pub fn ended(last_seen: i64, left_at: Option<i64>, now: i64) -> bool {
    left_at.is_some() || now - last_seen >= globals::gone_after()
}

/// What a session tells about itself when it registers.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewSession {
    pub roles: Vec<String>,
    pub project: String,
    pub issue: Option<String>,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub session_id: Option<String>,
    pub transcript: Option<String>,
    /// The name the tool shows for the session, as the owner knows it.
    pub name: Option<String>,
    /// The name was given by hand (`chappe register --name`): the title the tool shows for the
    /// session does not replace it later.
    #[serde(default)]
    pub name_by_hand: bool,
    /// The roles were set by hand and hook registration does not replace them later.
    #[serde(default)]
    pub roles_by_hand: bool,
    /// The project was set by hand and hook registration does not replace it later.
    #[serde(default)]
    pub project_by_hand: bool,
    /// A short-lived run (`chappe register --ephemeral`, or a headless run the hooks detect):
    /// it never leaves, so it is `gone` [`ephemeral_ttl`] after its last signal.
    #[serde(default)]
    pub ephemeral: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub handle: String,
    pub machine: String,
    pub tool: String,
    pub roles: Vec<String>,
    pub project: String,
    pub issue: Option<String>,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub session_id: Option<String>,
    pub transcript: Option<String>,
    pub name: Option<String>,
    pub registered_at: i64,
    pub last_seen: i64,
    pub left_at: Option<i64>,
    /// When the host daemon last found no process for the session.
    pub process_gone_at: Option<i64>,
    /// A steward: a bot that follows pull requests, registered with the role
    /// `steward` by a tool listed in `CHAPPE_STEWARD_TOOLS`. It does not expire while
    /// its token is valid, is never woken, and receives no messages of agents.
    pub steward: bool,
    /// What the session did last, as its hook reported it.
    pub activity: Option<crate::activity::Activity>,
    /// A short-lived run that never leaves: `gone` [`ephemeral_ttl`] after its last signal.
    pub ephemeral: bool,
    /// When the host daemon last saw a live process of it (#329).
    pub alive_at: Option<i64>,
}

impl Session {
    /// `gone` also for a session silent for two hours whose process the host daemon
    /// did not find.
    pub fn state(&self, now: i64) -> State {
        if self.steward {
            return match (self.left_at, now - self.last_seen < ACTIVE_WINDOW_SECS) {
                (Some(_), _) => State::Gone,
                (None, true) => State::Active,
                (None, false) => State::Idle,
            };
        }
        if self.process_gone(now) {
            return State::Gone;
        }
        if self.ephemeral && now - self.heard() >= ephemeral_ttl() {
            return State::Gone;
        }
        // A silent session with a live process is idle, not gone.
        match state(self.last_seen, self.left_at, now) {
            State::Gone if !ended(self.heard(), self.left_at, now) => State::Idle,
            state => state,
        }
    }

    /// The last sign of life: its own signal, or the host seeing its process.
    fn heard(&self) -> i64 {
        self.last_seen.max(self.alive_at.unwrap_or(0))
    }

    /// The host daemon found no process for it, and it was silent long enough.
    fn process_gone(&self, now: i64) -> bool {
        !self.steward
            && self.process_gone_at.is_some()
            && now - self.last_seen >= globals::process_gone_after()
    }

    /// Ended, as others see it: it left, was silent for a day, or its process is gone. It
    /// gets no messages (they wait for its successor) until it registers or signals again.
    pub fn ended(&self, now: i64) -> bool {
        self.closed(now) || self.process_gone(now)
    }

    /// Ended for its own requests too ([`ended`]). A session that only lost its process
    /// signals again and is back.
    pub fn closed(&self, now: i64) -> bool {
        if self.steward {
            return self.left_at.is_some();
        }
        ended(self.heard(), self.left_at, now)
    }

    /// `claude@host-a`.
    pub fn agent(&self) -> String {
        format!("{}@{}", self.tool, self.machine)
    }
}

#[derive(Debug)]
pub enum SessionError {
    /// The request is wrong; the text says how, for the agent to read.
    Invalid(String),
    NotFound,
    /// The session belongs to another machine or tool.
    Forbidden,
    /// The caller may not do this; the text says why.
    NotAllowed(String),
    /// The session has left or expired; register again.
    Gone,
    Store(StoreError),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionError::Invalid(why) | SessionError::NotAllowed(why) => f.write_str(why),
            SessionError::NotFound => f.write_str("no such session"),
            SessionError::Forbidden => {
                f.write_str("the session belongs to another machine or tool")
            }
            SessionError::Gone => f.write_str("the session has ended; register again"),
            SessionError::Store(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<StoreError> for SessionError {
    fn from(e: StoreError) -> Self {
        SessionError::Store(e)
    }
}

pub type Result<T> = std::result::Result<T, SessionError>;

fn invalid<T>(why: impl Into<String>) -> Result<T> {
    Err(SessionError::Invalid(why.into()))
}

fn valid_name(s: &str, first: fn(char) -> bool, max: usize) -> bool {
    s.chars().next().is_some_and(first)
        && s.len() <= max
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn valid_role(s: &str) -> bool {
    valid_name(s, |c| c.is_ascii_lowercase(), 24)
}

/// Why a project name is refused.
const BAD_PROJECT: &str = "project: lowercase letters, digits and '-', up to 32 characters";

pub(crate) fn valid_project(s: &str) -> bool {
    valid_name(s, |c| c.is_ascii_lowercase() || c.is_ascii_digit(), 32)
}

/// A single-line optional text: trimmed, empty means absent, no control
/// characters, no secrets, at most `max` characters.
fn clean_field(name: &str, value: Option<String>, max: usize) -> Result<Option<String>> {
    let Some(value) = value else { return Ok(None) };
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().any(char::is_control) {
        return invalid(format!("{name}: control characters are not allowed"));
    }
    if looks_like_secret(value) {
        return invalid(format!("{name}: looks like a secret and is not stored"));
    }
    if value.chars().count() > max {
        return invalid(format!("{name}: longer than {max} characters"));
    }
    Ok(Some(value.to_string()))
}

impl NewSession {
    /// Checks and normalises the fields.
    pub fn clean(self) -> Result<NewSession> {
        let mut roles: Vec<String> = Vec::new();
        for role in self.roles {
            let role = role.trim().to_string();
            if !valid_role(&role) {
                return invalid(format!(
                    "role {role:?}: lowercase letters, digits and '-', starting with a letter, up to 24 characters"
                ));
            }
            if !roles.contains(&role) {
                roles.push(role);
            }
        }
        if roles.is_empty() {
            return invalid("at least one role is required (browser, audio, kernel, ...)");
        }
        if roles.iter().any(|r| r == STEWARD) && roles.len() > 1 {
            return invalid("the role steward is held alone, without other roles");
        }
        if roles.len() > MAX_ROLES {
            return invalid(format!("at most {MAX_ROLES} roles"));
        }
        let project = self.project.trim().to_string();
        if !valid_project(&project) {
            return invalid(BAD_PROJECT);
        }
        Ok(NewSession {
            roles,
            project,
            issue: clean_field("issue", self.issue, 40)?,
            branch: clean_field("branch", self.branch, 100)?,
            worktree: clean_field("worktree", self.worktree, 200)?,
            session_id: clean_field("session_id", self.session_id, 100)?,
            transcript: clean_field("transcript", self.transcript, 300)?,
            name: clean_field("name", self.name, MAX_NAME)?,
            name_by_hand: self.name_by_hand,
            roles_by_hand: self.roles_by_hand,
            project_by_hand: self.project_by_hand,
            ephemeral: self.ephemeral,
        })
    }
}

/// Why `session_id` cannot be resumed by `tool`, if it cannot: Claude Code and Codex resume a
/// session by its UUID only, so a name given by hand would fail every wake.
pub fn unresumable_id(tool: &str, session_id: Option<&str>) -> Option<String> {
    let id = session_id.map(str::trim).filter(|id| !id.is_empty())?;
    let variable = match tool {
        "claude" => "CLAUDE_CODE_SESSION_ID",
        "codex" => "CODEX_THREAD_ID",
        _ => return None,
    };
    let uuid = id.len() == 36
        && id.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        });
    (!uuid).then(|| {
        format!(
            "session_id: {tool} cannot resume it; pass the id of the tool itself (a UUID, ${variable}) or leave --session-id out"
        )
    })
}

/// Four random hex digits; collisions are handled by the caller.
fn short_id(extra: usize) -> String {
    let n = RandomState::new().build_hasher().finish();
    format!(
        "{:0width$x}",
        n & ((1u64 << (16 + 4 * extra)) - 1),
        width = 4 + extra
    )
}

/// Which sessions `who` lists.
#[derive(Clone, Copy, Debug, Default)]
pub struct Filter<'a> {
    pub project: Option<&'a str>,
    pub role: Option<&'a str>,
    /// The branch the session registered on or moved to, matched exactly.
    pub branch: Option<&'a str>,
    /// Stewards are bots, not receivers: they are left out unless asked for, so a new
    /// path that picks receivers cannot queue messages for one by accident.
    pub include_stewards: bool,
}

/// The first handle `role-<id>` that is not `taken`, with `id(extra)` giving `4 + extra`
/// hex digits; `extra` grows to four while handles collide.
fn choose_handle<E>(
    role: &str,
    mut id: impl FnMut(usize) -> String,
    mut taken: impl FnMut(&str) -> std::result::Result<bool, E>,
) -> std::result::Result<String, E> {
    let mut extra = 0;
    loop {
        let candidate = format!("{role}-{}", id(extra));
        if !taken(&candidate)? {
            return Ok(candidate);
        }
        extra = (extra + 1).min(4);
    }
}

/// Whether `roles` register a steward: only a tool listed in `CHAPPE_STEWARD_TOOLS`
/// (`listed`) may.
fn steward_role(roles: &[String], tool: &str, listed: bool) -> Result<bool> {
    let steward = roles.iter().any(|r| r == STEWARD);
    if steward && !listed {
        return Err(SessionError::NotAllowed(format!(
            "the role steward is only for the tools listed in CHAPPE_STEWARD_TOOLS; {tool} is not"
        )));
    }
    Ok(steward)
}

/// The session, if it exists and belongs to `agent`.
fn check_owner(session: Option<Session>, agent: &Agent) -> Result<Session> {
    let session = session.ok_or(SessionError::NotFound)?;
    if session.machine != agent.machine || session.tool != agent.tool {
        return Err(SessionError::Forbidden);
    }
    Ok(session)
}

/// Active first, then by latest signal, then by handle.
pub(crate) fn sort_sessions(sessions: &mut [Session], now: i64) {
    sessions.sort_by(|a, b| {
        (
            a.state(now) as u8,
            std::cmp::Reverse(a.last_seen),
            &a.handle,
        )
            .cmp(&(
                b.state(now) as u8,
                std::cmp::Reverse(b.last_seen),
                &b.handle,
            ))
    });
}

/// Whether registering the steward `keep` of `agent` ends `s`: another live steward of the
/// same machine and tool.
fn replaces(s: &Session, agent: &Agent, keep: &str) -> bool {
    s.steward
        && s.left_at.is_none()
        && s.machine == agent.machine
        && s.tool == agent.tool
        && s.handle != keep
}

/// The log line of a session end.
fn end_line(s: &Session, reason: &str) -> String {
    format!(
        "chappe-bus: session ended: handle={} reason={reason} machine={} tool={} project={}",
        s.handle, s.machine, s.tool, s.project
    )
}

/// The session in `tx`, if it belongs to `agent`.
pub(crate) fn owned_in(tx: &dyn Tx, agent: &Agent, handle: &str) -> StoreResult<Result<Session>> {
    Ok(check_owner(tx.session(handle)?, agent))
}

/// What was sent with `--queue` to a closed session of this branch goes to the session that
/// takes its place.
fn adopt_kept(tx: &dyn Tx, handle: &str, new: &NewSession, now: i64) -> crate::store::Result<()> {
    let Some(branch) = new
        .branch
        .as_deref()
        .filter(|b| crate::dormant::names_work(b))
    else {
        return Ok(());
    };
    let since = now - globals::queue_ttl() - globals::gone_after();
    for old in tx.branch_sessions(&new.project, branch, since)? {
        if old.handle == handle || !old.ended(now) {
            continue;
        }
        let kept: Vec<i64> = tx
            .queued(&old.handle)?
            .iter()
            .filter(|m| m.kept)
            .map(|m| m.id)
            .collect();
        for id in &kept {
            tx.queue_message(*id, &[handle.to_string()])?;
        }
        tx.drop_queued(&old.handle, &kept)?;
    }
    Ok(())
}

impl Store {
    /// Runs `f` in one transaction. A refusal (an `Err` inside the `Ok`) is decided before
    /// anything is written, so committing it changes nothing. Keep it so: a closure that
    /// writes and then refuses would commit the write.
    pub(crate) fn atomically<R>(
        &self,
        f: impl FnOnce(&mut dyn Tx) -> StoreResult<Result<R>>,
    ) -> Result<R> {
        self.atomic(f)?
    }

    /// Registers a session for `agent`. A session that registers again with a
    /// `session_id` it already registered under (a tool firing its start hook
    /// twice) gets its record back, updated, not a second one.
    pub fn register(&self, agent: &Agent, new: NewSession, now: i64) -> Result<Session> {
        let new = new.clean()?;
        let steward = steward_role(&new.roles, &agent.tool, self.is_steward_tool(&agent.tool))?;
        let mut replaced = Vec::new();
        let session = self.atomic(|tx| {
            tx.purge_sessions(now - KEEP_GONE_SECS, now - globals::gone_after())?;
            tx.ensure_project(&new.project)?;
            let existing = tx.find_registered(agent, &new, now - KEEP_GONE_SECS)?;
            let handle = match existing {
                Some(handle) => {
                    tx.update_registered(&handle, &new, steward, now)?;
                    handle
                }
                None => {
                    let handle = choose_handle(&new.roles[0], short_id, |h| {
                        Ok::<_, StoreError>(tx.session(h)?.is_some())
                    })?;
                    tx.insert_session(&handle, agent, &new, steward, now)?;
                    handle
                }
            };
            if steward {
                replaced = tx
                    .live_sessions(
                        Filter {
                            include_stewards: true,
                            ..Filter::default()
                        },
                        now,
                    )?
                    .into_iter()
                    .filter(|s| replaces(s, agent, &handle))
                    .collect();
                tx.end_other_stewards(agent, &handle, now)?;
            }
            // What waited for a role this session holds (a steward's notice nobody was live
            // to take) is queued for it now.
            // A coordinator serves every project; any other role holds in its own.
            for role in &new.roles {
                let project = (role != "coordinator").then_some(new.project.as_str());
                tx.queue_role_messages(&handle, project, role, now)?;
            }
            adopt_kept(tx, &handle, &new, now)?;
            tx.session(&handle)
        })?;
        for ended in &replaced {
            self.session_ended(ended, "steward_replace");
        }
        session.ok_or(SessionError::NotFound)
    }

    /// One session by its handle, ended or not.
    pub fn session(&self, handle: &str) -> Result<Option<Session>> {
        Ok(self.registry().session(handle)?)
    }

    /// Sets the name of the session (the tool's title for it changed). An empty
    /// name keeps the old one.
    pub fn set_name(&self, agent: &Agent, handle: &str, name: &str, now: i64) -> Result<()> {
        self.atomically(|tx| {
            let session = match owned_in(tx, agent, handle)? {
                Ok(s) => s,
                Err(e) => return Ok(Err(e)),
            };
            if session.closed(now) {
                return Ok(Err(SessionError::Gone));
            }
            match clean_field("name", Some(name.to_string()), MAX_NAME) {
                Ok(Some(name)) => tx.rename_unless_by_hand(handle, &name)?,
                Ok(None) => {}
                Err(e) => return Ok(Err(e)),
            }
            Ok(Ok(()))
        })
    }

    /// Where the session is now: its directory and branch, as its hook sees
    /// them. Says whether anything changed. Absent values keep the old ones.
    pub fn set_place(
        &self,
        agent: &Agent,
        handle: &str,
        worktree: Option<&str>,
        branch: Option<&str>,
    ) -> Result<bool> {
        self.atomically(|tx| {
            if let Err(e) = owned_in(tx, agent, handle)? {
                return Ok(Err(e));
            }
            let place = clean_field("worktree", worktree.map(str::to_string), 200)
                .and_then(|w| Ok((w, clean_field("branch", branch.map(str::to_string), 100)?)));
            let (worktree, branch) = match place {
                Ok(place) => place,
                Err(e) => return Ok(Err(e)),
            };
            Ok(Ok(tx.move_place(
                handle,
                worktree.as_deref(),
                branch.as_deref(),
            )?))
        })
    }

    /// The project the session works in now, as its hook sees it (the repository it moved
    /// into). The name is checked as at registration and a new project is created; nothing
    /// else of the session changes. Says whether anything changed.
    pub fn set_project(&self, agent: &Agent, handle: &str, project: &str) -> Result<bool> {
        self.atomically(|tx| {
            if let Err(e) = owned_in(tx, agent, handle)? {
                return Ok(Err(e));
            }
            let project = project.trim();
            if !valid_project(project) {
                return Ok(invalid(BAD_PROJECT));
            }
            tx.ensure_project(project)?;
            Ok(Ok(tx.move_project(handle, project)?))
        })
    }

    /// Records a signal from the session; returns its state before the signal.
    pub fn beat(&self, agent: &Agent, handle: &str, now: i64) -> Result<State> {
        self.atomically(|tx| {
            let session = match owned_in(tx, agent, handle)? {
                Ok(s) => s,
                Err(e) => return Ok(Err(e)),
            };
            // A session that is `gone` only because its process vanished comes back with its signal.
            if session.closed(now) {
                return Ok(Err(SessionError::Gone));
            }
            let before = session.state(now);
            tx.touch(handle, now)?;
            Ok(Ok(before))
        })
    }

    /// Ends the session. Leaving twice is not an error.
    pub fn leave(&self, agent: &Agent, handle: &str, now: i64) -> Result<()> {
        let left = self.atomically(|tx| {
            let session = match owned_in(tx, agent, handle)? {
                Ok(s) => s,
                Err(e) => return Ok(Err(e)),
            };
            tx.end_session(handle, now)?;
            Ok(Ok(session))
        })?;
        if left.left_at.is_none() {
            self.session_ended(&left, "leave");
        }
        Ok(())
    }

    /// The owner ends a session that does not work any more; says whether it did.
    pub fn owner_end(&self, handle: &str, now: i64) -> Result<bool> {
        let ended = self.atomically(|tx| {
            let session = tx.session(handle)?.filter(|s| s.left_at.is_none());
            if session.is_some() {
                tx.end_session(handle, now)?;
            }
            Ok(Ok(session))
        })?;
        let done = ended.is_some();
        if let Some(session) = ended {
            self.session_ended(&session, "owner");
        }
        Ok(done)
    }

    /// Logs and counts the end of a session. The handle and the machine are in the log line
    /// only: a label is never a handle (docs/adr/0003-observability.md).
    pub(crate) fn session_ended(&self, session: &Session, reason: &str) {
        eprintln!("{}", end_line(session, reason));
        self.metrics().inc(
            "chappe_session_ends_total",
            &[("reason", reason), ("tool", &session.tool)],
        );
    }

    /// The session, if it belongs to `agent` and has not ended.
    pub fn live_session(&self, agent: &Agent, handle: &str, now: i64) -> Result<Session> {
        let session = check_owner(self.registry().session(handle)?, agent)?;
        if session.closed(now) {
            return Err(SessionError::Gone);
        }
        Ok(session)
    }

    /// The session holding the dormant claim on `branch` of `project` ([`crate::dormant`]).
    pub fn dormant_claim(&self, project: &str, branch: &str, now: i64) -> Result<Option<Session>> {
        Ok(self.atomic(|tx| crate::dormant::claim_on(&*tx, project, branch, now))?)
    }

    /// Sessions that have not ended: active first, then by latest signal.
    pub fn sessions(&self, filter: Filter<'_>, now: i64) -> Result<Vec<Session>> {
        let mut sessions = self.registry().live_sessions(filter, now)?;
        sort_sessions(&mut sessions, now);
        Ok(sessions)
    }
}

/// One session read on a connection, for the existing tests that call it.
#[cfg(test)]
#[allow(
    clippy::disallowed_types,
    reason = "test-only raw connection (ADR 0004)"
)]
pub(crate) fn load(conn: &rusqlite::Connection, handle: &str) -> rusqlite::Result<Option<Session>> {
    crate::storage::session_on_conn(conn, handle)
}

#[cfg(test)]
#[path = "registry_test.rs"]
mod tests;
