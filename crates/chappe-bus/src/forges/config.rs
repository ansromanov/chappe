//! The settings of the forges the service syncs with.

use std::net::SocketAddr;
use std::path::PathBuf;

use crate::repos::Mode;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubSettings {
    /// `CHAPPE_GITHUB_APP_DIR`: `app-id`, `private-key.pem` and `webhook-secret`, as
    /// `github-app create` writes them.
    pub dir: PathBuf,
    /// `CHAPPE_GITHUB_API_URL`.
    pub api: String,
    /// `CHAPPE_GITHUB_MODE=poll`: nothing reaches the service, so it asks for the deliveries.
    pub poll: bool,
}

impl GitHubSettings {
    /// One of the App's files, without the line end. An error names the file, never its text.
    pub fn read(&self, name: &str) -> Result<String, String> {
        read_secret("CHAPPE_GITHUB_APP_DIR", &self.dir.join(name))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GiteaSettings {
    pub url: String,
    pub token_file: PathBuf,
}

pub fn read_secret(variable: &str, path: &std::path::Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("{variable}: {}: {e}", path.display()))?;
    Ok(text.trim().to_string())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForgesConfig {
    /// `CHAPPE_REPOSITORIES`: `all` (default) or `opt-in`.
    pub repositories: Mode,
    /// `CHAPPE_HOOKS_LISTEN`: a listener that serves `/hooks/*` and nothing else.
    pub hooks_listen: Option<SocketAddr>,
    /// `CHAPPE_HOOKS_URL`: the address under which the forges reach the receiver.
    pub hooks_url: Option<String>,
    pub github: Option<GitHubSettings>,
    pub gitea: Option<GiteaSettings>,
}

impl ForgesConfig {
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<ForgesConfig, String> {
        let get = |name: &str| {
            get(name)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let url = |name: &str| get(name).map(|v| v.trim_end_matches('/').to_string());
        let repositories = match get("CHAPPE_REPOSITORIES").as_deref() {
            None | Some("all") => Mode::All,
            Some("opt-in") => Mode::OptIn,
            Some(v) => return Err(format!("CHAPPE_REPOSITORIES {v:?}: all or opt-in")),
        };
        let hooks_listen = get("CHAPPE_HOOKS_LISTEN")
            .map(|v| {
                v.parse()
                    .map_err(|e| format!("CHAPPE_HOOKS_LISTEN {v:?}: {e}"))
            })
            .transpose()?;
        let github = match get("CHAPPE_GITHUB_APP_DIR") {
            None => None,
            Some(dir) => Some(GitHubSettings {
                dir: dir.into(),
                api: url("CHAPPE_GITHUB_API_URL")
                    .unwrap_or_else(|| "https://api.github.com".into()),
                poll: match get("CHAPPE_GITHUB_MODE").as_deref() {
                    None | Some("webhook") => false,
                    Some("poll") => true,
                    Some(v) => {
                        return Err(format!("CHAPPE_GITHUB_MODE {v:?}: webhook or poll"));
                    }
                },
            }),
        };
        let hooks_url = url("CHAPPE_HOOKS_URL");
        let gitea = match url("CHAPPE_GITEA_URL") {
            None => None,
            Some(gitea_url) => {
                let token_file = get("CHAPPE_GITEA_TOKEN_FILE")
                    .ok_or("CHAPPE_GITEA_URL needs CHAPPE_GITEA_TOKEN_FILE")?;
                if hooks_url.is_none() {
                    return Err("CHAPPE_GITEA_URL needs CHAPPE_HOOKS_URL".into());
                }
                Some(GiteaSettings {
                    url: gitea_url,
                    token_file: token_file.into(),
                })
            }
        };
        Ok(ForgesConfig {
            repositories,
            hooks_listen,
            hooks_url,
            github,
            gitea,
        })
    }
}

#[cfg(test)]
mod tests;
