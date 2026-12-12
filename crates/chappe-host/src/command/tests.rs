use super::*;

/// A fake file system: only these files exist.
fn only(files: &'static [&'static str]) -> impl Fn(&str) -> bool {
    move |p| files.contains(&p)
}

const PATHEXT: Option<&str> = Some(".COM;.EXE;.BAT;.CMD;.VBS;.JS;.WSH;.MSC;.PS1");

#[test]
fn on_windows_a_bare_name_is_found_with_the_runnable_extensions_of_pathext() {
    let path = Some(r"C:\a;C:\npm\;C:\b");
    let cases: &[(&str, &'static [&'static str], Option<&str>)] = &[
        // Installed by npm: only shims, the `.cmd` one runs.
        (
            "codex",
            &[r"C:\npm\codex", r"C:\npm\codex.ps1", r"C:\npm\codex.cmd"],
            Some(r"C:\npm\codex.cmd"),
        ),
        // A native install wins when it comes first on the PATH.
        (
            "codex",
            &[r"C:\a\codex.exe", r"C:\npm\codex.cmd"],
            Some(r"C:\a\codex.exe"),
        ),
        // In one directory, the order of PATHEXT decides.
        (
            "claude",
            &[r"C:\b\claude.cmd", r"C:\b\claude.exe"],
            Some(r"C:\b\claude.exe"),
        ),
        // Neither a PowerShell script nor an extensionless shell script can be started.
        ("codex", &[r"C:\npm\codex.ps1", r"C:\npm\codex"], None),
        // A name with a runnable extension is taken as written.
        (
            "claude.exe",
            &[r"C:\b\claude.exe", r"C:\b\claude.exe.exe"],
            Some(r"C:\b\claude.exe"),
        ),
        (
            "CLAUDE.CMD",
            &[r"C:\b\CLAUDE.CMD"],
            Some(r"C:\b\CLAUDE.CMD"),
        ),
        // An unrunnable one is not.
        ("codex.ps1", &[r"C:\npm\codex.ps1"], None),
        ("nothing", &[], None),
    ];
    for (name, files, want) in cases {
        let got = resolve_command(name, path, PATHEXT, true, only(files));
        assert_eq!(got.as_deref(), *want, "{name} with {files:?}");
    }
}

#[test]
fn on_windows_a_path_is_not_searched_and_gets_the_extensions_too() {
    let cases: &[(&str, &'static [&'static str], Option<&str>)] = &[
        (
            r"C:\tools\codex",
            &[r"C:\tools\codex.cmd"],
            Some(r"C:\tools\codex.cmd"),
        ),
        (
            "C:/tools/claude.exe",
            &["C:/tools/claude.exe"],
            Some("C:/tools/claude.exe"),
        ),
        (
            r"\\?\C:\tools\claude",
            &[r"\\?\C:\tools\claude.exe"],
            Some(r"\\?\C:\tools\claude.exe"),
        ),
        (r"C:\tools\codex", &[r"C:\a\codex.exe"], None),
    ];
    for (name, files, want) in cases {
        let got = resolve_command(name, Some(r"C:\a"), PATHEXT, true, only(files));
        assert_eq!(got.as_deref(), *want, "{name}");
    }
}

#[test]
fn on_windows_quoted_and_empty_path_entries_and_a_missing_pathext_are_handled() {
    let files = only(&[r"C:\Program Files\nodejs\codex.cmd"]);
    let path = Some(r#";"C:\Program Files\nodejs";;"#);
    assert_eq!(
        resolve_command("codex", path, None, true, &files).as_deref(),
        Some(r"C:\Program Files\nodejs\codex.cmd"),
        "without PATHEXT the Windows default applies"
    );
    assert_eq!(resolve_command("codex", None, PATHEXT, true, &files), None);
}

#[test]
fn elsewhere_the_path_is_searched_as_a_shell_does() {
    let files = only(&["/usr/local/bin/codex", "/opt/claude"]);
    let path = Some("/usr/bin::/usr/local/bin");
    assert_eq!(
        resolve_command("codex", path, None, false, &files).as_deref(),
        Some("/usr/local/bin/codex")
    );
    // No extensions are tried, and PATHEXT means nothing here.
    assert_eq!(
        resolve_command("codex", path, PATHEXT, false, |p| p.ends_with(".exe")),
        None
    );
    assert_eq!(
        resolve_command("/opt/claude", path, None, false, &files).as_deref(),
        Some("/opt/claude")
    );
    assert_eq!(resolve_command("./claude", path, None, false, &files), None);
    assert_eq!(resolve_command("claude", None, None, false, &files), None);
}
