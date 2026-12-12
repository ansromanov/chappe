use super::*;
use serde_json::json;

/// The directories of a made-up machine.
const DIRS: &[&str] = &[
    "/",
    "/w",
    "/w/repo",
    "/w/repo/src",
    "/w/wt",
    "/w/wt/feat-x",
    "/w/wt/feat-x/src",
    "/w/wt/my tree",
    "/w/wt/it's",
    "/home/u",
    "/home/u/code",
];

fn is_dir(d: &str) -> bool {
    DIRS.contains(&d)
}

fn bash(command: &str) -> Value {
    json!({"cwd": "/w/repo", "tool_calls": [{"tool_name": "Bash", "tool_input": {"command": command}}]})
}

fn located(payload: &Value) -> Option<Located> {
    working_dir(payload, Some("/home/u"), &is_dir)
}

#[test]
fn a_cd_in_a_shell_call_says_where_the_session_works() {
    let tool = |d: &str| Some(Located::Tool(d.to_string()));
    let cwd = Some(Located::Cwd("/w/repo".into()));
    for (command, want) in [
        ("cd /w/wt/feat-x && cargo test", tool("/w/wt/feat-x")),
        ("cd /w/wt/feat-x", tool("/w/wt/feat-x")),
        ("cd /w/wt/feat-x/ ; git status", tool("/w/wt/feat-x")),
        ("cd ../wt/feat-x && make", tool("/w/wt/feat-x")),
        ("cd src", tool("/w/repo/src")),
        ("cd ./src/.. && ls", tool("/w/repo")),
        ("pushd /w/wt/feat-x >/dev/null && ls", tool("/w/wt/feat-x")),
        ("cd -P /w/wt/feat-x", tool("/w/wt/feat-x")),
        ("cd -- /w/wt/feat-x", tool("/w/wt/feat-x")),
        (r#"cd "/w/wt/my tree" && ls"#, tool("/w/wt/my tree")),
        ("cd '/w/wt/my tree'", tool("/w/wt/my tree")),
        (r"cd /w/wt/my\ tree", tool("/w/wt/my tree")),
        (r#"cd "/w/wt/it's""#, tool("/w/wt/it's")),
        ("cd ~/code && ls", tool("/home/u/code")),
        ("cd", tool("/home/u")),
        ("cd ~", tool("/home/u")),
        ("cd /w/wt\ncargo test", tool("/w/wt")),
        ("cd /w/wt || exit 1", tool("/w/wt")),
        // Several: the last that resolves, relative to the one before.
        ("cd /w/wt && cd feat-x && cd src", tool("/w/wt/feat-x/src")),
        ("cd /w/wt/feat-x && cd /nowhere", tool("/w/wt/feat-x")),
        ("cd /w/wt/feat-x && cd $DIR && cd src", tool("/w/wt/feat-x")),
        // A subshell's cd is where the work happens; the shell comes back after it.
        ("(cd /w/wt && make) && cd src", tool("/w/repo/src")),
        ("(cd /w/wt/feat-x && cargo test)", tool("/w/wt/feat-x")),
        // What cannot be resolved is not guessed.
        ("cd -", cwd.clone()),
        ("cd $HOME/code", cwd.clone()),
        ("cd \"$(git rev-parse --show-toplevel)\"", cwd.clone()),
        ("cd `pwd`/src", cwd.clone()),
        ("cd /w/wt/feat-*", cwd.clone()),
        ("cd ~other/code", cwd.clone()),
        ("cd /nowhere && ls", cwd.clone()),
        ("cd nowhere/src", cwd.clone()),
        (r"cd C:\w\wt", cwd.clone()),
        ("pushd", cwd.clone()),
        ("pushd +1", cwd.clone()),
        // Not a cd, or a cd that is an argument of something else.
        ("cargo test", cwd.clone()),
        ("echo cd /w/wt", cwd.clone()),
        ("git -C /w/wt status", cwd.clone()),
        ("echo 'x && cd /w/wt'", cwd.clone()),
    ] {
        assert_eq!(located(&bash(command)), want, "{command}");
    }
}

#[test]
fn an_edited_file_says_where_the_session_works_and_a_read_one_does_not() {
    let call = |tool: &str, key: &str, path: &str| json!({"cwd": "/w/repo", "tool_calls": [{"tool_name": tool, "tool_input": {key: path}}]});
    let tool = |d: &str| Some(Located::Tool(d.to_string()));
    let cwd = Some(Located::Cwd("/w/repo".into()));
    for (payload, want) in [
        (
            call("Edit", "file_path", "/w/wt/feat-x/src/a.rs"),
            tool("/w/wt/feat-x/src"),
        ),
        (
            call("Write", "file_path", "/w/wt/feat-x/new.md"),
            tool("/w/wt/feat-x"),
        ),
        (
            call("MultiEdit", "file_path", "src/a.rs"),
            tool("/w/repo/src"),
        ),
        (
            call("NotebookEdit", "notebook_path", "/w/wt/n.ipynb"),
            tool("/w/wt"),
        ),
        // Reading a file elsewhere does not move the session.
        (
            call("Read", "file_path", "/w/wt/feat-x/Cargo.toml"),
            cwd.clone(),
        ),
        // A file in a directory that is not there, or of a tool that does not name one.
        (call("Write", "file_path", "/nowhere/a.rs"), cwd.clone()),
        (call("Grep", "path", "/w/wt"), cwd.clone()),
    ] {
        assert_eq!(located(&payload), want, "{payload}");
    }
}

#[test]
fn the_last_call_that_says_something_wins_and_the_cwd_is_the_fallback() {
    let batch = json!({"cwd": "/w/repo", "tool_calls": [
        {"tool_name": "Bash", "tool_input": {"command": "cd /w/wt && ls"}},
        {"tool_name": "Edit", "tool_input": {"file_path": "/w/wt/feat-x/src/a.rs"}},
        {"tool_name": "Bash", "tool_input": {"command": "cargo test"}}
    ]});
    assert_eq!(
        located(&batch),
        Some(Located::Tool("/w/wt/feat-x/src".into()))
    );
    // A read after the move leaves the session where its `cd` took it.
    let read_after = json!({"cwd": "/w/repo", "tool_calls": [
        {"tool_name": "Bash", "tool_input": {"command": "cd /w/wt/feat-x"}},
        {"tool_name": "Read", "tool_input": {"file_path": "/w/repo/src/a.rs"}}
    ]});
    assert_eq!(
        located(&read_after),
        Some(Located::Tool("/w/wt/feat-x".into()))
    );
    // One call at the top of the payload (PreToolUse, PostToolUse).
    let single =
        json!({"cwd": "/w/repo", "tool_name": "Bash", "tool_input": {"command": "cd /w/wt"}});
    assert_eq!(located(&single), Some(Located::Tool("/w/wt".into())));
    // Nothing to go on: the cwd, or nothing at all.
    assert_eq!(
        located(&json!({"cwd": "/w/repo"})),
        Some(Located::Cwd("/w/repo".into()))
    );
    assert_eq!(located(&json!({})), None);
    // Without a home a `~` is not resolved.
    assert_eq!(
        working_dir(&bash("cd ~/code"), None, &is_dir),
        Some(Located::Cwd("/w/repo".into()))
    );
}

fn memo(cwd: &str, dir: &str, worktree: &str, branch: &str) -> Memo {
    Memo {
        cwd: Some(cwd.into()),
        dir: Some(dir.into()),
        worktree: Some(worktree.into()),
        branch: Some(branch.into()),
        ..Memo::default()
    }
}

#[test]
fn the_directory_to_look_at_does_not_flap_back_to_an_unchanged_cwd() {
    let tool = Located::Tool("/w/wt/feat-x".into());
    let cwd = Located::Cwd("/w/repo".into());
    let was = memo("/w/repo", "/w/wt/feat-x", "/w/wt/feat-x", "feat/x");
    // The tools point somewhere: there.
    assert_eq!(
        dir_to_check(Some(&tool), &was).as_deref(),
        Some("/w/wt/feat-x")
    );
    // The same cwd as before says nothing new: where the session was last seen.
    assert_eq!(
        dir_to_check(Some(&cwd), &was).as_deref(),
        Some("/w/wt/feat-x")
    );
    // A cwd that moved, or the first look, is the cwd.
    let moved = memo("/w/other", "/w/wt/feat-x", "/w/wt/feat-x", "feat/x");
    assert_eq!(dir_to_check(Some(&cwd), &moved).as_deref(), Some("/w/repo"));
    assert_eq!(
        dir_to_check(Some(&cwd), &Memo::default()).as_deref(),
        Some("/w/repo")
    );
    assert_eq!(dir_to_check(None, &Memo::default()), None);
}

/// [`decide`] when the project is not in question.
fn place_only<'a>(memo: &Memo, place: Option<&'a Place>, due: bool) -> (bool, Option<&'a Place>) {
    let (ask, place, project) = decide(memo, place, None, due);
    assert_eq!(project, None);
    (ask, place)
}

#[test]
fn a_changed_place_is_sent_and_a_new_branch_is_sent_at_once() {
    let place = |w: &str, b: Option<&str>| Place {
        worktree: w.into(),
        branch: b.map(str::to_string),
    };
    let was = memo("/w/repo", "/w/repo", "/w/repo", "main");
    let same = place("/w/repo", Some("main"));
    let other_tree = place("/w/wt/copy", Some("main"));
    let feat = place("/w/wt/feat-x", Some("feat/x"));
    let detached = place("/w/wt/old", None);
    // Nothing changed: the ask goes when it is due, without the place.
    assert_eq!(place_only(&was, Some(&same), true), (true, None));
    assert_eq!(place_only(&was, Some(&same), false), (false, None));
    assert_eq!(place_only(&was, None, true), (true, None));
    // Another worktree of the same branch waits for the next due ask.
    assert_eq!(
        place_only(&was, Some(&other_tree), true),
        (true, Some(&other_tree))
    );
    assert_eq!(place_only(&was, Some(&other_tree), false), (false, None));
    // Another branch goes at once, even when the ask is not due.
    assert_eq!(place_only(&was, Some(&feat), false), (true, Some(&feat)));
    // A detached head has no branch to send: the worktree waits for a due ask.
    assert_eq!(place_only(&was, Some(&detached), false), (false, None));
    assert_eq!(
        place_only(&was, Some(&detached), true),
        (true, Some(&detached))
    );
    // The first look sends what it finds.
    assert_eq!(
        place_only(&Memo::default(), Some(&same), true),
        (true, Some(&same))
    );
}

#[test]
fn a_new_project_is_sent_at_once_and_only_when_it_changed() {
    let place = Place {
        worktree: "/w/repo".into(),
        branch: Some("main".into()),
    };
    let was = Memo {
        project: Some("parent".into()),
        ..memo("/w", "/w/repo", "/w/repo", "main")
    };
    // Another project goes at once, even when the ask is not due, with the place if it changed.
    assert_eq!(
        decide(&was, Some(&place), Some("repo"), false),
        (true, None, Some("repo"))
    );
    let moved = Place {
        worktree: "/w/other".into(),
        ..place.clone()
    };
    assert_eq!(
        decide(&was, Some(&moved), Some("repo"), false),
        (true, Some(&moved), Some("repo"))
    );
    // The project registered or sent last is not sent again.
    assert_eq!(
        decide(&was, Some(&place), Some("parent"), false),
        (false, None, None)
    );
    assert_eq!(
        decide(&was, Some(&place), Some("parent"), true),
        (true, None, None)
    );
    // No project found for the directory (outside the root, no origin, an explicit project).
    assert_eq!(decide(&was, Some(&place), None, false), (false, None, None));
    // A service that refused the field once is not sent it again.
    let refused = Memo {
        project_refused: true,
        ..was.clone()
    };
    assert_eq!(
        decide(&refused, Some(&place), Some("repo"), false),
        (false, None, None)
    );
    // Unknown what was registered (a memo of an older hook): the project found is sent.
    let old = memo("/w", "/w/repo", "/w/repo", "main");
    assert_eq!(
        decide(&old, Some(&place), Some("repo"), false),
        (true, None, Some("repo"))
    );
}

#[test]
fn a_memo_written_by_an_older_hook_is_still_read() {
    let old = r#"{"cwd":"/w","dir":"/w/repo","worktree":"/w/repo","branch":"main"}"#;
    let memo: Memo = serde_json::from_str(old).unwrap();
    assert_eq!(memo, self::memo("/w", "/w/repo", "/w/repo", "main"));
    assert_eq!((memo.project, memo.project_refused), (None, false));
}

/// The directories of a made-up Windows machine, in the one form the inference gives them.
const WIN_DIRS: &[&str] = &[
    "C:/",
    "C:/Users/me",
    "C:/Users/me/proj",
    "C:/Users/me/proj/src",
    "C:/Users/me/wt",
    "C:/Users/me/wt/feat-x",
    "C:/Users/me/wt/feat-x/src",
    "C:/Users/me/wt/sub dir",
    "D:/work",
];

fn win_is_dir(d: &str) -> bool {
    WIN_DIRS.contains(&d)
}

fn win_located(cwd: &str, home: &str, calls: Value) -> Option<Located> {
    working_dir(
        &json!({"cwd": cwd, "tool_calls": calls}),
        Some(home),
        &win_is_dir,
    )
}

fn win_bash(command: &str) -> Option<Located> {
    win_located(
        r"C:\Users\me\proj",
        r"C:\Users\me",
        json!([{"tool_name": "Bash", "tool_input": {"command": command}}]),
    )
}

#[test]
fn a_cd_of_git_bash_on_windows_says_where_the_session_works() {
    let tool = |d: &str| Some(Located::Tool(d.to_string()));
    let cwd = Some(Located::Cwd(r"C:\Users\me\proj".into()));
    for (command, want) in [
        // The drive as Git Bash shows it, and as Windows does.
        (
            "cd /c/Users/me/wt/feat-x && cargo test",
            tool("C:/Users/me/wt/feat-x"),
        ),
        ("cd /C/Users/me/wt/feat-x", tool("C:/Users/me/wt/feat-x")),
        ("cd C:/Users/me/wt/feat-x", tool("C:/Users/me/wt/feat-x")),
        ("cd c:/Users/me/wt/feat-x/", tool("C:/Users/me/wt/feat-x")),
        (
            r#"cd "C:\Users\me\wt\feat-x""#,
            tool("C:/Users/me/wt/feat-x"),
        ),
        (r"cd 'C:\Users\me\wt\feat-x'", tool("C:/Users/me/wt/feat-x")),
        (
            r#"cd "C:\\Users\\me\\wt\\feat-x""#,
            tool("C:/Users/me/wt/feat-x"),
        ),
        (
            r"cd C:\\Users\\me\\wt\\feat-x",
            tool("C:/Users/me/wt/feat-x"),
        ),
        (
            r#"cd "/c/Users/me/wt/sub dir" && ls"#,
            tool("C:/Users/me/wt/sub dir"),
        ),
        (
            r"cd /c/Users/me/wt/sub\ dir",
            tool("C:/Users/me/wt/sub dir"),
        ),
        (
            "cd /c/Users/me/wt/feat-x/src/..",
            tool("C:/Users/me/wt/feat-x"),
        ),
        (
            r"cd 'C:\Users\me\wt\feat-x\src\..\.'",
            tool("C:/Users/me/wt/feat-x"),
        ),
        ("cd /d/work", tool("D:/work")),
        ("cd /c", tool("C:/")),
        ("cd /c/..", tool("C:/")),
        // Relative to the session's directory, with either slash; `~` and `cd` alone go home.
        ("cd src", tool("C:/Users/me/proj/src")),
        ("cd ../wt/feat-x", tool("C:/Users/me/wt/feat-x")),
        (r"cd '..\wt\feat-x'", tool("C:/Users/me/wt/feat-x")),
        (
            "cd /c/Users/me/wt && cd feat-x && cd src",
            tool("C:/Users/me/wt/feat-x/src"),
        ),
        ("cd ~/wt/feat-x", tool("C:/Users/me/wt/feat-x")),
        ("cd ~", tool("C:/Users/me")),
        ("cd", tool("C:/Users/me")),
        // An unquoted backslash escapes the next character: bash gets `C:Usersme...`.
        (r"cd C:\Users\me\wt\feat-x", cwd.clone()),
        (r"cd ..\wt\feat-x", cwd.clone()),
        // A drive without a root, Git Bash's own directories, and what the shell resolves.
        ("cd C:", cwd.clone()),
        ("cd C:Users", cwd.clone()),
        ("cd /usr/bin", cwd.clone()),
        ("cd /tmp", cwd.clone()),
        (r"cd \Users\me", cwd.clone()),
        ("cd -", cwd.clone()),
        ("cd $USERPROFILE/wt", cwd.clone()),
        ("cd \"$(git rev-parse --show-toplevel)\"", cwd.clone()),
        ("cd /c/nowhere", cwd.clone()),
    ] {
        assert_eq!(win_bash(command), want, "{command}");
    }
}

#[test]
fn an_edited_file_on_windows_says_where_the_session_works() {
    let tool = |d: &str| Some(Located::Tool(d.to_string()));
    for (path, want) in [
        (
            r"C:\Users\me\wt\feat-x\src\a.rs",
            tool("C:/Users/me/wt/feat-x/src"),
        ),
        (
            "c:/Users/me/wt/feat-x/new.md",
            tool("C:/Users/me/wt/feat-x"),
        ),
        ("/c/Users/me/wt/feat-x/a.rs", tool("C:/Users/me/wt/feat-x")),
        (r"src\a.rs", tool("C:/Users/me/proj/src")),
        ("../wt/feat-x/a.rs", tool("C:/Users/me/wt/feat-x")),
        (r"C:\a.rs", tool("C:/")),
        (
            r"C:\nowhere\a.rs",
            Some(Located::Cwd(r"C:\Users\me\proj".into())),
        ),
    ] {
        let calls = json!([{"tool_name": "Edit", "tool_input": {"file_path": path}}]);
        assert_eq!(
            win_located(r"C:\Users\me\proj", r"C:\Users\me", calls),
            want,
            "{path}"
        );
    }
}

#[test]
fn every_form_of_a_windows_directory_gives_the_same_string() {
    // The memo and the bus compare strings: one directory must always read the same, whatever
    // form the cwd, the home and the command use.
    let want = Some(Located::Tool("C:/Users/me/wt/feat-x".into()));
    for cwd in [
        r"C:\Users\me\proj",
        r"c:\Users\me\proj\",
        "C:/Users/me/proj",
        "c:/Users/me/proj/",
    ] {
        for home in [r"C:\Users\me", "c:/Users/me", "/c/Users/me"] {
            for command in [
                r#"cd "C:\Users\me\wt\feat-x""#,
                "cd c:/Users/me/wt/feat-x",
                "cd /c/Users/me/wt/feat-x",
                "cd ../wt/feat-x",
                "cd ~/wt/feat-x",
            ] {
                let calls = json!([{"tool_name": "Bash", "tool_input": {"command": command}}]);
                assert_eq!(
                    win_located(cwd, home, calls),
                    want,
                    "{cwd} {home} {command}"
                );
            }
        }
    }
}

#[test]
fn a_single_letter_directory_is_a_drive_only_on_windows() {
    let is_dir = |d: &str| ["/c", "/c/x", "/w/repo"].contains(&d);
    let tool = |d: &str| Some(Located::Tool(d.to_string()));
    for (command, want) in [("cd /c/x", tool("/c/x")), ("cd /c", tool("/c"))] {
        assert_eq!(
            working_dir(&bash(command), Some("/home/u"), &is_dir),
            want,
            "{command}"
        );
    }
}
