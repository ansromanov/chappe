//! `chappe-bus forges sync`: reads the file of every repository the service can see on a forge
//! from its default branch and brings the database, and the webhooks of a Gitea, in line. It is
//! idempotent, and only prints its plan without `--apply`.

use chappe_repo::{NAMES, parse, pick};

pub mod apps;
pub mod cli;
pub mod config;
pub mod gitea;
pub mod github;
pub mod manifest;
pub mod service;

use crate::storage::RepoFileRow;
use crate::store::Store;

/// A repository the credentials can see.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoInfo {
    /// `owner/name`.
    pub full_name: String,
    pub default_branch: String,
    /// The account may manage its webhooks.
    pub admin: bool,
    /// Archived on the forge: read only, so it is left as it is.
    pub archived: bool,
}

/// A forge as `sync` reads it.
pub trait RepoHost {
    /// The name of the forge in the webhook paths.
    fn forge(&self) -> &'static str;
    fn repositories(&self) -> Result<Vec<RepoInfo>, String>;
    /// The file at `path` on the default branch; `None` when it is not there.
    fn file(&self, repo: &RepoInfo, path: &str) -> Result<Option<String>, String>;
    /// Makes the repository have a webhook (`wanted`) or not; says what it does, or would do
    /// without `apply`. A forge with one hook for all has nothing to do.
    fn hook(
        &self,
        _repo: &RepoInfo,
        _wanted: bool,
        _apply: bool,
    ) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// Gives the webhooks of ours in the repository the current secret; says what it does, or
    /// would do without `apply`.
    fn renew(&self, _repo: &RepoInfo, _apply: bool) -> Result<Option<String>, String> {
        Ok(None)
    }
}

/// Makes the webhooks of ours carry the current secret (after `CHAPPE_WEBHOOK_SECRET` changed).
/// Returns the plan, one line a change.
pub fn renew(host: &dyn RepoHost, apply: bool) -> Result<Vec<String>, String> {
    let mut plan = Vec::new();
    for info in host
        .repositories()?
        .iter()
        .filter(|r| r.admin && !r.archived)
    {
        let name = info.full_name.to_ascii_lowercase();
        match host.renew(info, apply) {
            Ok(Some(what)) => plan.push(format!("{name}: {what}")),
            Ok(None) => {}
            Err(e) => plan.push(format!("{name}: webhook: {e}")),
        }
    }
    Ok(plan)
}

/// A branch name as a value of a query.
pub(crate) fn query_value(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'/' => {
                char::from(b).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// The row a repository should have after reading its two files; `None` for no file.
fn wanted(
    forge: &str,
    repo: &str,
    files: (Option<String>, Option<String>),
    before: Option<&RepoFileRow>,
    now: i64,
) -> Option<RepoFileRow> {
    let row = |file: &str, good: Option<String>, error: Option<String>| RepoFileRow {
        forge: forge.to_string(),
        repo: repo.to_string(),
        file: file.to_string(),
        good,
        error,
        at: now,
    };
    let last_good = before.and_then(|r| r.good.clone());
    match pick(files.0, files.1) {
        Err(both) => Some(row(NAMES[0], last_good, Some(format!("line 1: {both}")))),
        Ok(None) => None,
        Ok(Some((name, text))) => Some(match parse(&text) {
            Ok(_) => row(name, Some(text), None),
            Err(e) => row(name, last_good, Some(e.to_string())),
        }),
    }
}

fn change(before: Option<&RepoFileRow>, after: Option<&RepoFileRow>) -> Option<String> {
    match (before, after) {
        (None, None) => None,
        (Some(_), None) => Some("remove".into()),
        (b, Some(a))
            if b.is_some_and(|b| (&b.file, &b.good, &b.error) == (&a.file, &a.good, &a.error)) =>
        {
            None
        }
        (_, Some(a)) if a.error.is_some() => Some(format!(
            "broken {} {}",
            a.file,
            a.error.as_deref().unwrap_or_default()
        )),
        (None, Some(a)) => Some(format!("add ({})", a.file)),
        (Some(_), Some(a)) => Some(format!("update ({})", a.file)),
    }
}

/// Brings the database in line with what `host` shows. Returns the plan, one line a change.
/// A forge that cannot be listed changes nothing; a repository that cannot be read stays as
/// it is.
pub fn sync(
    store: &Store,
    host: &dyn RepoHost,
    apply: bool,
    now: i64,
) -> Result<Vec<String>, String> {
    let forge = host.forge();
    let repos = host.repositories()?;
    let db = |e: crate::storage::StoreError| e.to_string();
    let mut stored = store.repo_files().map_err(db)?;
    stored.retain(|r| r.forge == forge);
    let opt_in = store.repositories_mode() == crate::repos::Mode::OptIn;
    let mut plan = Vec::new();
    let mut seen = Vec::new();
    for info in &repos {
        let name = info.full_name.to_ascii_lowercase();
        seen.push(name.clone());
        // Nothing can be changed in an archived repository and nothing comes from it.
        if info.archived {
            continue;
        }
        let before = stored.iter().find(|r| r.repo == name);
        let files = host
            .file(info, NAMES[0])
            .and_then(|a| Ok((a, host.file(info, NAMES[1])?)));
        let files = match files {
            Ok(f) => f,
            Err(e) => {
                plan.push(format!("{name}: cannot read: {e}"));
                continue;
            }
        };
        let after = wanted(forge, &name, files, before, now);
        if let Some(what) = change(before, after.as_ref()) {
            plan.push(format!("{name}: {what}"));
            if apply {
                match &after {
                    Some(row) => store.put_repo_file(row),
                    None => store.drop_repo_file(forge, &name),
                }
                .map_err(db)?;
            }
        }
        // In opt-in mode a hook goes only when the repository had joined: a hook somebody
        // made by hand elsewhere stays.
        let hooked = after.is_some() || !opt_in;
        if info.admin && (hooked || before.is_some()) {
            match host.hook(info, hooked, apply) {
                Ok(Some(what)) => plan.push(format!("{name}: {what}")),
                Ok(None) => {}
                Err(e) => plan.push(format!("{name}: webhook: {e}")),
            }
        }
    }
    for row in stored.iter().filter(|r| !seen.contains(&r.repo)) {
        plan.push(format!("{}: remove", row.repo));
        if apply {
            store.drop_repo_file(forge, &row.repo).map_err(db)?;
        }
    }
    if apply {
        store.reload_repositories().map_err(db)?;
    }
    Ok(plan)
}

#[cfg(test)]
mod tests;
