//! Whether a client or a daemon is older than the service, and how to update it.

/// `major.minor.patch` as numbers; none for anything else.
fn parts(version: &str) -> Option<[u64; 3]> {
    let mut it = version.split('.').map(|p| p.parse().ok());
    let out = [it.next()??, it.next()??, it.next()??];
    it.next().is_none().then_some(out)
}

/// What to do about `program` at `version`, older than this service; `os` is the machine's
/// system, when its daemon told.
pub fn stale(program: &str, version: &str, os: Option<&str>) -> Option<String> {
    let service = env!("CARGO_PKG_VERSION");
    if parts(version)? >= parts(service)? {
        return None;
    }
    let repo = "https://raw.githubusercontent.com/ansromanov/chappe/main";
    let command = match os {
        Some("windows") => format!("irm {repo}/install.ps1 | iex"),
        _ => format!("curl -fsSL {repo}/install.sh | sh"),
    };
    Some(if crate::i18n::ru() {
        format!(
            "{program} {version} старше сервиса ({service}): обновить командой `{command}` и перезапустить chappe-host"
        )
    } else {
        format!(
            "{program} {version} is older than the service ({service}): update with `{command}` and restart chappe-host"
        )
    })
}
