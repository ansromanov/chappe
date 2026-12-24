//! The rollout files of Codex: `token_count` events, whose totals are cumulative, and the
//! limits they carry.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::local::{clean, project, time};
use super::{CACHE_READ, CACHE_WRITE, CALLS, INPUT, Limit, OUTPUT, State};

/// What the lines read so far of one file say about the ones to come.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Thread {
    session: String,
    subagent: String,
    project: String,
    account: String,
    model: String,
    version: String,
    /// A forked thread repeats its parent's history before this line.
    history_end: i64,
    /// The totals of the last `token_count`: input, cached, cache write, output.
    totals: [i64; 4],
}

fn meta(thread: &mut Thread, p: &Value) {
    if !thread.session.is_empty() {
        return;
    }
    let text = |v: &Value| v.as_str().map(clean).unwrap_or_default();
    let spawn = &p["source"]["subagent"]["thread_spawn"];
    let parent = text(&spawn["parent_thread_id"]);
    thread.subagent = if parent.is_empty() {
        String::new()
    } else {
        let role = text(&spawn["agent_role"]);
        if role.is_empty() {
            "subagent".into()
        } else {
            role
        }
    };
    thread.session = if parent.is_empty() {
        text(&p["id"])
    } else {
        parent
    };
    thread.version = text(&p["cli_version"]);
    thread.account = p["creator_account_id"].as_str().unwrap_or_default().into();
    thread.history_end = p["subagent_history_start_ordinal"].as_i64().unwrap_or(0);
    thread.project = p["cwd"]
        .as_str()
        .map(|c| project(Path::new(c)))
        .unwrap_or_default();
}

fn limits(state: &mut State, thread: &Thread, p: &Value, at: i64) {
    let plan = p["plan_type"].as_str().map(clean).unwrap_or_default();
    state.account("codex", &thread.account, &plan);
    for window in [&p["primary"], &p["secondary"]] {
        let name = match window["window_minutes"].as_i64() {
            Some(300) => "five_hour",
            Some(10_080) => "seven_day",
            _ => continue,
        };
        let (Some(used), Some(resets_at)) = (
            window["used_percent"].as_f64(),
            window["resets_at"].as_i64(),
        ) else {
            continue;
        };
        state.limit(Limit {
            account: thread.account.clone(),
            tool: "codex".into(),
            window: name.into(),
            used_permille: (used * 10.0).round() as i64,
            resets_at,
            observed_at: at,
        });
    }
}

pub(super) fn line(state: &mut State, thread: &mut Thread, text: &str) {
    let wanted = ["\"session_meta\"", "\"turn_context\"", "\"token_count\""];
    if !wanted.iter().any(|w| text.contains(w)) {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return;
    };
    let p = &v["payload"];
    match v["type"].as_str() {
        Some("session_meta") => meta(thread, p),
        Some("turn_context") => {
            if let Some(model) = p["model"].as_str() {
                thread.model = clean(model);
            }
        }
        Some("event_msg") if p["type"] == "token_count" => {
            let at = v["timestamp"].as_str().and_then(time);
            let history = v["ordinal"]
                .as_i64()
                .is_some_and(|o| o < thread.history_end);
            if let Some(at) = at.filter(|_| !history && p["rate_limits"].is_object()) {
                limits(state, thread, &p["rate_limits"], at);
            }
            if p["info"].is_null() {
                return;
            }
            let total = &p["info"]["total_token_usage"];
            let (Some(input), Some(output), Some(at), false) = (
                total["input_tokens"].as_i64(),
                total["output_tokens"].as_i64(),
                at,
                thread.session.is_empty(),
            ) else {
                let version = match thread.version.as_str() {
                    "" => "unknown",
                    v => v,
                };
                state.unknown("codex", version);
                return;
            };
            let part = |key: &str| total[key].as_i64().unwrap_or(0).max(0);
            let now = [
                input,
                part("cached_input_tokens"),
                part("cache_write_input_tokens"),
                output,
            ];
            // Totals that fell started again from nothing.
            let reset = now.iter().zip(thread.totals).any(|(n, o)| *n < o);
            let before = if reset { [0; 4] } else { thread.totals };
            thread.totals = now;
            let new: Vec<i64> = now.iter().zip(before).map(|(n, o)| n - o).collect();
            if history || new.iter().all(|n| *n == 0) {
                return;
            }
            let model = match thread.model.as_str() {
                "" => "unknown",
                m => m,
            };
            let key = state.key(
                &thread.account,
                "codex",
                &thread.project,
                &thread.session,
                &thread.subagent,
                model,
                at,
            );
            let mut counts = [0; super::COUNTERS];
            // The input of Codex holds what came from the cache.
            counts[INPUT] = (new[0] - new[1] - new[2]).max(0);
            counts[CACHE_READ] = new[1];
            counts[CACHE_WRITE] = new[2];
            counts[OUTPUT] = new[3];
            counts[CALLS] = 1;
            state.add(&key, counts);
        }
        _ => {}
    }
}
