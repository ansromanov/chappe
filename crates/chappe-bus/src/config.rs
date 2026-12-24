//! Settings, all from environment variables.

use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

use crate::forges::config::ForgesConfig;
use crate::policy::{EPHEMERAL_TTL, Policy, RETENTION, WAKES_PER_HOUR};

pub struct Config {
    pub listen: SocketAddr,
    /// `CHAPPE_DB`: a SQLite file, or a PostgreSQL URL.
    pub db: Database,
    /// Directory with one token file per machine and tool. Unset: no agent
    /// can authenticate (useful for a local run of the page only).
    pub tokens_dir: Option<PathBuf>,
    /// Projects to create at start; `all` is always there. Others appear when
    /// the first session registers in them.
    pub projects: Vec<String>,
    /// The secret of the forge webhooks (`CHAPPE_WEBHOOK_SECRET`, or the
    /// file in `CHAPPE_WEBHOOK_SECRET_FILE`), the same for Gitea, GitHub and
    /// GitLab. Unset: `/hooks/*` is off.
    pub webhook_secret: Option<String>,
    /// The address of the forge's web pages (`CHAPPE_FORGE_URL`), for links to
    /// issues. Unset: issues are shown as plain text.
    pub forge_url: Option<String>,
    /// Tools whose tokens may register a `steward` session, a bot that follows
    /// pull requests (`CHAPPE_STEWARD_TOOLS=lineworker`). Empty: nobody can.
    pub steward_tools: Vec<String>,
    /// Where `/metrics` is served (`CHAPPE_METRICS_LISTEN`), a port of its own that the ingress
    /// does not point at. Unset: no metrics are served.
    pub metrics_listen: Option<SocketAddr>,
    /// Days without a message after which the page folds a project away as quiet, and a
    /// session without a signal behind "Show inactive" (`CHAPPE_QUIET_DAYS`), in seconds.
    /// Unset, zero or not a whole number: seven days.
    pub quiet_after_secs: i64,
    /// `CHAPPE_USAGE=on`: the host daemons report usage statistics. Off by default.
    pub usage: bool,
    /// `CHAPPE_USAGE_FILE`: prices and account labels (JSON), read when they are needed.
    pub usage_file: Option<PathBuf>,
    /// Machines the operator expects (`CHAPPE_EXPECTED_MACHINES=host-a,host-b`): one with no
    /// token and no signal is listed on the Hosts page as never joined. Empty: none.
    pub expected_machines: Vec<String>,
    /// How long messages are kept (`CHAPPE_RETENTION`: `48h`, `7d`; `0` keeps them all), in
    /// seconds. Older ones are deleted by the service's periodic tick, their numbers kept
    /// for `/stats` and `/metrics`. Unset: 14 days.
    pub retention_secs: i64,
    /// How long an ephemeral session (a headless run) stays after its last signal
    /// (`CHAPPE_EPHEMERAL_TTL`: `30m`, `2h`), in seconds. Unset: 30 minutes.
    pub ephemeral_ttl_secs: i64,
    /// Wakes of one session in an hour (`CHAPPE_WAKES_PER_HOUR`). Answers are exempt.
    /// Unset: two.
    pub wakes_per_hour: i64,
    /// Projects that are tests (`CHAPPE_TEST_PROJECTS=probe,demo-*`): the pages and the
    /// statistics leave them out. Empty: none.
    pub test_projects: crate::dash::TestProjects,
    /// `CHAPPE_LANGUAGE`: the language of the new pages; `auto` follows the browser.
    pub language: crate::dash::Language,
    /// The policy as the environment sets it, the base of the policy file.
    pub policy: Policy,
    /// `CHAPPE_POLICY_FILE`: the policy file (JSON), re-read when it changes.
    pub policy_file: Option<PathBuf>,
    /// The forges the service syncs with.
    pub forges: ForgesConfig,
}

