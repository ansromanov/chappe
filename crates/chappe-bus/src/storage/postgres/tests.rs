//! Tests of the PostgreSQL backend that need no server: the settings, what is shown of them,
//! and the errors. The tests against a server are in `tests/server.rs`.

use super::connect::{describe, scrub, secrets, settings};
use super::*;
use postgres::config::{Host, SslMode};

mod reconnect;
pub(crate) mod server;
mod tls;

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
fn every_sslmode_is_read_from_the_url_or_pgsslmode() {
    use connect::{Mode, Verify, tls};
    for (name, mode, wire) in [
        ("disable", Mode::Disable, SslMode::Disable),
        ("prefer", Mode::Prefer, SslMode::Prefer),
        ("require", Mode::Require, SslMode::Require),
        ("verify-ca", Mode::VerifyCa, SslMode::Require),
        ("verify-full", Mode::VerifyFull, SslMode::Require),
    ] {
        let url = format!("postgres://db.example/bus?sslmode={name}");
        assert_eq!(tls(&url, no_env).unwrap().mode, mode, "{name}");
        let c = settings(&url, no_env).unwrap();
        assert_eq!(c.get_ssl_mode(), wire, "{name}");
        assert_eq!(c.get_dbname(), Some("bus"));
        let vars = move |k: &str| (k == "PGSSLMODE").then(|| name.to_string());
        assert_eq!(tls("postgres://db.example/bus", vars).unwrap().mode, mode);
        let keywords = format!("host=db.example dbname=bus sslmode={name}");
        assert_eq!(tls(&keywords, no_env).unwrap().mode, mode);
        assert_eq!(settings(&keywords, no_env).unwrap().get_ssl_mode(), wire);
    }
    let plain = tls("postgres://db.example/bus", no_env).unwrap();
    assert_eq!(plain.mode, Mode::Prefer, "libpq's default");
    assert_eq!(plain.verify(), Verify::Nothing);
    let url_wins = tls(
        "postgres://db.example/bus?sslmode=disable",
        env(&[("PGSSLMODE", "require")]),
    )
    .unwrap();
    assert_eq!(url_wins.mode, Mode::Disable);
    for bad in [
        "postgres://db.example/bus?sslmode=allow",
        "sslmode=sometimes",
    ] {
        let err = settings(bad, no_env).unwrap_err();
        assert!(err.contains("sslmode"), "{err}");
    }
    let err = settings("postgres://db.example/bus", env(&[("PGSSLMODE", "on")])).unwrap_err();
    assert!(err.contains("PGSSLMODE"), "{err}");
}

#[test]
fn the_root_certificate_comes_from_the_url_or_pgsslrootcert() {
    use connect::{Mode, Verify, tls};
    use std::path::Path;
    let url = "postgres://db.example/bus?sslrootcert=%2Fetc%2Fca%20dir%2Froot.crt&sslmode=require";
    let t = tls(url, no_env).unwrap();
    assert_eq!(
        t.root_cert.as_deref(),
        Some(Path::new("/etc/ca dir/root.crt"))
    );
    assert_eq!(
        t.verify(),
        Verify::Chain,
        "require with a root file is verify-ca, as in libpq"
    );
    let c = settings(url, no_env).unwrap();
    assert_eq!(
        c.get_dbname(),
        Some("bus"),
        "the parameter is not passed on"
    );

    let vars = env(&[
        ("PGSSLROOTCERT", "/from/env.crt"),
        ("PGSSLMODE", "verify-full"),
    ]);
    let t = tls("postgres://db.example/bus", vars).unwrap();
    assert_eq!(t.root_cert.as_deref(), Some(Path::new("/from/env.crt")));
    assert_eq!((t.mode, t.verify()), (Mode::VerifyFull, Verify::Full));

    let keywords = "host=db.example sslrootcert=/k/root.crt sslmode=verify-ca dbname=bus";
    let t = tls(keywords, no_env).unwrap();
    assert_eq!(t.root_cert.as_deref(), Some(Path::new("/k/root.crt")));
    assert_eq!(t.verify(), Verify::Chain);
    assert_eq!(
        settings(keywords, no_env).unwrap().get_dbname(),
        Some("bus")
    );

    let prefer = tls("postgres://db.example/bus?sslrootcert=/r.crt", no_env).unwrap();
    assert_eq!(prefer.verify(), Verify::Nothing, "prefer never verifies");
    let ca = tls("postgres://db.example/bus?sslmode=verify-ca", no_env).unwrap();
    assert_eq!(ca.verify(), Verify::Chain);
}

#[test]
fn reconnecting_backs_off_to_a_cap() {
    use std::time::Duration;
    let waits: Vec<Duration> = (1..=8).map(session::backoff).collect();
    let ms = |n| Duration::from_millis(n);
    assert_eq!(
        waits,
        [
            ms(0),
            ms(500),
            ms(1_000),
            ms(2_000),
            ms(4_000),
            ms(5_000),
            ms(5_000),
            ms(5_000)
        ]
    );
    assert_eq!(session::backoff(u32::MAX), ms(5_000));
}

#[test]
fn a_dead_peer_is_noticed_in_about_a_minute_unless_the_url_says_otherwise() {
    let c = settings("postgres://db.example/bus", no_env).unwrap();
    assert_eq!(c.get_tcp_user_timeout(), Some(&connect::DEAD_PEER_AFTER));
    assert!(c.get_keepalives_idle() < std::time::Duration::from_secs(120));
    let url = "postgres://db.example/bus?tcp_user_timeout=7&keepalives_idle=9";
    let c = settings(url, no_env).unwrap();
    assert_eq!(
        c.get_tcp_user_timeout(),
        Some(&std::time::Duration::from_millis(7))
    );
    assert_eq!(c.get_keepalives_idle(), std::time::Duration::from_secs(9));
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
