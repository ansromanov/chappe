//! Which project a session below `CHAPPE_PROJECTS_ROOT` belongs to. These functions decide; the
//! hook asks git and the file system at its edge (`hook::placement`).
//!
//! The order: an entry of `CHAPPE_PROJECT_MAP` for the directory wins; else the repository named
//! by the `origin` remote of the checkout the session starts in (the map applies to that name
//! too); else the directory name. Only the repository's name is ever kept from the remote's
//! address: never its host, path or credentials.

use crate::hook::{map_entry, project_name, role_of};

/// The project of a session, the area it stands for (a role), and the rule that decided.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Choice {
    pub(crate) project: String,
    pub(crate) area: Option<String>,
    /// For `chappe doctor`: which rule decided, with names only.
    pub(crate) rule: String,
}

/// The repository an `origin` address names, as a project name: the last part of its path
/// (`owner/repo.git`, `group/sub/repo` → `repo`), lowercased like a directory name. Takes the
/// https, ssh, git, file and scp-like (`git@host:owner/repo.git`) forms and local paths.
/// `None` when the address has no path or nothing usable is left.
pub(crate) fn project_from_remote(url: &str) -> Option<String> {
    let path = remote_path(url.trim())?;
    let last = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()?
        .to_lowercase();
    let repo = last.strip_suffix(".git").unwrap_or(&last);
    project_name(repo)
}

/// The path of a remote address, without its scheme, credentials, host and port.
fn remote_path(url: &str) -> Option<&str> {
    if let Some((_, rest)) = url.split_once("://") {
        // Credentials end at the last `@` (a password may hold a `/`); the host ends at the first `/`.
        let rest = rest.rsplit_once('@').map_or(rest, |(_, host)| host);
        return rest.split_once('/').map(|(_, path)| path);
    }
    let host_and_path = url.rsplit_once('@').map_or(url, |(_, h)| h);
    match host_and_path.split_once(':') {
        // `host:path`, the scp-like form; a `/` before the `:` makes it a local path.
        Some((host, path)) if !host.is_empty() && !host.contains(['/', '\\']) => Some(path),
        // Credentials and no host: nothing to trust.
        _ if url.contains('@') => None,
        _ => Some(url),
    }
}

/// The project of a session in the directory `dir` below the root, when the `origin` of its
/// checkout names the repository `repo` (a project name, see [`project_from_remote`]).
pub(crate) fn choose(dir: &str, repo: Option<&str>, map: &str) -> Choice {
    if let Some((pattern, target)) = map_entry(dir, map) {
        return Choice {
            project: target.clone(),
            area: role_of(dir, map),
            rule: format!("CHAPPE_PROJECT_MAP entry {pattern}={target} for the directory name"),
        };
    }
    let Some(repo) = repo else {
        return Choice {
            project: dir.to_string(),
            area: None,
            rule: "the directory name (no origin remote, no CHAPPE_PROJECT_MAP entry matches it)"
                .to_string(),
        };
    };
    match map_entry(repo, map) {
        Some((pattern, target)) => Choice {
            project: target.clone(),
            area: role_of(repo, map),
            rule: format!(
                "the origin remote names the repository {repo}, CHAPPE_PROJECT_MAP entry {pattern}={target} gathers it"
            ),
        },
        None => Choice {
            project: repo.to_string(),
            area: None,
            rule: format!("the origin remote names the repository {repo}"),
        },
    }
}

/// The project a session moves to when it works in a checkout below the root: the one
/// [`choose`] gives the directory `dir` below the root and the repository `repo` of the
/// checkout's `origin`. None for an `explicit` project (`CHAPPE_PROJECT`), outside the root
/// (`dir` none) or in a checkout without an origin: the session stays where it is.
pub(crate) fn followed(
    explicit: bool,
    dir: Option<&str>,
    repo: Option<&str>,
    map: &str,
) -> Option<String> {
    if explicit {
        return None;
    }
    Some(choose(dir?, Some(repo?), map).project)
}

/// `owner/name` of an `origin` address, lowercased: the name the service knows it by.
pub(crate) fn full_name_from_remote(url: &str) -> Option<String> {
    let path = remote_path(url.trim())?;
    let mut parts = path.trim_matches(['/', '\\']).rsplit(['/', '\\']);
    let name = parts.next()?.to_lowercase();
    let name = name.strip_suffix(".git").unwrap_or(&name);
    let owner = parts.next()?.to_lowercase();
    (!name.is_empty() && !owner.is_empty()).then(|| format!("{owner}/{name}"))
}

/// `choice`, unless the `.chappe.yaml` of the working copy names the project: the file of the
/// repository says more than a map or the repository's name.
pub(crate) fn named_by_file(choice: Choice, file: Option<String>) -> Choice {
    match file {
        Some(project) => Choice {
            rule: format!("the .chappe.yaml of the working copy names the project {project}"),
            project,
            area: None,
        },
        None => choice,
    }
}

#[cfg(test)]
mod tests;