impl Config {
    pub fn from_env() -> Result<Config, String> {
        Config::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Config, String> {
        let listen = get("CHAPPE_LISTEN").unwrap_or_else(|| "0.0.0.0:8080".into());
        let listen = listen
            .parse()
            .map_err(|e| format!("CHAPPE_LISTEN {listen:?}: {e}"))?;
        let projects = get("CHAPPE_PROJECTS").unwrap_or_else(|| "all".into());
        Ok(Config {
            listen,
            db: Database::parse(&get("CHAPPE_DB").unwrap_or_else(|| "chappe-bus.db".into()))?,
            tokens_dir: get("CHAPPE_TOKENS_DIR").map(PathBuf::from),
            projects: parse_projects(&projects)?,
            webhook_secret: webhook_secret(&get)?,
            forge_url: get("CHAPPE_FORGE_URL").filter(|u| !u.trim().is_empty()),
            steward_tools: parse_tools(&get("CHAPPE_STEWARD_TOOLS").unwrap_or_default())?,
            metrics_listen: match get("CHAPPE_METRICS_LISTEN").filter(|v| !v.trim().is_empty()) {
                None => None,
                Some(v) => Some(
                    v.trim()
                        .parse()
                        .map_err(|e| format!("CHAPPE_METRICS_LISTEN {v:?}: {e}"))?,
                ),
            },
            quiet_after_secs: quiet_after_secs(get("CHAPPE_QUIET_DAYS").as_deref()),
            usage: match get("CHAPPE_USAGE").as_deref().map(str::trim) {
                None | Some("" | "off") => false,
                Some("on") => true,
                Some(v) => return Err(format!("CHAPPE_USAGE {v:?}: on or off")),
            },
            usage_file: get("CHAPPE_USAGE_FILE")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            expected_machines: parse_machines(
                &get("CHAPPE_EXPECTED_MACHINES").unwrap_or_default(),
            )?,
            retention_secs: retention_secs(get("CHAPPE_RETENTION").as_deref())?,
            ephemeral_ttl_secs: ephemeral_ttl_secs(get("CHAPPE_EPHEMERAL_TTL").as_deref())?,
            wakes_per_hour: wakes_per_hour(get("CHAPPE_WAKES_PER_HOUR").as_deref())?,
            test_projects: crate::dash::TestProjects::parse(
                &get("CHAPPE_TEST_PROJECTS").unwrap_or_default(),
            )?,
            language: crate::dash::Language::parse(get("CHAPPE_LANGUAGE").as_deref())?,
            policy: policy_env(&get)?,
            policy_file: get("CHAPPE_POLICY_FILE")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            forges: ForgesConfig::from_lookup(&get)?,
        })
    }
}

fn default_of(name: &str) -> i64 {
    Policy::default().global(name)
}

/// The settings of the policy that the environment sets.
fn policy_env(get: &impl Fn(&str) -> Option<String>) -> Result<Policy, String> {
    let set = |k: &str| get(k).filter(|v| !v.trim().is_empty());
    let mut values = Vec::new();
    if let Some(v) = set("CHAPPE_WAKES_PER_HOUR") {
        values.push((
            WAKES_PER_HOUR,
            wakes_per_hour(Some(&v))?,
            "CHAPPE_WAKES_PER_HOUR",
        ));
    }
    if let Some(v) = set("CHAPPE_RETENTION") {
        values.push((RETENTION, retention_secs(Some(&v))?, "CHAPPE_RETENTION"));
    }
    if let Some(v) = set("CHAPPE_EPHEMERAL_TTL") {
        values.push((
            EPHEMERAL_TTL,
            ephemeral_ttl_secs(Some(&v))?,
            "CHAPPE_EPHEMERAL_TTL",
        ));
    }
    Ok(Policy::with_env(&values))
}

/// `CHAPPE_WAKES_PER_HOUR`: a whole number, at least 1. Unset or empty: the default.
fn wakes_per_hour(value: Option<&str>) -> Result<i64, String> {
    let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(default_of(crate::policy::WAKES_PER_HOUR));
    };
    v.parse::<i64>().ok().filter(|n| *n > 0).ok_or_else(|| {
        format!("CHAPPE_WAKES_PER_HOUR {v:?}: expected a whole number of at least 1")
    })
}

