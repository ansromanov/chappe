//! What a live session is doing now: the tool it used last, the command (cut), and the paths
//! it edited in this turn. A field of the registry, not a message: the service keeps the latest
//! record of each session and shows it on the board and in `chappe who`. Nothing here is a
//! chat feed, and no output of a command is ever sent.

use rusqlite::{OptionalExtension, params};
use serde::Deserialize;

use crate::message::looks_like_secret;
use crate::registry::{Result, SessionError, owned};
use crate::store::Agent;
use crate::store::Store;

/// A command is cut to this many characters (the last one is `…`).
pub const MAX_COMMAND: usize = 80;
/// A path is cut to this many characters.
pub const MAX_PATH: usize = 100;
/// The paths of a turn that are kept: the latest ones.
pub const MAX_FILES: usize = 8;
const MAX_TOOL: usize = 40;

/// What a hook reports with a checkpoint.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivityUpdate {
    /// The tool the agent used last, for example `Bash` or `Edit`.
    pub tool: Option<String>,
    /// Its command, for a shell tool.
    pub command: Option<String>,
    /// Paths edited since the last report.
    #[serde(default)]
    pub files: Vec<String>,
    /// A new turn begins: the paths of the last one are forgotten.
    #[serde(default)]
    pub turn_start: bool,
    /// The repository of the paths, as `host/owner/name` (no credentials): two sessions that
    /// edit the same path of one repository are told about each other (see `collision`).
    pub repo: Option<String>,
    /// The top directory of the worktree the paths are relative to.
    pub root: Option<String>,
}

/// The latest record of a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activity {
    pub tool: Option<String>,
    pub command: Option<String>,
    pub files: Vec<String>,
    pub repo: Option<String>,
    pub root: Option<String>,
    pub at: i64,
}

/// A record older than this is not what the session does now.
pub const FRESH_SECS: i64 = 600;

impl Activity {
    /// `Bash: cargo test, 2 files`; none when the record is old or says nothing.
    pub fn summary(&self, now: i64) -> Option<String> {
        if now - self.at > FRESH_SECS {
            return None;
        }
        let mut parts: Vec<String> = Vec::new();
        match (self.tool.as_deref(), self.command.as_deref()) {
            (Some(tool), Some(command)) => parts.push(format!("{tool}: {command}")),
            (Some(tool), None) => parts.push(tool.to_string()),
            (None, Some(command)) => parts.push(command.to_string()),
            (None, None) => {}
        }
        match self.files.len() {
            0 => {}
            1 => parts.push("1 file".into()),
            n => parts.push(format!("{n} files")),
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

/// An update after the limits of the service: what is stored.
#[derive(Debug, PartialEq, Eq)]
pub struct Cleaned {
    pub tool: Option<String>,
    pub command: Option<String>,
    pub files: Vec<String>,
    pub repo: Option<String>,
    pub root: Option<String>,
}

fn single_line(text: &str) -> String {
    text.split(|c: char| c.is_control())
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// At most `max` characters; a longer text ends with `…` as the last of them.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

fn valid_tool(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_TOOL
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
}

/// Applies the limits: a command or a path is cut, a command that holds a secret is dropped,
/// a tool name that is not a plain name is dropped.
pub fn clean(update: ActivityUpdate) -> Result<Cleaned> {
    let tool = update
        .tool
        .map(|t| t.trim().to_string())
        .filter(|t| valid_tool(t));
    let command = update
        .command
        .map(|c| single_line(&c))
        .filter(|c| !c.is_empty() && !looks_like_secret(c))
        .map(|c| cut(&c, MAX_COMMAND));
    let mut files: Vec<String> = Vec::new();
    for file in update.files {
        let file = single_line(&file);
        if file.is_empty() || looks_like_secret(&file) {
            continue;
        }
        let file = cut(&file, MAX_PATH);
        files.retain(|f| *f != file);
        files.push(file);
    }
    if files.len() > MAX_FILES {
        files.drain(..files.len() - MAX_FILES);
    }
    let repo = update
        .repo
        .map(|r| single_line(&r))
        .filter(|r| !r.is_empty() && !looks_like_secret(r) && r.chars().count() <= MAX_PATH);
    let root = update
        .root
        .map(|r| single_line(&r))
        .filter(|r| !r.is_empty() && !looks_like_secret(r) && r.chars().count() <= 200);
    Ok(Cleaned {
        tool,
        command,
        files,
        repo,
        root,
    })
}

/// The paths of the turn so far with the new ones, the latest `MAX_FILES`.
fn merge(old: &[String], new: Vec<String>) -> Vec<String> {
    let mut all: Vec<String> = old.to_vec();
    for file in new {
        all.retain(|f| *f != file);
        all.push(file);
    }
    if all.len() > MAX_FILES {
        all.drain(..all.len() - MAX_FILES);
    }
    all
}

impl Store {
    /// Records what the session did, as its hook reports it. Says whether the tool, the
    /// command or the paths changed (the time alone is not a change).
    pub fn set_activity(
        &self,
        agent: &Agent,
        handle: &str,
        update: ActivityUpdate,
        now: i64,
    ) -> Result<bool> {
        let turn_start = update.turn_start;
        let cleaned = clean(update)?;
        let conn = self.conn();
        let session = owned(&conn, agent, handle)?;
        if session.ended(now) {
            return Err(SessionError::Gone);
        }
        let before = session.activity;
        let old = if turn_start {
            Vec::new()
        } else {
            before.as_ref().map(|a| a.files.clone()).unwrap_or_default()
        };
        let new_files = cleaned.files.clone();
        let files = merge(&old, cleaned.files);
        let changed = before.as_ref().is_none_or(|a| {
            a.tool != cleaned.tool || a.command != cleaned.command || a.files != files
        });
        let repo = cleaned
            .repo
            .or_else(|| before.as_ref().and_then(|a| a.repo.clone()));
        let root = cleaned
            .root
            .or_else(|| before.as_ref().and_then(|a| a.root.clone()));
        conn.execute(
            "UPDATE sessions SET activity_tool = ?2, activity_command = ?3, activity_files = ?4,
                                 activity_at = ?5, activity_repo = ?6, activity_root = ?7 WHERE handle = ?1",
            params![
                handle,
                cleaned.tool,
                cleaned.command,
                files.join("\n"),
                now,
                repo,
                root
            ],
        )?;
        for _ in 0..crate::collision::tell(&conn, &session.handle, &new_files, now)? {
            self.metrics().inc("chappe_collision_notes_total", &[]);
        }
        Ok(changed)
    }

    /// The latest record of a session, if it ever reported one.
    pub fn activity(&self, handle: &str) -> Result<Option<Activity>> {
        let conn = self.conn();
        let row = conn
            .query_row(
                "SELECT activity_tool, activity_command, activity_files, activity_at, activity_repo, activity_root
                 FROM sessions WHERE handle = ?1",
                params![handle],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                    ))
                },
            )
            .optional()?;
        Ok(row.and_then(|(tool, command, files, at, repo, root)| {
            from_columns(tool, command, files, at, repo, root)
        }))
    }
}

/// The record from the columns of a session; none when it never reported.
pub(crate) fn from_columns(
    tool: Option<String>,
    command: Option<String>,
    files: Option<String>,
    at: Option<i64>,
    repo: Option<String>,
    root: Option<String>,
) -> Option<Activity> {
    Some(Activity {
        tool,
        command,
        repo,
        root,
        files: files
            .unwrap_or_default()
            .split('\n')
            .filter(|f| !f.is_empty())
            .map(str::to_string)
            .collect(),
        at: at?,
    })
}

#[cfg(test)]
mod tests;
