//! Other Claude config directories (`CLAUDE_CONFIG_DIR`, `~/.claude-work`, ...): a session
//! started with one reads its own `settings.json`, so it needs the chappe hooks there too.

use super::*;

/// The Claude config directories besides `~/.claude`: the one `CLAUDE_CONFIG_DIR` names and the
/// `~/.claude*` directories that look like one (they hold a `settings.json`, `.claude.json`
/// or `projects`).
pub(super) fn extra_dirs(env: &Env) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = env
        .get("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    if let Some(home) = env.home() {
        let entries = std::fs::read_dir(home).into_iter().flatten().flatten();
        dirs.extend(entries.map(|e| e.path()).filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            name.starts_with(".claude")
                && p.is_dir()
                && ["settings.json", ".claude.json", "projects"]
                    .iter()
                    .any(|marker| p.join(marker).exists())
        }));
    }
    let default = env.home().map(|h| Path::new(h).join(".claude"));
    dirs.retain(|d| Some(d) != default.as_ref());
    dirs.sort();
    dirs.dedup();
    dirs
}

pub(super) fn check(report: &mut Report<'_>, env: &Env) {
    let dirs = extra_dirs(env);
    if dirs.is_empty() {
        return;
    }
    report.heading("Other Claude config directories");
    for dir in dirs {
        let label = shown(&dir, env.home());
        let text = std::fs::read_to_string(dir.join("settings.json")).unwrap_or_default();
        if hook_commands_in(&text).is_empty() {
            report.line(
                Level::Warn,
                &label,
                "no hook `chappe hook claude <Event>` in its settings.json: sessions started with this config directory do not register by themselves (see docs/hooks.md)",
            );
        } else {
            report.line(Level::Ok, &label, "chappe hooks present");
        }
    }
}
