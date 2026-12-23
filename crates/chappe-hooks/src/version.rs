//! Whether this client or the daemon of the machine is older than the service, and what the
//! service says of them.

use serde::Deserialize;

/// The version of this client, sent with every request.
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `major.minor.patch` as numbers; none for anything else.
fn parts(version: &str) -> Option<[u64; 3]> {
    let mut it = version.split('.').map(|p| p.parse().ok());
    let out = [it.next()??, it.next()??, it.next()??];
    it.next().is_none().then_some(out)
}

/// Whether `version` is older than `than`.
pub(crate) fn older(version: &str, than: &str) -> bool {
    matches!((parts(version), parts(than)), (Some(a), Some(b)) if a < b)
}

/// What to say about `program` at `version` when the service (`service`) is newer.
pub(crate) fn stale(program: &str, version: &str, service: Option<&str>) -> Option<String> {
    let service = service.filter(|s| older(version, s))?;
    let repo = "https://raw.githubusercontent.com/ansromanov/chappe/main";
    let command = if cfg!(windows) {
        format!("irm {repo}/install.ps1 | iex")
    } else {
        format!("curl -fsSL {repo}/install.sh | sh")
    };
    Some(format!(
        "{program} {version} is older than the service ({service}): update with `{command}` and restart chappe-host"
    ))
}

/// The lines of `chappe doctor`: this client and the daemon of the machine against the service.
pub(crate) fn findings(daemon: Option<&str>, service: Option<&str>) -> Vec<(&'static str, String)> {
    [
        ("version", stale("chappe", VERSION, service)),
        (
            "host daemon version",
            daemon.and_then(|v| stale("chappe-host", v, service)),
        ),
    ]
    .into_iter()
    .filter_map(|(what, line)| Some((what, line?)))
    .collect()
}

#[derive(Deserialize)]
pub(crate) struct WhoAmI {
    pub(crate) machine: String,
    pub(crate) tool: String,
    /// The version of the service; absent on one older than this.
    #[serde(default)]
    pub(crate) version: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct HostStatus {
    pub(crate) machine: String,
    /// The version the daemon reported.
    #[serde(default)]
    pub(crate) daemon_version: Option<String>,
    pub(crate) up: bool,
    pub(crate) last_poll_secs_ago: Option<i64>,
}
