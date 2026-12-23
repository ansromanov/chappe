//! The session files of Claude Code: `message.usage` of the answers, in the session's file
//! and in `subagents/`; a direct message is a `SendMessage` tool call.

use std::path::Path;

use serde_json::Value;

use super::local::{clean, json_file, project, time};
use super::{CACHE_READ, CACHE_WRITE, CALLS, DIRECT, INPUT, OUTPUT, State};

/// The type of the subagent that writes `path`; empty for a session's own file.
pub(super) fn subagent(path: &Path) -> String {
    let in_subagents = path
        .parent()
        .is_some_and(|p| p.file_name().is_some_and(|n| n == "subagents"));
    if !in_subagents {
        return String::new();
    }
    json_file(&path.with_extension("meta.json"))
        .and_then(|m| m["agentType"].as_str().map(clean))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "subagent".into())
}

pub(super) fn line(state: &mut State, account: &str, subagent: &str, text: &str) {
    // Most lines are not answers: do not parse what cannot be one.
    if !text.contains("\"assistant\"") {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return;
    };
    let message = &v["message"];
    if v["type"] != "assistant" || !message["usage"].is_object() {
        return;
    }
    let model = message["model"].as_str().filter(|m| !m.is_empty());
    let model = model.unwrap_or("unknown");
    if model == "<synthetic>" {
        return;
    }
    let usage = &message["usage"];
    let token = |key: &str| usage[key].as_i64().unwrap_or(0).max(0);
    let (Some(id), Some(session), Some(at), true, true) = (
        message["id"].as_str(),
        v["sessionId"].as_str(),
        v["timestamp"].as_str().and_then(time),
        usage["input_tokens"].is_i64(),
        usage["output_tokens"].is_i64(),
    ) else {
        state.unknown("claude", v["version"].as_str().unwrap_or("unknown"));
        return;
    };
    let cwd = v["cwd"].as_str().map(|c| project(Path::new(c)));
    let key = state.key(
        account,
        "claude",
        &cwd.unwrap_or_default(),
        &clean(session),
        subagent,
        &clean(model),
        at,
    );
    let mut counts = [0; 6];
    counts[INPUT] = token("input_tokens");
    counts[CACHE_READ] = token("cache_read_input_tokens");
    counts[CACHE_WRITE] = token("cache_creation_input_tokens");
    counts[OUTPUT] = token("output_tokens");
    counts[CALLS] = 1;
    // The same answer is on several lines: count its id once, with its largest numbers.
    state.answer(id, &key, counts);
    for block in message["content"].as_array().into_iter().flatten() {
        if block["type"] == "tool_use"
            && block["name"] == "SendMessage"
            && let Some(id) = block["id"].as_str()
        {
            let mut one = [0; 6];
            one[DIRECT] = 1;
            state.answer(id, &key, one);
        }
    }
}
