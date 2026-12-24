//! What to do about a machine, pure: the state of a harness apart from its health (`ok`,
//! `not_used`, `broken`), the actions (one plain sentence each: what is wrong and the fix), the
//! fix hint of a failed check, and the summary of all machines. No I/O and no clock.

use serde::Serialize;

use super::health::HostRow;
use crate::i18n::t;

/// Whether a harness works, apart from how healthy it looks. `not_used` is not a fault: the
/// tool has a token or is known to the daemon, but no session of it has ever signalled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HarnessState {
    Ok,
    NotUsed,
    Broken,
}

/// One thing to fix on a machine: `subject` is `host daemon`, a tool or a check's name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Action {
    pub text: String,
    pub subject: String,
}

impl Action {
    pub fn new(subject: &str, text: String) -> Action {
        Action {
            text,
            subject: subject.to_string(),
        }
    }
}

/// The subject of the daemon's actions.
pub const DAEMON: &str = "host daemon";

/// The state of a harness from its faults (each one an action) and whether it was ever used.
pub fn harness_state(faults: usize, used: bool) -> HarnessState {
    match (faults, used) {
        (0, false) => HarnessState::NotUsed,
        (0, true) => HarnessState::Ok,
        _ => HarnessState::Broken,
    }
}

/// The fix of a failed check, by its name; `None` for a name the service does not know. Each
/// points at `chappe doctor`, which shows the details on the machine.
pub fn check_hint(name: &str) -> Option<&'static str> {
    match name {
        "host_token_file" => Some(t(
            "chmod 600 the host token file; `chappe doctor` shows which file",
            "выполнить chmod 600 для файла токена службы; какой файл, покажет `chappe doctor`",
        )),
        "hooks_on_path" => Some(t(
            "run `chappe doctor`: it shows whether a hook finds `chappe` and how to link it",
            "запустить `chappe doctor`: покажет, находят ли хуки `chappe` и как это исправить",
        )),
        "wait_hook" => Some(t(
            "add the hooks of adapters/claude/settings.json to the Claude Code settings and run `chappe doctor`",
            "добавить хуки из adapters/claude/settings.json в настройки Claude Code и запустить `chappe doctor`",
        )),
        "token_files" => Some(t(
            "run `chappe doctor`: it shows where `chappe` looks for the agent token",
            "запустить `chappe doctor`: покажет, где `chappe` ищет токен агента",
        )),
        _ => None,
    }
}

/// What a failed check means for a harness of `tool`, when it is one of the harness's own:
/// the hooks and the agent tokens are; the host token file is the daemon's.
pub fn check_problem(name: &str, tool: &str) -> Option<&'static str> {
    match name {
        "hooks_on_path" => Some(t("hooks are not on PATH", "хуков нет в PATH")),
        "wait_hook" if tool == "claude" => Some(t(
            "the Wait hook is not in the Claude Code settings",
            "хук Wait не прописан в настройках Claude Code",
        )),
        "token_files" => Some(t(
            "no agent token file is on this machine",
            "на машине нет файла токена агента",
        )),
        _ => None,
    }
}

/// A check's result in words.
pub fn check_result(ok: Option<bool>) -> &'static str {
    match ok {
        Some(true) => t("ok", "в порядке"),
        Some(false) => t("failed", "не прошла"),
        None => t("not applicable", "не применимо"),
    }
}

/// The action of a failed check that no harness took as its own.
pub fn check_action(name: &str, detail: &str) -> Action {
    let mut text = format!("{name} {}", t("failed", "не прошла"));
    if !detail.is_empty() {
        text.push_str(": ");
        text.push_str(detail);
    }
    if let Some(hint) = check_hint(name) {
        text.push_str(": ");
        text.push_str(hint);
    }
    Action::new(name, text)
}

/// One action of the summary, with its machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SummaryAction {
    pub machine: String,
    pub text: String,
}

/// The top of the page: how many machines need nothing and how many need action, and what.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub machines_total: usize,
    pub machines_ok: usize,
    pub machines_need_action: usize,
    pub actions: Vec<SummaryAction>,
}

/// The summary of `rows`: a machine needs action when it has one; the actions are listed by
/// machine name, each machine's in its own order.
pub fn summary(rows: &[HostRow]) -> Summary {
    let mut sorted: Vec<&HostRow> = rows.iter().collect();
    sorted.sort_by(|a, b| a.machine.cmp(&b.machine));
    let need = sorted.iter().filter(|r| !r.actions.is_empty()).count();
    Summary {
        machines_total: rows.len(),
        machines_ok: rows.len() - need,
        machines_need_action: need,
        actions: sorted
            .iter()
            .flat_map(|r| {
                r.actions.iter().map(|a| SummaryAction {
                    machine: r.machine.clone(),
                    text: a.text.clone(),
                })
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests;
