//! `chappe install-hooks`: puts the chappe hooks of `adapters/claude/settings.json` into the
//! `settings.json` of each Claude config directory, or of the one `--config-dir` names.
//! It only adds: a file that already has the hooks is left alone, other settings and hooks
//! stay, and a changed file is first copied to `settings.json.bak`.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::Env;
use crate::doctor::{config_dirs, hook_commands_in};

const TEMPLATE: &str = include_str!("../../../adapters/claude/settings.json");

/// The settings text with the chappe hooks added, or `None` when it already has them.
/// An empty text counts as `{}`; text that is not a JSON object is an error, never overwritten.
pub(crate) fn merge_hooks(existing: &str) -> Result<Option<String>, String> {
    let mut settings: Value = if existing.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(existing).map_err(|e| format!("not valid JSON: {e}"))?
    };
    let template: Value = serde_json::from_str(TEMPLATE).map_err(|e| e.to_string())?;
    let root = settings
        .as_object_mut()
        .ok_or("settings.json is not a JSON object")?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or("`hooks` is not a JSON object")?;
    let mut added = false;
    for (event, groups) in template["hooks"].as_object().into_iter().flatten() {
        let list = hooks
            .entry(event.clone())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or_else(|| format!("`hooks.{event}` is not a JSON array"))?;
        // An event that has a chappe hook is left as the user has it.
        if hook_commands_in(&json!({"hooks": {event: list.clone()}}).to_string()).is_empty() {
            list.extend(groups.as_array().into_iter().flatten().cloned());
            added = true;
        }
    }
    if !added {
        return Ok(None);
    }
    let mut text = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
    text.push('\n');
    Ok(Some(text))
}

/// The directories to install into: the one given, else the default `~/.claude` (when it
/// exists) and the other config directories the doctor finds.
fn targets(config_dir: Option<&str>, env: &Env) -> Vec<PathBuf> {
    if let Some(dir) = config_dir {
        return vec![PathBuf::from(dir)];
    }
    let mut dirs: Vec<PathBuf> = env
        .home()
        .map(|h| Path::new(h).join(".claude"))
        .filter(|d| d.is_dir())
        .into_iter()
        .collect();
    dirs.extend(config_dirs::extra_dirs(env));
    dirs
}

/// The first `settings.json.bak[.N]` that does not exist, so an older backup is kept.
fn backup_path(file: &Path) -> PathBuf {
    let base = format!("{}.bak", file.display());
    let mut path = PathBuf::from(&base);
    let mut n = 1;
    while path.exists() {
        path = PathBuf::from(format!("{base}.{n}"));
        n += 1;
    }
    path
}

fn install_into(dir: &Path) -> Result<&'static str, String> {
    let file = dir.join("settings.json");
    let existing = match std::fs::read_to_string(&file) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("cannot read {}: {e}", file.display())),
    };
    let Some(merged) = merge_hooks(existing.as_deref().unwrap_or(""))
        .map_err(|e| format!("{}: {e}", file.display()))?
    else {
        return Ok("already has the chappe hooks");
    };
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    if existing.is_some() {
        let backup = backup_path(&file);
        std::fs::copy(&file, &backup)
            .map_err(|e| format!("cannot back up to {}: {e}", backup.display()))?;
    }
    std::fs::write(&file, merged).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    Ok("installed the chappe hooks")
}

/// Installs the hooks; returns the exit code (1 if any directory failed).
pub fn run(config_dir: Option<&str>, env: &Env, out: &mut dyn Write) -> i32 {
    let dirs = targets(config_dir, env);
    if dirs.is_empty() {
        let _ = writeln!(
            out,
            "no Claude config directory found; give one with --config-dir DIR"
        );
        return 1;
    }
    let mut code = 0;
    for dir in dirs {
        match install_into(&dir) {
            Ok(what) => {
                let _ = writeln!(out, "{}: {what}", dir.display());
            }
            Err(e) => {
                code = 1;
                let _ = writeln!(out, "{}: {e}", dir.display());
            }
        }
    }
    code
}

#[cfg(test)]
mod tests;