/// `CHAPPE_EPHEMERAL_TTL` in seconds: a whole number of minutes (`30m`) or hours (`2h`).
/// Unset or empty: 30 minutes. Anything else is refused.
fn ephemeral_ttl_secs(value: Option<&str>) -> Result<i64, String> {
    let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(default_of(EPHEMERAL_TTL));
    };
    let bad =
        || format!("CHAPPE_EPHEMERAL_TTL {v:?}: expected a number of minutes (30m) or hours (2h)");
    let (digits, unit) = match (v.strip_suffix('m'), v.strip_suffix('h')) {
        (Some(d), _) => (d, 60),
        (_, Some(d)) => (d, 3_600),
        _ => return Err(bad()),
    };
    digits
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .and_then(|n| n.checked_mul(unit))
        .ok_or_else(bad)
}

/// `CHAPPE_RETENTION` in seconds: a whole number of hours (`48h`) or days (`7d`); `0` is off.
/// Unset or empty: 14 days. Anything else is refused, so a typo does not change what is deleted.
fn retention_secs(value: Option<&str>) -> Result<i64, String> {
    let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(default_of(RETENTION));
    };
    let bad =
        || format!("CHAPPE_RETENTION {v:?}: expected 0, or a number of hours (48h) or days (7d)");
    if v == "0" {
        return Ok(0);
    }
    let (digits, unit) = match (v.strip_suffix('h'), v.strip_suffix('d')) {
        (Some(d), _) => (d, 3_600),
        (_, Some(d)) => (d, 86_400),
        _ => return Err(bad()),
    };
    digits
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .and_then(|n| n.checked_mul(unit))
        .ok_or_else(bad)
}

/// Where the data is: `CHAPPE_DB`.
pub enum Database {
    /// A SQLite file (the default).
    Sqlite(PathBuf),
    /// A PostgreSQL database.
    Postgres(PostgresUrl),
}

/// A PostgreSQL URL. It may hold a password, so it is never shown: `Debug` hides it and
/// [`Database::describe`] names only the host.
pub struct PostgresUrl(String);

impl PostgresUrl {
    /// The URL itself, for the connection only.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for PostgresUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PostgresUrl(***)")
    }
}

impl Database {
    /// A value starting with `postgres://` or `postgresql://` is PostgreSQL; anything else is
    /// a SQLite path. A value that looks like a PostgreSQL URL but is not written as one is
    /// refused rather than taken for a file name.
    pub fn parse(value: &str) -> Result<Database, String> {
        if value.starts_with("postgres://") || value.starts_with("postgresql://") {
            return Ok(Database::Postgres(PostgresUrl(value.to_string())));
        }
        let lower = value.trim_start().to_ascii_lowercase();
        if lower.starts_with("postgres:") || lower.starts_with("postgresql:") {
            // Not the value itself: it may hold a password.
            return Err(
                "CHAPPE_DB looks like a PostgreSQL URL but does not start with postgres:// or \
                 postgresql://"
                    .into(),
            );
        }
        Ok(Database::Sqlite(value.into()))
    }

    /// What the log says: the SQLite path, or "postgres" and the host.
    pub fn describe(&self) -> String {
        match self {
            Database::Sqlite(path) => path.display().to_string(),
            Database::Postgres(url) => {
                crate::storage::describe_postgres(url.expose(), |k| std::env::var(k).ok())
            }
        }
    }
}

/// `CHAPPE_QUIET_DAYS` in seconds; anything but a positive whole number of days is the default.
fn quiet_after_secs(days: Option<&str>) -> i64 {
    days.and_then(|d| d.trim().parse::<i64>().ok())
        .filter(|d| *d > 0)
        .and_then(|d| d.checked_mul(86_400))
        .unwrap_or(crate::nav_view::DEFAULT_QUIET_AFTER_SECS)
}

fn webhook_secret(get: &impl Fn(&str) -> Option<String>) -> Result<Option<String>, String> {
    let secret = match (
        get("CHAPPE_WEBHOOK_SECRET"),
        get("CHAPPE_WEBHOOK_SECRET_FILE"),
    ) {
        (Some(s), _) => s,
        (None, Some(file)) => std::fs::read_to_string(&file)
            .map_err(|e| format!("CHAPPE_WEBHOOK_SECRET_FILE {file}: {e}"))?,
        (None, None) => return Ok(None),
    };
    let secret = secret.trim().to_string();
    if secret.len() < 16 {
        return Err("the webhook secret is shorter than 16 characters".into());
    }
    Ok(Some(secret))
}

