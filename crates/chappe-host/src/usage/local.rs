//! What is read beside the logs: the account of a directory, the project of a working
//! directory, the time of a line. Only identifiers come out of here.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// An identifier the service takes: other characters become `-`, at most 80 of them.
pub(super) fn clean(text: &str) -> String {
    text.chars()
        .take(80)
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-:[]@".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect()
}

pub(super) fn json_file(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// The id and the kind of plan of the account a Claude config directory is signed in to.
/// Nothing else of the file is read into anything that is kept.
pub(super) fn claude_account(file: &Path) -> (String, String) {
    let found = json_file(file).unwrap_or_default();
    let oauth = &found["oauthAccount"];
    let text = |key: &str| oauth[key].as_str().unwrap_or_default().to_string();
    (text("accountUuid"), clean(&text("organizationType")))
}

/// The last part of the path of a remote address, without `.git`: the repository's name and
/// never its host or credentials.
fn repository(url: &str) -> Option<String> {
    let last = url
        .trim()
        .trim_end_matches('/')
        .rsplit(['/', '\\', ':'])
        .next()?;
    let name = last.strip_suffix(".git").unwrap_or(last).to_lowercase();
    (!name.is_empty() && !name.contains('@')).then_some(name)
}

/// The `origin` address in a git config.
fn origin(config: &str) -> Option<&str> {
    let mut in_origin = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            in_origin = line == r#"[remote "origin"]"#;
        } else if in_origin
            && let Some(url) = line.strip_prefix("url")
            && let Some(url) = url.trim_start().strip_prefix('=')
        {
            return Some(url);
        }
    }
    None
}

/// The project the repository file of the checkout at `root` names.
fn named(root: &Path) -> Option<String> {
    let read = |name: &str| std::fs::read_to_string(root.join(name)).ok();
    let [dotted, plain] = chappe_repo::NAMES.map(read);
    let (_, text) = chappe_repo::pick(dotted, plain).ok()??;
    chappe_repo::parse(&text).ok()?.project
}

/// The project of a session in `cwd`: the repository of its checkout (a worktree counts for
/// its repository). Empty outside a checkout: a directory name alone is not sent.
pub(super) fn project(cwd: &Path) -> String {
    for dir in cwd.ancestors() {
        let git = dir.join(".git");
        let (root, config) = if git.is_dir() {
            (dir.to_path_buf(), git.join("config"))
        } else if let Ok(text) = std::fs::read_to_string(&git) {
            let Some(gitdir) = text.trim().strip_prefix("gitdir:") else {
                return String::new();
            };
            let gitdir = dir.join(gitdir.trim());
            // `<repository>/.git/worktrees/<name>`.
            let Some(common) = gitdir.ancestors().nth(2) else {
                return String::new();
            };
            let root = common.parent().unwrap_or(common);
            (root.to_path_buf(), common.join("config"))
        } else {
            continue;
        };
        // `.chappe.yaml` of the working copy names the project, as for the client.
        let name = named(dir)
            .or_else(|| {
                let config = std::fs::read_to_string(config).ok()?;
                origin(&config).and_then(repository)
            })
            .or_else(|| Some(root.file_name()?.to_str()?.to_lowercase()));
        return name.map(|n| clean(&n)).unwrap_or_default();
    }
    String::new()
}

/// Unix seconds of `2026-12-20T10:15:00.123Z`; the logs are in UTC.
pub(super) fn time(text: &str) -> Option<i64> {
    let n = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hour, min, sec) = (n(11..13)?, n(14..16)?, n(17..19)?);
    let y = year - i64::from(month <= 2);
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86_400 + hour * 3600 + min * 60 + sec)
}

/// Every `.jsonl` file below `dir`, in the order of the names.
pub(super) fn logs(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() && depth > 0 {
            logs(&path, depth - 1, out);
        } else if path.extension().is_some_and(|e| e == "jsonl") {
            out.push(path);
        }
    }
}
