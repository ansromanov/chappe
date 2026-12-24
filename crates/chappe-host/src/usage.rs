//! Reads the usage of the sessions from the logs the tools write (docs/usage.md). Only
//! numbers and short identifiers leave the machine: no text, prompt, file name, command or
//! addressee. The daemon remembers how far it has read each file and sends the rows that
//! changed, each with its whole hour, so that the same report twice changes nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

mod claude;
mod codex;
mod local;
mod places;
#[cfg(test)]
mod tests;

pub use places::Places;

const DAY: i64 = 86_400;
/// How long the hours are kept here, as long as the service keeps them.
const KEEP_SECS: i64 = 30 * DAY;
/// Rows in one report.
const CHUNK: usize = 1000;

const INPUT: usize = 0;
const CACHE_READ: usize = 1;
const CACHE_WRITE: usize = 2;
const OUTPUT: usize = 3;
const CALLS: usize = 4;
const DIRECT: usize = 5;
/// Of `CACHE_WRITE`, what is kept for an hour.
const CACHE_WRITE_1H: usize = 6;
/// Of `DIRECT`, what went to the session's own subagents or from them to it.
const DIRECT_SUB: usize = 7;
const COUNTERS: usize = 8;

type Counts = [i64; COUNTERS];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Limit {
    /// The id of the account as the tool keeps it; hashed before it is sent.
    account: String,
    tool: String,
    window: String,
    used_permille: i64,
    resets_at: i64,
    observed_at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct FileState {
    offset: u64,
    #[serde(default)]
    thread: codex::Thread,
    /// The repository a subagent was last seen working in.
    #[serde(default)]
    project: String,
}

/// What was read so far; kept in one file of the daemon.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    files: BTreeMap<String, FileState>,
    /// `account|tool|project|session|subagent|model|hour` and the counters of that hour.
    rows: BTreeMap<String, Counts>,
    /// The ids already counted (hashed), with where and how much.
    seen: BTreeMap<u64, (String, Counts)>,
    /// The rows not sent yet.
    dirty: BTreeSet<String>,
    limits: BTreeMap<String, Limit>,
    /// `tool|account` and the kind of plan.
    accounts: BTreeMap<String, String>,
    /// `tool|version` of logs that could not be read.
    unknown: BTreeSet<String>,
    /// Accounts, limits or unknown formats changed since the last report.
    changed: bool,
}

fn hour_of(key: &str) -> i64 {
    key.rsplit('|')
        .next()
        .and_then(|h| h.parse().ok())
        .unwrap_or(0)
}

impl State {
    #[allow(clippy::too_many_arguments, reason = "the parts of the key of a row")]
    fn key(
        &self,
        account: &str,
        tool: &str,
        project: &str,
        session: &str,
        subagent: &str,
        model: &str,
        at: i64,
    ) -> String {
        let account = account.replace('|', "-");
        let hour = at - at.rem_euclid(3600);
        format!("{account}|{tool}|{project}|{session}|{subagent}|{model}|{hour}")
    }

    fn add(&mut self, key: &str, counts: Counts) {
        if counts.iter().all(|n| *n == 0) {
            return;
        }
        let row = self.rows.entry(key.to_string()).or_default();
        for (have, new) in row.iter_mut().zip(counts) {
            *have += new;
        }
        self.dirty.insert(key.to_string());
    }

    /// Counts what `id` stands for once: a repeat adds only what grew.
    fn answer(&mut self, id: &str, key: &str, counts: Counts) {
        let mut hasher = DefaultHasher::new();
        id.hash(&mut hasher);
        let found = self
            .seen
            .entry(hasher.finish())
            .or_insert_with(|| (key.to_string(), [0; COUNTERS]));
        let mut grew = [0; COUNTERS];
        for ((grew, have), new) in grew.iter_mut().zip(found.1.iter_mut()).zip(counts) {
            *grew = (new - *have).max(0);
            *have = (*have).max(new);
        }
        let key = found.0.clone();
        self.add(&key, grew);
    }

    fn account(&mut self, tool: &str, account: &str, plan: &str) {
        if account.is_empty() {
            return;
        }
        let key = format!("{tool}|{account}");
        let old = self.accounts.get(&key);
        if old.is_none_or(|old| !plan.is_empty() && old != plan) {
            self.accounts.insert(key, plan.to_string());
            self.changed = true;
        }
    }

    fn limit(&mut self, limit: Limit) {
        let key = format!("{}|{}|{}", limit.tool, limit.account, limit.window);
        let newer = self
            .limits
            .get(&key)
            .is_none_or(|old| limit.observed_at >= old.observed_at && *old != limit);
        if newer {
            self.limits.insert(key, limit);
            self.changed = true;
        }
    }

