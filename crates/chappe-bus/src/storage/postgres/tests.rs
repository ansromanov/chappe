//! Tests of the PostgreSQL backend that need no server: the settings, what is shown of them,
//! and the errors. The tests against a server are in `tests/server.rs`.

use super::connect::{describe, scrub, secrets, settings};
use super::*;
use postgres::config::{Host, SslMode};

pub(in crate::storage) mod server;

/// A made-up password, put together at run time so that no URL with a password sits in the
/// source.
fn password() -> String {
    ["made", "up", "pw"].join("-")
}

/// A PostgreSQL URL for user alice with the made-up password, ending in `rest`; put together
/// at run time for the same reason.
fn url_with_password(rest: &str) -> String {
    format!("{}://alice:{}@{rest}", "postgres", password())
}

fn no_env(_: &str) -> Option<String> {
    None
}

fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
    |k| {
        pairs
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.to_string())
    }
}

#[test]
fn the_url_gives_the_settings() {
    let url = url_with_password("db.example:6543/bus?application_name=probe");
    let c = settings(&url, no_env).unwrap();
    assert_eq!(c.get_hosts(), [Host::Tcp("db.example".into())]);
    assert_eq!(c.get_ports(), [6543]);
    assert_eq!(c.get_user(), Some("alice"));
    assert_eq!(c.get_password(), Some(password().as_bytes()));
    assert_eq!(c.get_dbname(), Some("bus"));
    assert_eq!(c.get_application_name(), Some("probe"));
}

#[test]
fn the_pg_variables_fill_what_the_url_leaves_out() {
    let vars = env(&[
        ("PGHOST", "db.example"),
        ("PGPORT", "6543"),
        ("PGUSER", "bob"),
        ("PGPASSWORD", "from-the-env"),
        ("PGDATABASE", "bus"),
    ]);
    let c = settings("postgres://", &vars).unwrap();
    assert_eq!(c.get_hosts(), [Host::Tcp("db.example".into())]);
    assert_eq!(c.get_ports(), [6543]);
    assert_eq!(c.get_user(), Some("bob"));
    assert_eq!(c.get_password(), Some(&b"from-the-env"[..]));
    assert_eq!(c.get_dbname(), Some("bus"));
    assert_eq!(c.get_application_name(), Some("chappe-bus"));
    assert_eq!(c.get_connect_timeout(), Some(&connect::CONNECT_TIMEOUT));

    let c = settings("postgresql://carol@other.example:5432/main", &vars).unwrap();
    assert_eq!(c.get_hosts(), [Host::Tcp("other.example".into())]);
    assert_eq!(c.get_ports(), [5432]);
    assert_eq!(c.get_user(), Some("carol"));
    assert_eq!(c.get_dbname(), Some("main"));
    assert_eq!(
        c.get_password(),
        Some(&b"from-the-env"[..]),
        "the URL has none"
    );
}

#[test]
fn a_bad_pgport_is_refused() {
    let err = settings("postgres:///bus", env(&[("PGPORT", "five")])).unwrap_err();
    assert!(err.contains("PGPORT"), "{err}");
}

#[test]
fn tls_is_refused_until_it_is_supported() {
    for (url, vars) in [
        (
            "postgres://db.example/bus?sslmode=require",
            no_env as fn(&str) -> _,
        ),
        ("postgres://db.example/bus", |k: &str| {
            (k == "PGSSLMODE").then(|| "require".to_string())
        }),
    ] {
        let err = settings(url, vars).unwrap_err();
        assert!(err.contains("sslmode") && err.contains("#126"), "{err}");
    }
    let c = settings("postgres://db.example/bus?sslmode=disable", no_env).unwrap();
    assert_eq!(c.get_ssl_mode(), SslMode::Disable);
    assert!(
        settings(
            "postgres://db.example/bus",
            env(&[("PGSSLMODE", "verify-full")])
        )
        .is_err()
    );
}

#[test]
fn the_log_names_only_the_host() {
    let url = url_with_password("db.example:6543/bus");
    let shown = describe(&url, no_env);
    assert_eq!(shown, "postgres on db.example");
    assert_eq!(describe("postgres://", no_env), "postgres");
    let shown = describe("postgres://db.example:port/bus", no_env);
    assert!(!shown.contains("db.example"), "{shown}");
}

#[test]
fn secrets_are_scrubbed_from_text() {
    let url = url_with_password(&format!("db.example/bus?password={}x", password()));
    let vars = env(&[("PGPASSWORD", "from-the-env")]);
    let found = secrets(&url, &vars);
    let text = format!("a {url} b {}x c {} d from-the-env", password(), password());
    let clean = scrub(&text, &found);
    assert!(!clean.contains(&password()), "{clean}");
    assert!(!clean.contains("from-the-env"), "{clean}");
    assert!(
        !clean.contains("db.example"),
        "the URL as a whole goes: {clean}"
    );
}

#[test]
fn a_percent_encoded_password_is_scrubbed_in_its_decoded_form_too() {
    // `%40` is `@`: a server error may show the password decoded.
    let encoded = format!("{}%40{}", password(), "tail");
    let decoded = format!("{}@{}", password(), "tail");
    let url = format!("{}://alice:{encoded}@db.example/bus", "postgres");
    let found = secrets(&url, &no_env);
    let clean = scrub(&format!("failed for {decoded} and {encoded}"), &found);
    assert!(!clean.contains(&decoded), "{clean}");
    assert!(!clean.contains(&encoded), "{clean}");
    let param = format!("{}://db.example/bus?password={encoded}", "postgres");
    let clean = scrub(&format!("failed for {decoded}"), &secrets(&param, &no_env));
    assert!(!clean.contains(&decoded), "{clean}");
}

#[test]
fn a_url_that_does_not_parse_is_not_echoed() {
    let url = url_with_password("db.example:port/bus");
    let err = settings(&url, no_env).unwrap_err();
    assert!(err.contains("does not parse"), "{err}");
    assert!(!err.contains(&password()), "{err}");
}

#[test]
fn a_failed_connection_does_not_show_the_password() {
    // Port 1 of the local host: nothing listens, so the connection is refused at once.
    let url = url_with_password("127.0.0.1:1/bus");
    let err = Postgres::open(&url).err().unwrap();
    assert!(matches!(err, StoreError::PostgresConnect(_)), "{err:?}");
    let text = format!("{err} {err:?}");
    assert!(text.contains("cannot connect"), "{text}");
    assert!(!text.contains(&password()), "{text}");
    assert!(!text.contains("alice"), "{text}");
}

#[test]
fn a_missing_method_says_so() {
    let err = not_yet::<()>("registry", "session").unwrap_err();
    let text = err.to_string();
    assert!(
        text.contains("`session`") && text.contains("registry") && text.contains("#126"),
        "{text}"
    );
}
