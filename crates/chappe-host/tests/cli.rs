//! The command line of `chappe-host`: it must not start a daemon for an argument.
use std::process::Command;

fn host(args: &[&str]) -> std::process::Output {
    // No settings at all: a daemon that tried to start would fail with code 1.
    Command::new(env!("CARGO_BIN_EXE_chappe-host"))
        .args(args)
        .env_clear()
        .output()
        .unwrap()
}

#[test]
fn version_is_printed_and_no_daemon_starts() {
    let out = host(&["--version"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("chappe-host {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn an_unknown_argument_is_refused() {
    for args in [&["--verbose"][..], &["serve"][..], &["--version", "x"][..]] {
        let out = host(args);
        assert_eq!(out.status.code(), Some(2), "{args:?} {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("usage"),
            "{out:?}"
        );
    }
}
