//! The connection settings: the URL from `CHAPPE_DB`, completed by the standard `PG*`
//! variables. Nothing here puts the URL or the password into a message: errors say what is
//! wrong with which part, and the log line names only the host.

use std::time::Duration;

use postgres::Config;
use postgres::config::{Host, SslMode};

/// How long a connection attempt may take unless the URL says (`connect_timeout`).
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The settings for `url`, with what it leaves out taken from `PGHOST`, `PGPORT`, `PGUSER`,
/// `PGPASSWORD`, `PGDATABASE` and `PGSSLMODE` (read through `env`). A URL that names a host
/// has a port too (5432 unless it says), so `PGPORT` counts only for a URL without a host.
/// TLS is refused for now.
pub(crate) fn settings(url: &str, env: impl Fn(&str) -> Option<String>) -> Result<Config, String> {
    let mut config: Config = url.parse().map_err(|e: postgres::Error| {
        scrub(
            &format!("the URL in CHAPPE_DB does not parse: {e}"),
            &secrets(url, &env),
        )
    })?;
    if config.get_hosts().is_empty()
        && let Some(hosts) = env("PGHOST")
    {
        for host in hosts.split(',').filter(|h| !h.is_empty()) {
            config.host(host);
        }
    }
    if config.get_ports().is_empty()
        && let Some(port) = env("PGPORT")
    {
        config.port(
            port.trim()
                .parse()
                .map_err(|_| "PGPORT is not a port number".to_string())?,
        );
    }
    if config.get_user().is_none()
        && let Some(user) = env("PGUSER")
    {
        config.user(&user);
    }
    if config.get_password().is_none()
        && let Some(password) = env("PGPASSWORD")
    {
        config.password(password);
    }
    if config.get_dbname().is_none()
        && let Some(db) = env("PGDATABASE")
    {
        config.dbname(&db);
    }
    if !url.contains("sslmode")
        && let Some(mode) = env("PGSSLMODE")
    {
        config.ssl_mode(match mode.trim() {
            "disable" => SslMode::Disable,
            "prefer" => SslMode::Prefer,
            "require" => SslMode::Require,
            _ => return Err("PGSSLMODE must be disable, prefer or require".into()),
        });
    }
    if !matches!(config.get_ssl_mode(), SslMode::Disable | SslMode::Prefer) {
        return Err(
            "TLS to PostgreSQL (sslmode=require) is not supported yet (#126); \
                    use sslmode=disable or prefer on a trusted network"
                .into(),
        );
    }
    if config.get_connect_timeout().is_none() {
        config.connect_timeout(CONNECT_TIMEOUT);
    }
    if config.get_application_name().is_none() {
        config.application_name("chappe-bus");
    }
    Ok(config)
}

/// What the log says about the database: "postgres" and the host, never the user, the
/// password or the rest of the URL.
pub(crate) fn describe(url: &str, env: impl Fn(&str) -> Option<String>) -> String {
    let Ok(config) = settings(url, env) else {
        return "postgres (settings not usable)".into();
    };
    let hosts: Vec<String> = config
        .get_hosts()
        .iter()
        .map(|h| match h {
            Host::Tcp(name) => name.clone(),
            #[cfg(unix)]
            Host::Unix(path) => path.display().to_string(),
        })
        .collect();
    if hosts.is_empty() {
        "postgres".into()
    } else {
        format!("postgres on {}", hosts.join(","))
    }
}

/// The values that must never appear in a message: the URL itself, the password in its user
/// part or its `password` parameter, and `PGPASSWORD`.
pub(crate) fn secrets(url: &str, env: &impl Fn(&str) -> Option<String>) -> Vec<String> {
    let mut out = vec![url.to_string()];
    if let Some((_, rest)) = url.split_once("://")
        && let Some((userinfo, _)) = rest.rsplit_once('@')
        && let Some((_, password)) = userinfo.split_once(':')
    {
        out.push(password.to_string());
        out.push(percent_decode(password));
    }
    for part in url.split(['?', '&', ' ']) {
        if let Some(password) = part.strip_prefix("password=") {
            let password = password.trim_matches('\'');
            out.push(password.to_string());
            out.push(percent_decode(password));
        }
    }
    out.extend(env("PGPASSWORD"));
    out.retain(|s| !s.is_empty());
    // The longest first, so that a secret inside another is not left half-replaced.
    out.sort_by_key(|s| std::cmp::Reverse(s.len()));
    out
}

/// `s` with its `%XX` escapes decoded (an escape that is not valid stays as it is): the form
/// in which a server may show a password that the URL holds encoded.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%')
            .then(|| s.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match escaped {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `text` with every secret replaced by `***`.
pub(crate) fn scrub(text: &str, secrets: &[String]) -> String {
    secrets
        .iter()
        .fold(text.to_string(), |t, s| t.replace(s.as_str(), "***"))
}
