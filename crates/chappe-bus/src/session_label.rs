//! How a session is named on the owner's pages: one line `name · tool@machine ·
//! project/branch`, with the handle next to it in small type. A part that is not known is
//! written as missing (`no branch`), never left out; a session without a name gets one built
//! from what is known (`codex on host-b, demo/main`), never the handle alone.
//!
//! This is a decision on plain values: the HTML layer only escapes and lays out what
//! [`label`] returns.

use crate::hosts::health::duration;
use crate::i18n::t;
use crate::registry::Session;

/// What is known of a session, as plain values.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts<'a> {
    pub handle: &'a str,
    /// The name the tool shows for the session, or the one it was registered with.
    pub name: Option<&'a str>,
    pub tool: &'a str,
    pub machine: &'a str,
    pub project: &'a str,
    pub branch: Option<&'a str>,
    /// The state as the page words it: `active`, `idle`, `gone`, `no_process`.
    pub state: &'a str,
    pub last_seen: i64,
    pub now: i64,
    /// The session has ended for good; the state is then `ended` whatever it says.
    pub ended: bool,
}

impl<'a> Facts<'a> {
    /// The facts of a registered session at `now`.
    pub fn of(s: &'a Session, now: i64) -> Self {
        Facts {
            handle: &s.handle,
            name: s.name.as_deref(),
            tool: &s.tool,
            machine: &s.machine,
            project: &s.project,
            branch: s.branch.as_deref(),
            state: s.state(now).as_str(),
            last_seen: s.last_seen,
            now,
            ended: s.ended(now),
        }
    }
}

/// The parts of the label of a session, as text (not escaped).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Label {
    /// The session's name, or one built from what is known.
    pub name: String,
    /// The name was built: the session has none.
    pub built: bool,
    pub tool: String,
    pub machine: String,
    pub project: String,
    pub branch: String,
    /// `claude@host-a`.
    pub agent: String,
    /// `demo/main`.
    pub place: String,
    pub handle: String,
    /// `active`, `idle`, `gone`, `no process` or `ended`.
    pub state: String,
    /// `12 s ago`.
    pub signal: String,
    /// The line as plain text: `name · tool@machine · project/branch`.
    pub text: String,
    /// The line with the handle, the state and the last signal, for a hover title.
    pub title: String,
}

/// The label of a session.
pub fn label(f: &Facts<'_>) -> Label {
    let tool = known(Some(f.tool), t("unknown tool", "инструмент неизвестен"));
    let machine = known(Some(f.machine), t("unknown machine", "машина неизвестна"));
    let project = known(Some(f.project), t("no project", "без проекта"));
    let branch = known(f.branch, t("no branch", "без ветки"));
    let agent = format!("{tool}@{machine}");
    let place = format!("{project}/{branch}");
    let given = f.name.map(str::trim).filter(|n| !n.is_empty());
    let name = given.map_or_else(
        || format!("{tool} {} {machine}, {place}", t("on", "на")),
        str::to_string,
    );
    let state = if f.ended {
        t("ended", "завершена").to_string()
    } else {
        let word = known(Some(f.state), "unknown state").replace('_', " ");
        state_word(&word).to_string()
    };
    let signal = format!("{} {}", duration(f.now - f.last_seen), t("ago", "назад"));
    let text = format!("{name} · {agent} · {place}");
    let title = format!(
        "{text} · {handle} · {state}, {last} {signal}",
        handle = f.handle,
        last = t("last signal", "последний сигнал")
    );
    Label {
        built: given.is_none(),
        name,
        tool,
        machine,
        project,
        branch,
        agent,
        place,
        handle: f.handle.to_string(),
        state,
        signal,
        text,
        title,
    }
}

/// The state of a session in the words of the page.
pub(crate) fn state_word(state: &str) -> &str {
    match state {
        "active" => t("active", "работает"),
        "idle" => t("idle", "свободна"),
        "gone" => t("gone", "ушла"),
        "no process" => t("no process", "процесса нет"),
        "unknown state" => t("unknown state", "состояние неизвестно"),
        other => other,
    }
}

/// The value without surrounding blanks, or the words for it missing.
fn known(value: Option<&str>, missing: &str) -> String {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(missing)
        .to_string()
}

#[cfg(test)]
mod tests;