    fn unknown(&mut self, tool: &str, version: &str) {
        let found = format!("{tool}|{}", local::clean(version));
        self.changed |= self.unknown.insert(found);
    }

    /// The changed rows as the service keys them: per tool, session, subagent, model and
    /// hour. A session that changed its directory or account within an hour has several rows
    /// here; they are sent as their sum, under the project and account of the largest one that
    /// is in a repository.
    fn whole_rows(&self) -> Vec<(&str, Counts)> {
        // `account|tool|project|session|subagent|model|hour` without account and project.
        let service = |key: &str| -> String {
            let parts: Vec<&str> = key.split('|').collect();
            let kept = parts.iter().enumerate().filter(|(i, _)| *i != 0 && *i != 2);
            kept.map(|(_, p)| *p).collect::<Vec<_>>().join("|")
        };
        let changed: BTreeSet<String> = self.dirty.iter().map(|k| service(k)).collect();
        let size = |key: &str, c: &Counts| {
            let in_repository = key.split('|').nth(2).is_some_and(|p| !p.is_empty());
            (
                in_repository,
                c[INPUT] + c[CACHE_READ] + c[CACHE_WRITE] + c[OUTPUT],
            )
        };
        let mut sums: BTreeMap<String, (&str, (bool, i64), Counts)> = BTreeMap::new();
        for (key, counts) in &self.rows {
            let group = service(key);
            if !changed.contains(&group) {
                continue;
            }
            let sum = sums
                .entry(group)
                .or_insert((key, size(key, counts), [0; COUNTERS]));
            if size(key, counts) > sum.1 {
                (sum.0, sum.1) = (key, size(key, counts));
            }
            for (have, new) in sum.2.iter_mut().zip(counts) {
                *have += new;
            }
        }
        sums.into_values().map(|(key, _, c)| (key, c)).collect()
    }

    fn prune(&mut self, now: i64) {
        let from = (now - KEEP_SECS).div_euclid(DAY) * DAY;
        self.rows.retain(|key, _| hour_of(key) >= from);
        self.seen.retain(|_, (key, _)| hour_of(key) >= from);
        self.dirty.retain(|key| hour_of(key) >= from);
        self.files.retain(|path, _| Path::new(path).exists());
    }
}

pub struct Collector {
    places: Places,
    state: State,
}

enum Kind<'a> {
    Claude { account: &'a str, subagent: String },
    Codex,
}

/// Reads the complete lines of `path` that came since the last time.
fn read(state: &mut State, path: &Path, kind: &Kind, now: i64) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    let name = path.to_string_lossy().into_owned();
    let mut file = match state.files.remove(&name) {
        // A file that shrank was written anew.
        Some(f) if f.offset <= meta.len() => f,
        _ => FileState::default(),
    };
    let old = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        .is_some_and(|m| (m.as_secs() as i64) < now - KEEP_SECS);
    if file.offset < meta.len() && !old {
        lines(state, path, &mut file, kind);
    }
    state.files.insert(name, file);
}

fn lines(state: &mut State, path: &Path, file: &mut FileState, kind: &Kind) {
    let Ok(mut handle) = std::fs::File::open(path) else {
        return;
    };
    if handle.seek(SeekFrom::Start(file.offset)).is_err() {
        return;
    }
    let mut reader = BufReader::with_capacity(1 << 16, handle);
    let mut line = Vec::new();
    let mut since_pause = 0;
    loop {
        line.clear();
        let Ok(n) = reader.read_until(b'\n', &mut line) else {
            break;
        };
        // Half a line is read when the rest of it is there.
        if n == 0 || line.last() != Some(&b'\n') {
            break;
        }
        file.offset += n as u64;
        since_pause += n;
        // Low priority: a large log is read in steps.
        if since_pause > 8 << 20 {
            since_pause = 0;
            std::thread::sleep(Duration::from_millis(20));
        }
        let text = String::from_utf8_lossy(&line);
        match kind {
            Kind::Claude { account, subagent } => {
                claude::line(state, account, subagent, &mut file.project, &text)
            }
            Kind::Codex => codex::line(state, &mut file.thread, &text),
        }
    }
}