fn valid_project(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// `lineworker,other`: tool names as in the token file names (`<machine>.<tool>`).
/// The host daemon's tool cannot be a steward.
fn parse_tools(list: &str) -> Result<Vec<String>, String> {
    let mut tools: Vec<String> = Vec::new();
    for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        if crate::auth::parse_name(&format!("m.{name}")).is_none() || name == "host" {
            return Err(format!("CHAPPE_STEWARD_TOOLS: bad tool name {name:?}"));
        }
        if !tools.iter().any(|t| t == name) {
            tools.push(name.to_string());
        }
    }
    Ok(tools)
}

/// `host-a,host-b`: machine names as in the token file names (`<machine>.<tool>`), in lower
/// case; listed twice counts once.
fn parse_machines(list: &str) -> Result<Vec<String>, String> {
    let mut machines: Vec<String> = Vec::new();
    for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        let name = name.to_ascii_lowercase();
        if crate::auth::parse_name(&format!("{name}.t")).is_none() {
            return Err(format!(
                "CHAPPE_EXPECTED_MACHINES: bad machine name {name:?}"
            ));
        }
        if !machines.contains(&name) {
            machines.push(name);
        }
    }
    Ok(machines)
}

/// `all,demo`; `all` is always present.
fn parse_projects(list: &str) -> Result<Vec<String>, String> {
    let mut rooms = vec!["all".to_string()];
    for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        if !valid_project(name) {
            return Err(format!("CHAPPE_PROJECTS: bad project name {name:?}"));
        }
        if !rooms.iter().any(|r| r == name) {
            rooms.push(name.to_string());
        }
    }
    Ok(rooms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(pairs: &'static [(&str, &str)]) -> Result<Config, String> {
        Config::from_lookup(|k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        })
    }

    #[test]
    fn defaults() {
        let c = config(&[]).unwrap();
        assert_eq!(c.listen.to_string(), "0.0.0.0:8080");
        assert_eq!(c.projects, ["all"]);
        assert!(c.tokens_dir.is_none());
        assert!(c.webhook_secret.is_none(), "the webhook is off by default");
        assert!(c.steward_tools.is_empty(), "nobody is a steward by default");
    }

    #[test]
    fn metrics_have_a_port_of_their_own_and_are_off_without_it() {
        assert!(config(&[]).unwrap().metrics_listen.is_none());
        assert!(
            config(&[("CHAPPE_METRICS_LISTEN", " ")])
                .unwrap()
                .metrics_listen
                .is_none()
        );
        let c = config(&[("CHAPPE_METRICS_LISTEN", "0.0.0.0:9090")]).unwrap();
        assert_eq!(c.metrics_listen.unwrap().to_string(), "0.0.0.0:9090");
        let bad = config(&[("CHAPPE_METRICS_LISTEN", "nine thousand")])
            .err()
            .unwrap();
        assert!(bad.contains("CHAPPE_METRICS_LISTEN"), "{bad}");
    }

    #[test]
    fn the_webhook_secret_comes_from_the_environment_or_a_file_and_is_checked() {
        let c = config(&[("CHAPPE_WEBHOOK_SECRET", " 0123456789abcdef0123 \n")]).unwrap();
        assert_eq!(c.webhook_secret.as_deref(), Some("0123456789abcdef0123"));
        let dir = std::env::temp_dir().join(format!("bus-secret-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("secret");
        std::fs::write(&file, "from-the-file-0123456789\n").unwrap();
        let file = file.display().to_string();
        let c = Config::from_lookup(|k| (k == "CHAPPE_WEBHOOK_SECRET_FILE").then(|| file.clone()))
            .unwrap();
        assert_eq!(
            c.webhook_secret.as_deref(),
            Some("from-the-file-0123456789")
        );
        assert!(config(&[("CHAPPE_WEBHOOK_SECRET", "short")]).is_err());
        assert!(config(&[("CHAPPE_WEBHOOK_SECRET_FILE", "/nonexistent/secret")]).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_database_is_a_sqlite_path_unless_it_is_a_postgres_url() {
        let path = |c: Config| match c.db {
            Database::Sqlite(p) => p,
            Database::Postgres(_) => panic!("not a path"),
        };
        assert_eq!(path(config(&[]).unwrap()), PathBuf::from("chappe-bus.db"));
        assert_eq!(
            path(config(&[("CHAPPE_DB", "/data/bus.db")]).unwrap()),
            PathBuf::from("/data/bus.db")
        );
        for url in ["postgres://db.example/bus", "postgresql://db.example/bus"] {
            match Database::parse(url).unwrap() {
                Database::Postgres(u) => assert_eq!(u.expose(), url),
                Database::Sqlite(_) => panic!("{url} is PostgreSQL"),
            }
        }
    }

    #[test]
    fn a_misspelt_postgres_url_is_refused_without_echoing_it() {
        for url in [
            "postgres:/db.example/bus".to_string(),
            format!("{}://u:{}@db.example/bus", "PostgreSQL", "pw-made-up"),
        ] {
            let err = Database::parse(&url).err().unwrap();
            assert!(err.contains("postgres://"), "{err}");
            assert!(
                !err.contains("pw-made-up") && !err.contains("db.example"),
                "{err}"
            );
        }
    }

    #[test]
    fn a_postgres_url_is_never_shown() {
        // The scheme apart, so that no URL with a password sits in the source.
        let url = format!(
            "{}://alice:{}@db.example:5432/bus",
            "postgres", "pw-made-up"
        );
        let db = Database::parse(&url).unwrap();
        let Database::Postgres(u) = &db else {
            panic!("PostgreSQL")
        };
        assert_eq!(format!("{u:?}"), "PostgresUrl(***)");
        let shown = db.describe();
        assert_eq!(shown, "postgres on db.example");
    }

    #[test]
    fn all_is_always_first_and_not_duplicated() {
        let c = config(&[("CHAPPE_PROJECTS", "demo, all ,extra,extra")]).unwrap();
        assert_eq!(c.projects, ["all", "demo", "extra"]);
    }

    #[test]
    fn steward_tools_are_tool_names() {
        let c = config(&[("CHAPPE_STEWARD_TOOLS", " lineworker, other ,lineworker")]).unwrap();
        assert_eq!(c.steward_tools, ["lineworker", "other"]);
        for bad in ["Line Worker", "a.b", "host"] {
            let c = Config::from_lookup(|k| (k == "CHAPPE_STEWARD_TOOLS").then(|| bad.to_string()));
            assert!(c.is_err(), "{bad}");
        }
    }

    #[test]
    fn the_wake_budget_comes_from_config() {
        assert_eq!(config(&[]).unwrap().wakes_per_hour, 2);
        let c = config(&[("CHAPPE_WAKES_PER_HOUR", " 5 ")]).unwrap();
        assert_eq!(c.wakes_per_hour, 5);
        for bad in ["0", "-1", "two", "1.5"] {
            let c =
                Config::from_lookup(|k| (k == "CHAPPE_WAKES_PER_HOUR").then(|| bad.to_string()));
            assert!(c.is_err(), "{bad}");
        }
    }

    #[test]
    fn expected_machines_are_machine_names_and_off_by_default() {
        assert!(config(&[]).unwrap().expected_machines.is_empty());
        let c = config(&[("CHAPPE_EXPECTED_MACHINES", " host-a, Host-B ,,host-a ")]).unwrap();
        assert_eq!(c.expected_machines, ["host-a", "host-b"]);
        for bad in ["host a", "a.b", "-a", "host-a,/x"] {
            let c =
                Config::from_lookup(|k| (k == "CHAPPE_EXPECTED_MACHINES").then(|| bad.to_string()));
            let err = c.err().unwrap_or_default();
            assert!(err.contains("CHAPPE_EXPECTED_MACHINES"), "{bad}: {err}");
        }
    }

    #[test]
    fn quiet_days_default_to_seven_and_ignore_what_is_not_a_positive_number() {
        let week = 7 * 86_400;
        assert_eq!(config(&[]).unwrap().quiet_after_secs, week);
        assert_eq!(
            config(&[("CHAPPE_QUIET_DAYS", " 3 ")])
                .unwrap()
                .quiet_after_secs,
            3 * 86_400
        );
        for bad in ["0", "-2", "soon", "1.5", "", "99999999999999999"] {
            let c = Config::from_lookup(|k| (k == "CHAPPE_QUIET_DAYS").then(|| bad.to_string()));
            assert_eq!(c.unwrap().quiet_after_secs, week, "{bad}");
        }
    }

    #[test]
    fn retention_defaults_to_two_weeks_and_takes_hours_days_or_zero() {
        let hours = |h: i64| h * 3_600;
        assert_eq!(config(&[]).unwrap().retention_secs, hours(14 * 24));
        let with = |v: &str| {
            Config::from_lookup(|k| (k == "CHAPPE_RETENTION").then(|| v.to_string()))
                .unwrap()
                .retention_secs
        };
        assert_eq!(with("12h"), hours(12));
        assert_eq!(with(" 7d "), hours(7 * 24));
        assert_eq!(with("0"), 0, "off");
        assert_eq!(with(""), hours(14 * 24), "empty is unset");
    }

    #[test]
    fn a_bad_retention_is_refused_not_guessed() {
        for bad in [
            "soon",
            "48",
            "-1h",
            "0h",
            "1.5d",
            "h",
            "99999999999999999d",
            "2w",
        ] {
            let c = Config::from_lookup(|k| (k == "CHAPPE_RETENTION").then(|| bad.to_string()));
            let err = c.err().unwrap_or_default();
            assert!(err.contains("CHAPPE_RETENTION"), "{bad}: {err}");
        }
    }

    #[test]
    fn the_ephemeral_ttl_defaults_to_half_an_hour_and_takes_minutes_or_hours() {
        let with = |v: &str| {
            Config::from_lookup(|k| (k == "CHAPPE_EPHEMERAL_TTL").then(|| v.to_string()))
                .map(|c| c.ephemeral_ttl_secs)
        };
        assert_eq!(config(&[]).unwrap().ephemeral_ttl_secs, 30 * 60);
        assert_eq!(with("15m"), Ok(15 * 60));
        assert_eq!(with(" 2h "), Ok(2 * 3_600));
        assert_eq!(with(""), Ok(30 * 60), "empty is unset");
        for bad in ["0m", "30", "-5m", "1.5h", "2d", "m"] {
            let err = with(bad).err().unwrap_or_default();
            assert!(err.contains("CHAPPE_EPHEMERAL_TTL"), "{bad}: {err}");
        }
    }

    #[test]
    fn test_projects_and_the_language_are_settings_with_clear_errors() {
        let c = config(&[]).unwrap();
        assert!(!c.test_projects.is_test("demo"));
        assert_eq!(c.language, crate::dash::Language::Auto);
        let c = config(&[
            ("CHAPPE_TEST_PROJECTS", "probe, tmp-*"),
            ("CHAPPE_LANGUAGE", "ru"),
        ])
        .unwrap();
        assert!(c.test_projects.is_test("probe") && c.test_projects.is_test("tmp-1"));
        assert!(!c.test_projects.is_test("probes"));
        assert_eq!(c.language, crate::dash::Language::Ru);
        let err = config(&[("CHAPPE_LANGUAGE", "fr")]).err().unwrap();
        assert!(err.contains("CHAPPE_LANGUAGE"), "{err}");
        let err = config(&[("CHAPPE_TEST_PROJECTS", "a/b")]).err().unwrap();
        assert!(err.contains("CHAPPE_TEST_PROJECTS"), "{err}");
    }

    #[test]
    fn rejects_bad_values() {
        assert!(config(&[("CHAPPE_PROJECTS", "Bad Project")]).is_err());
        assert!(config(&[("CHAPPE_PROJECTS", "a/b")]).is_err());
        assert!(config(&[("CHAPPE_LISTEN", "nope")]).is_err());
    }
}
