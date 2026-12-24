//! The session files of Claude Code: `message.usage` of the answers, in the session's file
//! and in `subagents/`; a direct message is a `SendMessage` tool call.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::local::{clean, json_file, project, time};
use super::{
    CACHE_READ, CACHE_WRITE, CACHE_WRITE_1H, CALLS, COUNTERS, DIRECT, DIRECT_SUB, INPUT, OUTPUT,
    State,
};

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

/// The directory a tool call shows the work to be in: a `cd` at the start of a command, or the
/// directory of a file that is written. A file that is only read says nothing. The path never
/// leaves the machine, only the name of its repository.
fn worked_in(block: &Value) -> Option<PathBuf> {
    let input = &block["input"];
    let dir = match block["name"].as_str()? {
        "Bash" => {
            let rest = input["command"]
                .as_str()?
                .trim_start()
                .strip_prefix("cd ")?;
            let rest = rest.trim_start();
            let word = match rest.chars().next()? {
                quote @ ('"' | '\'') => rest[1..].split(quote).next()?,
                _ => rest.split([' ', ';', '&', '|', '\n']).next()?,
            };
            PathBuf::from(word)
        }
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
            let file = input["file_path"]
                .as_str()
                .or(input["notebook_path"].as_str())?;
            Path::new(file).parent()?.to_path_buf()
        }
        _ => return None,
    };
    dir.is_absolute().then_some(dir)
}

/// Whether a `SendMessage` stays inside the session: to one of its subagents, or from one to
/// it. Claude Code names the kind of recipient; older logs only give the address, where the id
/// of a subagent is `a` and 16 hex digits.
fn inside_the_session(input: &Value) -> bool {
    if let Some(kind) = input["recipient_kind"].as_str() {
        return matches!(kind, "agent" | "main");
    }
    let to = input["to"].as_str().unwrap_or_default();
    let agent_id = |to: &str| {
        to.len() == 17 && to.starts_with('a') && to.chars().all(|c| c.is_ascii_hexdigit())
    };
    to == "main" || agent_id(to)
}

pub(super) fn line(
    state: &mut State,
    account: &str,
    subagent: &str,
    moved_to: &mut String,
    text: &str,
) {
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
    // The log of a subagent often keeps the directory of its parent: where it worked wins.
    let project_of = match moved_to.is_empty() {
        true => cwd.unwrap_or_default(),
        false => moved_to.clone(),
    };
    let key = state.key(
        account,
        "claude",
        &project_of,
        &clean(session),
        subagent,
        &clean(model),
        at,
    );
    let mut counts = [0; COUNTERS];
    counts[INPUT] = token("input_tokens");
    counts[CACHE_READ] = token("cache_read_input_tokens");
    counts[CACHE_WRITE] = token("cache_creation_input_tokens");
    counts[OUTPUT] = token("output_tokens");
    let hour = usage["cache_creation"]["ephemeral_1h_input_tokens"]
        .as_i64()
        .unwrap_or(0);
    counts[CACHE_WRITE_1H] = hour.clamp(0, counts[CACHE_WRITE]);
    counts[CALLS] = 1;
    // The same answer is on several lines: count its id once, with its largest numbers.
    state.answer(id, &key, counts);
    for block in message["content"].as_array().into_iter().flatten() {
        if block["type"] == "tool_use"
            && block["name"] == "SendMessage"
            && let Some(id) = block["id"].as_str()
        {
            let mut one = [0; COUNTERS];
            one[DIRECT] = 1;
            one[DIRECT_SUB] = i64::from(inside_the_session(&block["input"]));
            state.answer(id, &key, one);
        }
        if !subagent.is_empty()
            && block["type"] == "tool_use"
            && let Some(dir) = worked_in(block)
        {
            let found = project(&dir);
            if !found.is_empty() {
                *moved_to = found;
            }
        }
    }
}
