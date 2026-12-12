//! The connection settings: the URL from `CHAPPE_DB`, completed by the standard `PG*`
//! variables. Nothing here puts the URL or the password into a message: errors say what is
//! wrong with which part, and the log line names only the host.

use std::path::PathBuf;
use std::time::Duration;

use postgres::Config;
use postgres::config::{Host, SslMode};

/// How long a connection attempt may take unless the URL says (`connect_timeout`).
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// How long sent data may stay unacknowledged before the connection is dropped.
pub(crate) const DEAD_PEER_AFTER: Duration = Duration::from_secs(60);
/// The idle time before the first keepalive probe, and the client library's own default.
const KEEPALIVE_IDLE: Duration = Duration::from_secs(30);
const DEFAULT_KEEPALIVE_IDLE: Duration = Duration::from_secs(2 * 60 * 60);

/// The settings for `url`, with what it leaves out taken from `PGHOST`, `PGPORT`, `PGUSER`,
/// `PGPASSWORD`, `PGDATABASE` and `PGSSLMODE` (read through `env`). A URL that names a host
/// has a port too (5432 unless it says), so `PGPORT` counts only for a URL without a host.
/// The TLS settings the client library does not know are read by [`tls`].
pub(crate) fn settings(url: &str, env: impl Fn(&str) -> Option<String>) -> Result<Config, String> {
    let tls = tls(url, &env)?;
    let mut config: Config = split_tls(url).0.parse().map_err(|e: postgres::Error| {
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
    config.ssl_mode(tls.mode.wire());
    if config.get_connect_timeout().is_none() {
        config.connect_timeout(CONNECT_TIMEOUT);
    }
    if config.get_application_name().is_none() {
        config.application_name("chappe-bus");
    }
    // A half-open connection (the host gone without a reset) must fail in about a minute, not
    // after the operating system's two hours, because one stuck query holds the single
    // connection and so every request. What the URL sets is kept.
    if config.get_tcp_user_timeout().is_none() {
        config.tcp_user_timeout(DEAD_PEER_AFTER);
    }
    if config.get_keepalives_idle() == DEFAULT_KEEPALIVE_IDLE {
        config.keepalives_idle(KEEPALIVE_IDLE);
    }
    Ok(config)
}

/// `sslmode` as libpq knows it (except `allow`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Plain text.
    Disable,
    /// TLS when the server offers it, plain text otherwise; the certificate is not checked.
    Prefer,
    /// TLS or no connection; the certificate is checked only with `sslrootcert` (as
    /// `VerifyCa`).
    Require,
    /// TLS, with a certificate signed by a trusted authority, for any name.
    VerifyCa,
    /// TLS, with a certificate signed by a trusted authority, for the host connected to.
    VerifyFull,
}

impl Mode {
    fn parse(s: &str) -> Option<Mode> {
        Some(match s.trim() {
            "disable" => Mode::Disable,
            "prefer" => Mode::Prefer,
            "require" => Mode::Require,
            "verify-ca" => Mode::VerifyCa,
            "verify-full" => Mode::VerifyFull,
            _ => return None,
        })
    }

    /// What the client library is told: it knows only whether TLS is tried or required.
    fn wire(self) -> SslMode {
        match self {
            Mode::Disable => SslMode::Disable,
            Mode::Prefer => SslMode::Prefer,
            Mode::Require | Mode::VerifyCa | Mode::VerifyFull => SslMode::Require,
        }
    }
}

/// What of the server's certificate is checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verify {
    /// Nothing: the connection is encrypted, but anyone in the middle can answer.
    Nothing,
    /// That a trusted authority signed it.
    Chain,
    /// That a trusted authority signed it, for the host connected to.
    Full,
}

/// The TLS settings: the mode and the file of trusted authorities (`sslrootcert`, else the
/// built-in Mozilla roots).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Tls {
    pub(crate) mode: Mode,
    pub(crate) root_cert: Option<PathBuf>,
}

impl Tls {
    pub(crate) fn verify(&self) -> Verify {
        match self.mode {
            Mode::Disable | Mode::Prefer => Verify::Nothing,
            Mode::Require if self.root_cert.is_none() => Verify::Nothing,
            Mode::Require | Mode::VerifyCa => Verify::Chain,
            Mode::VerifyFull => Verify::Full,
        }
    }
}

const MODES: &str = "disable, prefer, require, verify-ca or verify-full";

/// The TLS settings of `url`: its `sslmode` and `sslrootcert`, else `PGSSLMODE` and
/// `PGSSLROOTCERT`; `prefer` when nothing says, as in libpq. `sslrootcert=system` means the
/// built-in roots.
pub(crate) fn tls(url: &str, env: impl Fn(&str) -> Option<String>) -> Result<Tls, String> {
    let (_, mode, root_cert) = split_tls(url);
    let mode = match (mode, env("PGSSLMODE")) {
        (Some(m), _) => Mode::parse(&m).ok_or(format!("sslmode must be {MODES}"))?,
        (None, Some(m)) => Mode::parse(&m).ok_or(format!("PGSSLMODE must be {MODES}"))?,
        (None, None) => Mode::Prefer,
    };
    let root_cert = root_cert
        .or_else(|| env("PGSSLROOTCERT"))
        .filter(|p| !p.trim().is_empty() && p.trim() != "system")
        .map(PathBuf::from);
    Ok(Tls { mode, root_cert })
}

/// `url` without `sslmode` and `sslrootcert`, which the client library refuses (it knows
/// fewer modes and no root file), and their values. Both forms: a URL with a query, and
/// `key=value` words.
fn split_tls(url: &str) -> (String, Option<String>, Option<String>) {
    let (mut mode, mut root) = (None, None);
    let mut take = |key: &str, value: &str| -> bool {
        match key {
            "sslmode" => mode = Some(value.to_string()),
            "sslrootcert" => root = Some(value.to_string()),
            _ => return false,
        }
        true
    };
    let rest = if url.contains("://") {
        match url.split_once('?') {
            Some((head, query)) => {
                let kept: Vec<&str> = query
                    .split('&')
                    .filter(|p| {
                        let (k, v) = p.split_once('=').unwrap_or((p, ""));
                        !take(k, &percent_decode(v))
                    })
                    .collect();
                if kept.is_empty() {
                    head.to_string()
                } else {
                    format!("{head}?{}", kept.join("&"))
                }
            }
            None => url.to_string(),
        }
    } else {
        let mut rest = url.to_string();
        for word in url.split_whitespace() {
            if let Some((k, v)) = word.split_once('=')
                && take(k, v.trim_matches('\''))
            {
                rest = rest.replacen(word, "", 1);
            }
        }
        rest
    };
    (rest, mode, root)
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
