use super::{Args, DEFAULT_TO_ENV, parse, run};
use crate::storage::PostgresTestDb;
use crate::store::Store;

/// A PostgreSQL URL with a made-up password, put together at run time so that no URL with
/// a password sits in the source.
fn url_with_password() -> String {
    format!(
        "{}://alice:{}@db.example/bus",
        "postgres",
        ["made", "up", "pw"].join("-")
    )
}

fn no_env(_: &str) -> Option<String> {
    None
}

#[test]
fn the_url_comes_from_to_or_from_the_default_variable() {
    let url = url_with_password();
    let want = Args {
        from: "bus.db".into(),
        to: url.clone(),
    };
    assert_eq!(parse(&["--from", "bus.db", "--to", &url], no_env), Ok(want));
    let env = |k: &str| (k == DEFAULT_TO_ENV).then(|| url.clone());
    assert_eq!(parse(&["--from", "bus.db"], env).unwrap().to, url);
    let env = |k: &str| (k == "MY_PG").then(|| url.clone());
    assert_eq!(
        parse(&["--to-env", "MY_PG", "--from", "bus.db"], env)
            .unwrap()
            .to,
        url
    );
}

#[test]
fn bad_arguments_are_refused_without_showing_the_url() {
    let url = url_with_password();
    let password = ["made", "up", "pw"].join("-");
    let env = |_: &str| Some(url.clone());
    for (args, why) in [
        (vec!["--to", url.as_str()], "--from is required"),
        (vec!["--from"], "--from needs a value"),
        (vec!["--from", "a", "--from", "b"], "--from is given twice"),
        (
            vec!["--from", "a", "--to", url.as_str(), "--to-env", "X"],
            "not both",
        ),
        (
            vec!["--from", "a", "--to", "/tmp/other.db"],
            "postgres:// or postgresql://",
        ),
        (
            vec!["--from", "a", "--to", "postgres:/db.example"],
            "postgres:// or postgresql://",
        ),
        (vec!["--from", "a", "--bogus"], "unknown argument"),
    ] {
        let err = parse(&args, env).unwrap_err();
        assert!(err.contains(why), "{args:?}: {err}");
        assert!(!err.contains(&password), "{err}");
    }
    let err = parse(&["--from", "a"], no_env).unwrap_err();
    assert!(err.contains("set CHAPPE_MIGRATE_TO or give --to"), "{err}");
    let err = parse(&["--from", "a", "--to-env", "MY_PG"], no_env).unwrap_err();
    assert!(err.contains("set MY_PG"), "{err}");
}

/// The command as `main` runs it, URL from the default variable: the copy and its report,
/// which names the host but not the URL.
#[test]
fn migrate_db_copies_and_reports_without_the_url() {
    let Some(db) = PostgresTestDb::new() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bus.db");
    drop(crate::metrics::golden_tests::fixture(
        Store::open(&path).unwrap(),
    ));
    let url = db.url();
    let env = |k: &str| (k == DEFAULT_TO_ENV).then(|| url.clone());
    let from = path.to_str().unwrap();
    let out = run(&["--from", from], env).unwrap();
    assert!(out.starts_with("migrate-db: copied "), "{out}");
    assert!(out.contains("to postgres"), "{out}");
    assert!(out.contains("  messages "), "{out}");
    assert!(out.contains("Row counts match in every table"), "{out}");
    assert!(!out.contains(&url), "{out}");
    // A second run finds the target full and changes nothing.
    let err = run(&["--from", from], env).unwrap_err();
    assert!(err.contains("not empty"), "{err}");
    assert!(!err.contains(&url), "{err}");
}
