//! Whether idle sessions of Claude Code can be woken: the waiter hook
//! (`chappe hook claude Wait`, an `asyncRewake` hook on `Stop`).

use super::*;

/// A shorter timeout ends the waiter of a quiet session early.
const LONG_ENOUGH: u64 = 3600;

/// The lines about the waiter, from the settings files (name and text) that
/// apply here and the value of `CHAPPE_WAKE`.
fn findings(files: &[(String, String)], wake: Option<&str>) -> Vec<(Level, String, String)> {
    let mut out = Vec::new();
    let mut events: Vec<String> = Vec::new();
    for (name, text) in files {
        let Ok(json) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        let Some(all) = json["hooks"].as_object() else {
            continue;
        };
        for (event, groups) in all {
            let hooks = groups
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|g| g["hooks"].as_array().into_iter().flatten());
            for hook in hooks {
                let command = hook["command"].as_str().unwrap_or("");
                if !command.contains("hook claude Wait") {
                    continue;
                }
                if !events.contains(event) {
                    events.push(event.clone());
                }
                let label = format!("waiter in {name}");
                if hook["asyncRewake"].as_bool() != Some(true) {
                    out.push((
                        Level::Fail,
                        label.clone(),
                        format!("the {event} hook has no \"asyncRewake\": true: it runs in the foreground and holds the session until something arrives"),
                    ));
                }
                let timeout = hook["timeout"].as_u64().unwrap_or(600);
                if timeout < LONG_ENOUGH {
                    out.push((
                        Level::Warn,
                        label,
                        format!("the {event} hook has a timeout of {timeout} s: a session quiet for longer cannot be woken until its next turn; use 86400"),
                    ));
                }
            }
        }
    }
    if events.is_empty() {
        out.push((
            Level::Warn,
            "waking idle sessions".into(),
            "no `chappe hook claude Wait` hook: a session open in a terminal and idle gets messages only when its user types (see adapters/claude/settings.json)".into(),
        ));
    } else if !events.iter().any(|e| e == "Stop") {
        out.push((
            Level::Warn,
            "waking idle sessions".into(),
            format!("the waiter runs only on {}: it is not started again when a turn ends; add it to Stop", events.join(", ")),
        ));
    } else if out.is_empty() {
        out.push((
            Level::Ok,
            "waking idle sessions".into(),
            format!("waiter on {}", events.join(", ")),
        ));
    }
    if wake.is_some_and(|w| w.eq_ignore_ascii_case("off")) {
        out.push((
            Level::Warn,
            "waking idle sessions".into(),
            "CHAPPE_WAKE=off here: sessions started with this environment are never woken".into(),
        ));
    }
    out
}

pub(super) fn check(report: &mut Report<'_>, env: &Env) {
    report.heading("Waking idle sessions");
    let files: Vec<(String, String)> = settings_files(env)
        .into_iter()
        .filter_map(|f| {
            let text = std::fs::read_to_string(&f).ok()?;
            Some((shown(&f, env.get("HOME")), text))
        })
        .collect();
    for (level, what, detail) in findings(&files, env.get("CHAPPE_WAKE")) {
        report.line(level, &what, &detail);
    }
}

#[cfg(test)]
mod tests;
