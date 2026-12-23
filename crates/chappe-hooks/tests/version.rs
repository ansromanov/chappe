//! `chappe --version`.
use std::process::Command;

fn chappe(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_chappe"))
        .args(args)
        .env_clear()
        .output()
        .unwrap()
}

#[test]
fn version_is_printed_and_nothing_else_is_accepted_with_it() {
    let out = chappe(&["--version"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("chappe {}\n", env!("CARGO_PKG_VERSION"))
    );
    for args in [&["--version", "x"][..], &["--nonsense"][..]] {
        assert_eq!(chappe(args).status.code(), Some(2), "{args:?}");
    }
}