/// The limits `chappe statusline` left, for the accounts of the directories it saw them in.
fn status_limits(state: &mut State, places: &Places, accounts: &[(PathBuf, String)]) {
    let Ok(entries) = std::fs::read_dir(&places.limits) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(v) = local::json_file(&entry.path()) else {
            continue;
        };
        let dir = v["config_dir"].as_str().map(PathBuf::from);
        let Some((_, account)) = accounts.iter().find(|a| Some(&a.0) == dir.as_ref()) else {
            continue;
        };
        for window in ["five_hour", "seven_day"] {
            let (Some(used), Some(resets_at), Some(observed_at)) = (
                v[window]["used_percentage"].as_f64(),
                v[window]["resets_at"].as_i64(),
                v["observed_at"].as_i64(),
            ) else {
                continue;
            };
            state.limit(Limit {
                account: account.clone(),
                tool: "claude".into(),
                window: window.into(),
                used_permille: (used * 10.0).round() as i64,
                resets_at,
                observed_at,
            });
        }
    }
}

impl Collector {
    /// A collector with the state it saved; a state that cannot be read (also one of a version
    /// with fewer counters, so that the new ones are filled in) is started again
    /// (the service keeps the larger number of each row, so nothing counts twice).
    pub fn open(places: Places) -> Collector {
        let state = std::fs::read_to_string(&places.state)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Collector { places, state }
    }

    /// Reads what is new in every log.
    pub fn collect(&mut self, now: i64) {
        let mut accounts = Vec::new();
        for (dir, account_file) in &self.places.claude {
            let (account, plan) = local::claude_account(account_file);
            self.state.account("claude", &account, &plan);
            let mut files = Vec::new();
            local::logs(&dir.join("projects"), 3, &mut files);
            for path in files {
                let kind = Kind::Claude {
                    account: &account,
                    subagent: claude::subagent(&path),
                };
                read(&mut self.state, &path, &kind, now);
            }
            accounts.push((dir.clone(), account));
        }
        for dir in &self.places.codex {
            let mut files = Vec::new();
            local::logs(&dir.join("sessions"), 4, &mut files);
            for path in files {
                read(&mut self.state, &path, &Kind::Codex, now);
            }
        }
        status_limits(&mut self.state, &self.places, &accounts);
        self.state.prune(now);
    }

    /// The reports to send: what changed, the accounts hashed with the service's `salt`.
    pub fn reports(&self, salt: &str) -> Vec<Value> {
        let state = &self.state;
        if state.dirty.is_empty() && !state.changed {
            return Vec::new();
        }
        let hash = |account: &str| -> String {
            if account.is_empty() {
                return String::new();
            }
            let digest = Sha256::digest(format!("{salt}:{account}"));
            digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
        };
        let rows: Vec<Value> = state
            .whole_rows()
            .into_iter()
            .map(|(key, c)| {
                let mut part = key.split('|');
                let mut next = || part.next().unwrap_or_default();
                json!({
                    "account": hash(next()), "tool": next(), "project": next(),
                    "session": next(), "subagent": next(), "model": next(),
                    "at": hour_of(key),
                    "input": c[INPUT], "cache_read": c[CACHE_READ], "cache_write": c[CACHE_WRITE],
                    "output": c[OUTPUT], "calls": c[CALLS], "direct": c[DIRECT],
                    "cache_write_1h": c[CACHE_WRITE_1H], "direct_sub": c[DIRECT_SUB],
                })
            })
            .collect();
        let accounts: Vec<Value> = state
            .accounts
            .iter()
            .filter_map(|(key, plan)| {
                let (tool, account) = key.split_once('|')?;
                Some(json!({"account": hash(account), "tool": tool, "plan": plan}))
            })
            .collect();
        let limits: Vec<Value> = state
            .limits
            .values()
            .map(|l| {
                json!({"account": hash(&l.account), "tool": l.tool, "window": l.window,
                       "used_permille": l.used_permille, "resets_at": l.resets_at,
                       "observed_at": l.observed_at})
            })
            .collect();
        let unknown: Vec<Value> = state
            .unknown
            .iter()
            .filter_map(|key| {
                let (tool, version) = key.split_once('|')?;
                Some(json!({"tool": tool, "version": version}))
            })
            .collect();
        let first = json!({"version": 1, "accounts": accounts, "limits": limits,
                           "unknown": unknown, "rows": []});
        let mut reports = vec![first];
        for (i, chunk) in rows.chunks(CHUNK).enumerate() {
            if i == 0 {
                reports[0]["rows"] = json!(chunk);
            } else {
                reports.push(json!({"version": 1, "rows": chunk}));
            }
        }
        reports
    }

    /// The service took the reports.
    pub fn sent(&mut self) {
        self.state.dirty.clear();
        self.state.unknown.clear();
        self.state.changed = false;
    }

    pub fn save(&self) {
        if let Err(e) = places::write_private(&self.places.state, &self.state) {
            eprintln!("chappe-host: usage: cannot save the state: {e}");
        }
    }
}
