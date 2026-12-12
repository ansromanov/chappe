//! Whether sessions of the Antigravity CLI (`agy`) register by themselves: the hooks
//! `chappe hook antigravity <Event>` in a `hooks.json` that `agy` reads.

use super::*;

/// The events of `adapters/antigravity/hooks.json`: the start registers, the model call hands
/// over the inbox.
const EVENTS: [&str; 2] = ["SessionStart", "PreInvocation"];

/// The hooks of one `hooks.json` text that run `chappe hook antigravity`, as (event, command).
/// The text names hooks; each maps events to handlers, given directly or, for tool events, in
/// matcher groups (`{"matcher": ..., "hooks": [...]}`). A hook with `"enabled": false` is skipped.
pub(super) fn hooks_in(text: &str) -> Vec<(String, String)> {
    let Ok(json) = serde_json::from_str::<Value>(text) else {
        return vec![];
    };
    let mut out = Vec::new();
    for hook in json
        .as_object()
        .into_iter()
        .flat_map(|names| names.values())
    {
        if hook["enabled"] == Value::Bool(false) {
            continue;
        }
        for (event, handlers) in hook.as_object().into_iter().flatten() {
            let handlers =
                handlers.as_array().into_iter().flatten().flat_map(|h| {
                    match h["hooks"].as_array() {
                        Some(group) => group.iter().collect::<Vec<_>>(),
                        None => vec![h],
                    }
                });
            for handler in handlers {
                if let Some(command) = handler["command"].as_str()
                    && is_chappe_hook_of(command, "antigravity")
                {
                    out.push((event.clone(), command.to_string()));
                }
            }
        }
    }
    out
}

/// The events of the template that none of the hooks found covers.
pub(super) fn missing_events(found: &[(String, String)]) -> Vec<&'static str> {
    EVENTS
        .into_iter()
        .filter(|e| !found.iter().any(|(event, _)| event == e))
        .collect()
}

/// The `hooks.json` files `agy` reads here: the user's (`~/.gemini/config/hooks.json`), then
/// `.agents/hooks.json` of the working directory and of every directory above it.
fn hook_files(env: &Env) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Some(home) = env.home() {
        files.push(Path::new(home).join(".gemini/config/hooks.json"));
    }
    let mut dir = env.cwd.as_deref().map(PathBuf::from);
    while let Some(d) = dir {
        let f = d.join(".agents/hooks.json");
        if !files.contains(&f) {
            files.push(f);
        }
        dir = d.parent().map(Path::to_path_buf);
    }
    files
}

pub(super) fn check(report: &mut Report<'_>, env: &Env) {
    let windows = cfg!(windows);
    let home = env.home().unwrap_or("");
    let bare = bare_path(env, windows);
    let agy = find_in_path("agy", env.get("PATH").unwrap_or(""), windows);
    let found: Vec<(PathBuf, String, String)> = hook_files(env)
        .into_iter()
        .filter_map(|f| std::fs::read_to_string(&f).ok().map(|t| (f, t)))
        .flat_map(|(f, t)| {
            hooks_in(&t)
                .into_iter()
                .map(move |(event, command)| (f.clone(), event, command))
        })
        .collect();
    if agy.is_none() && found.is_empty() {
        return;
    }
    report.heading("Antigravity CLI (agy)");
    if found.is_empty() {
        report.line(
            Level::Warn,
            "hooks of Antigravity CLI",
            "agy is installed, but there is no hook `chappe hook antigravity <Event>` in ~/.gemini/config/hooks.json or in a .agents/hooks.json above here: its sessions do not register by themselves (see adapters/antigravity/hooks.json)",
        );
        return;
    }
    for (file, _, command) in &found {
        let Some(call) = parse_hook_command(command, home, &bare) else {
            continue;
        };
        let search = call.path.clone().unwrap_or_else(|| bare.clone());
        let label = format!("agy hook in {}", shown(file, env.home()));
        match resolve_program(&call.program, &search, windows) {
            Some(path) => report.line(Level::Ok, &label, &path.display().to_string()),
            None => report.line(
                Level::Fail,
                &label,
                &format!(
                    "`{}` is not found with PATH={search}; the hook does not run chappe. Use the command of adapters/antigravity/hooks.json, which sets PATH, or give the full path",
                    call.program
                ),
            ),
        }
    }
    let pairs: Vec<(String, String)> = found.into_iter().map(|(_, e, c)| (e, c)).collect();
    for event in missing_events(&pairs) {
        report.line(
            Level::Warn,
            "hooks of Antigravity CLI",
            &format!("no hook for {event} (see adapters/antigravity/hooks.json)"),
        );
    }
}
