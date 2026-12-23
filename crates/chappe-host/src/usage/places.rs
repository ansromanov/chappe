//! Where the logs are on this machine, and the daemon's own file.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::Serialize;

/// Where the logs are and where the daemon keeps what it has read.
#[derive(Clone, Debug)]
pub struct Places {
    /// Claude config directories, each with the file that names its account.
    pub claude: Vec<(PathBuf, PathBuf)>,
    pub codex: Vec<PathBuf>,
    /// Where `chappe statusline` leaves the limits it saw.
    pub limits: PathBuf,
    pub state: PathBuf,
}

impl Places {
    /// The places of this user: every Claude config directory (`~/.claude`,
    /// `CLAUDE_CONFIG_DIR`, `~/.claude-*`) and the Codex home. None without a home.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Option<Places> {
        let get = |k: &str| get(k).filter(|v| !v.is_empty());
        let home = PathBuf::from(get("HOME").or_else(|| get("USERPROFILE"))?);
        let default = home.join(".claude");
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&home)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".claude-"))
            .map(|e| e.path())
            .collect();
        dirs.extend(get("CLAUDE_CONFIG_DIR").map(PathBuf::from));
        dirs.push(default.clone());
        dirs.retain(|d| d.join("projects").is_dir());
        dirs.sort();
        dirs.dedup();
        let claude = dirs
            .into_iter()
            .map(|d| {
                let account = if d == default {
                    home.join(".claude.json")
                } else {
                    d.join(".claude.json")
                };
                (d, account)
            })
            .collect();
        let codex = get("CODEX_HOME").map_or_else(|| home.join(".codex"), PathBuf::from);
        let state = get("XDG_STATE_HOME")
            .or_else(|| get("LOCALAPPDATA"))
            .map_or_else(|| home.join(".local/state"), PathBuf::from)
            .join("chappe");
        Some(Places {
            claude,
            codex: vec![codex],
            limits: state.join("limits"),
            state: state.join("usage-state.json"),
        })
    }
}

/// Writes `value` to `path`, readable by its owner only, in one step.
pub(super) fn write_private(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let part = path.with_extension("part");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&part)?;
    file.write_all(&serde_json::to_vec(value)?)?;
    std::fs::rename(part, path)
}
