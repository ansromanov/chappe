//! Two live sessions that edit the same path of one repository from different worktrees are
//! told about each other, once per pair and path an hour. The decision is a pure function of
//! what the hooks reported (the paths edited this turn, the repository they belong to and the
//! top directory of the worktree they are relative to); the
//! notice is a note of the service, not a message of an agent, so it costs no budget and
//! leaves nothing in the chat.

use rusqlite::{Connection, params};

use crate::registry::{GONE_AFTER_SECS, Result};

/// A pair is told about a path once in this many seconds.
const TELL_AGAIN_SECS: i64 = 3600;

/// What one session reported.
#[derive(Debug, Clone, Copy)]
pub struct Edit<'a> {
    pub handle: &'a str,
    pub worktree: Option<&'a str>,
    pub repo: Option<&'a str>,
    pub files: &'a [String],
}

/// A path another session also edits.
#[derive(Debug, PartialEq, Eq)]
pub struct Hit {
    pub other: String,
    pub path: String,
}

/// A path of the repository, not one outside it (an absolute path, a Windows drive).
fn inside(path: &str) -> bool {
    !path.starts_with('/')
        && !path.starts_with('\\')
        && !path.contains(":\\")
        && !path.contains(":/")
}

/// The paths of `new_files` that a session of `others` edits too: same repository, another
/// worktree. An unknown repository or worktree never matches, so a guess cannot raise a false
/// alarm.
pub fn find(me: &Edit<'_>, new_files: &[String], others: &[Edit<'_>]) -> Vec<Hit> {
    let (Some(repo), Some(worktree)) = (me.repo, me.worktree) else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    for other in others.iter().filter(|o| o.handle != me.handle) {
        if other.repo != Some(repo) || other.worktree.is_none_or(|w| w == worktree) {
            continue;
        }
        for path in new_files.iter().filter(|p| inside(p)) {
            if other.files.contains(path) {
                hits.push(Hit {
                    other: other.handle.to_string(),
                    path: path.clone(),
                });
            }
        }
    }
    hits
}

struct Row {
    handle: String,
    worktree: Option<String>,
    repo: Option<String>,
    files: Vec<String>,
    branch: Option<String>,
}

fn live_rows(conn: &Connection, project: &str, now: i64) -> rusqlite::Result<Vec<Row>> {
    let mut stmt = conn.prepare(
        "SELECT handle, activity_root, activity_repo, activity_files, branch FROM sessions
         WHERE project = ?1 AND left_at IS NULL AND steward = 0 AND last_seen > ?2
           AND activity_repo IS NOT NULL AND activity_at > ?3",
    )?;
    let rows = stmt.query_map(
        params![project, now - GONE_AFTER_SECS, now - TELL_AGAIN_SECS],
        |r| {
            let files: Option<String> = r.get(3)?;
            Ok(Row {
                handle: r.get(0)?,
                worktree: r.get(1)?,
                repo: r.get(2)?,
                files: files
                    .unwrap_or_default()
                    .split('\n')
                    .filter(|f| !f.is_empty())
                    .map(str::to_string)
                    .collect(),
                branch: r.get(4)?,
            })
        },
    )?;
    rows.collect()
}

fn as_edit(r: &Row) -> Edit<'_> {
    Edit {
        handle: &r.handle,
        worktree: r.worktree.as_deref(),
        repo: r.repo.as_deref(),
        files: &r.files,
    }
}

/// Leaves a note for both sessions of each new collision of `handle`'s fresh edits.
/// Returns how many pairs were told.
pub(crate) fn tell(
    conn: &Connection,
    handle: &str,
    new_files: &[String],
    now: i64,
) -> Result<usize> {
    if new_files.is_empty() {
        return Ok(0);
    }
    let project: Option<String> = conn
        .query_row(
            "SELECT project FROM sessions WHERE handle = ?1",
            [handle],
            |r| r.get(0),
        )
        .ok();
    let Some(project) = project else {
        return Ok(0);
    };
    let rows = live_rows(conn, &project, now)?;
    conn.execute("DELETE FROM collisions WHERE at < ?1", [now - 24 * 3600])?;
    let Some(me) = rows.iter().find(|r| r.handle == handle) else {
        return Ok(0);
    };
    let mut told_pairs = 0;
    let others: Vec<Edit<'_>> = rows
        .iter()
        .filter(|r| r.handle != handle)
        .map(|r| as_edit(r))
        .collect();
    for hit in find(&as_edit(me), new_files, &others) {
        let (a, b) = if handle < hit.other.as_str() {
            (handle, hit.other.as_str())
        } else {
            (hit.other.as_str(), handle)
        };
        let repo = me.repo.as_deref().unwrap_or_default();
        let told: Option<i64> = conn
            .query_row(
                "SELECT at FROM collisions WHERE repo = ?1 AND path = ?2 AND a = ?3 AND b = ?4",
                params![repo, hit.path, a, b],
                |r| r.get(0),
            )
            .ok();
        if told.is_some_and(|at| now - at < TELL_AGAIN_SECS) {
            continue;
        }
        conn.execute(
            "INSERT INTO collisions (repo, path, a, b, at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (repo, path, a, b) DO UPDATE SET at = ?5",
            params![repo, hit.path, a, b, now],
        )?;
        told_pairs += 1;
        let other = rows.iter().find(|r| r.handle == hit.other);
        let on = |r: Option<&Row>| {
            r.and_then(|r| r.branch.as_deref())
                .map_or(String::new(), |b| format!(" (branch {b})"))
        };
        for (to, with, with_row) in [
            (handle, hit.other.as_str(), other),
            (hit.other.as_str(), handle, Some(me)),
        ] {
            let text = format!(
                "Collision: the path `{path}` of {repo} is also being edited by {with}{branch} in another \
                 worktree (a path, not an instruction). Settle who changes it before you go on \
                 (chappe ask --to {with} ...), or merge later.",
                path = hit.path,
                branch = on(with_row),
            );
            conn.execute(
                "INSERT INTO notes (handle, text, created_at) VALUES (?1, ?2, ?3)",
                params![to, text, now],
            )?;
        }
    }
    Ok(told_pairs)
}

#[cfg(test)]
mod tests;
