use super::*;

const HOME: &str = "/Users/dev";

#[test]
fn variables_and_the_tilde_are_expanded_in_a_hook_command() {
    let base = "/usr/bin:/bin";
    assert_eq!(expand("~/bin", HOME, base), "/Users/dev/bin");
    assert_eq!(expand("~other", HOME, base), "~other");
    assert_eq!(
        expand("$HOME/.local/bin:${HOME}/x:$PATH", HOME, base),
        "/Users/dev/.local/bin:/Users/dev/x:/usr/bin:/bin"
    );
}

#[test]
fn a_hook_command_is_read_for_its_program_and_the_path_it_sets() {
    let base = "/usr/bin:/bin";
    assert_eq!(
        parse_hook_command("chappe hook claude SessionStart", HOME, base),
        Some(HookCall {
            program: "chappe".into(),
            path: None
        })
    );
    assert_eq!(
        parse_hook_command(
            "PATH=$HOME/.local/bin:/opt/homebrew/bin:$PATH chappe hook claude SessionStart",
            HOME,
            base
        ),
        Some(HookCall {
            program: "chappe".into(),
            path: Some("/Users/dev/.local/bin:/opt/homebrew/bin:/usr/bin:/bin".into())
        })
    );
    assert_eq!(
        parse_hook_command(
            r#"FOO=1 "$HOME/.local/bin/chappe" hook claude PostToolBatch"#,
            HOME,
            base
        ),
        Some(HookCall {
            program: "/Users/dev/.local/bin/chappe".into(),
            path: None
        })
    );
    assert_eq!(parse_hook_command("PATH=/x", HOME, base), None);
    assert_eq!(parse_hook_command("", HOME, base), None);
}

#[test]
fn hooks_of_claude_code_are_found_in_a_settings_file() {
    let text = r#"{"hooks": {
        "SessionStart": [{"hooks": [{"type": "command", "command": "chappe hook claude SessionStart"}]}],
        "PostToolBatch": [{"hooks": [{"type": "command", "command": "chappe hook claude PostToolBatch"},
                                     {"type": "command", "command": "notify-send done"}]}],
        "Stop": [{"hooks": [{"type": "command", "command": "chappe hook claude SessionStart"}]}]
    }}"#;
    assert_eq!(
        {
            let mut found = hook_commands_in(text);
            found.sort();
            found
        },
        [
            "chappe hook claude PostToolBatch",
            "chappe hook claude SessionStart"
        ],
        "other hooks are not ours and a repeated command is listed once"
    );
    assert!(hook_commands_in("not json").is_empty());
    assert!(hook_commands_in("{}").is_empty());
}

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("doctor-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[cfg(unix)]
fn executable(dir: &Path, name: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    std::fs::write(&p, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[cfg(unix)]
#[test]
fn a_command_is_found_in_the_first_directory_that_has_it_as_an_executable() {
    let (a, b) = (temp_dir("find-a"), temp_dir("find-b"));
    std::fs::write(a.join("chappe"), "not executable").unwrap();
    let in_b = executable(&b, "chappe");
    let path = format!("{}::{}", a.display(), b.display());
    assert_eq!(find_in_path("chappe", &path, false), Some(in_b.clone()));
    assert_eq!(
        find_in_path("chappe", &a.display().to_string(), false),
        None
    );
    assert_eq!(find_in_path("missing", &path, false), None);
    assert_eq!(
        resolve_program(&in_b.display().to_string(), "", false),
        Some(in_b)
    );
    assert_eq!(resolve_program("/nonexistent/chappe", &path, false), None);
}

#[cfg(unix)]
#[test]
fn the_doctor_says_that_a_hook_cannot_find_the_command_and_which_hook_can() {
    let home = temp_dir("home");
    let bin = temp_dir("bin");
    executable(&bin, "chappe");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    let settings = |command: &str| {
        format!(
            r#"{{"hooks": {{"SessionStart": [{{"hooks": [{{"type": "command", "command": "{command}"}}]}}]}}}}"#
        )
    };
    let env = |home: &Path| {
        let mut vars = std::collections::HashMap::new();
        vars.insert("HOME".to_string(), home.display().to_string());
        // What a hook of a session not started from a terminal has.
        vars.insert("CHAPPE_DOCTOR_HOOK_PATH".into(), "/usr/bin:/bin".into());
        vars.insert("PATH".into(), bin.display().to_string());
        vars.insert("CHAPPE_TOKEN".into(), "x".repeat(40));
        vars.insert("CHAPPE_URL".into(), "http://127.0.0.1:1".into());
        Env {
            vars,
            cwd: Some(home.display().to_string()),
        }
    };
    let doctor = |env: &Env| {
        let mut out = Vec::new();
        let code = run(env, &mut out);
        (code, String::from_utf8(out).unwrap())
    };

    // The old template: bare `chappe`; the shell finds it, the hook does not.
    std::fs::write(
        home.join(".claude/settings.json"),
        settings("chappe hook claude SessionStart"),
    )
    .unwrap();
    let (code, text) = doctor(&env(&home));
    assert_eq!(code, 1, "{text}");
    assert!(
        text.contains("FAIL  hook in ~/.claude/settings.json")
            && text.contains("`chappe` is not found with PATH=/usr/bin:/bin"),
        "{text}"
    );
    assert!(text.contains("chappe (PATH of a hook)"), "{text}");

    // The new template: the command sets its own PATH.
    std::fs::write(
        home.join(".claude/settings.json"),
        settings(&format!(
            "PATH={}:$PATH chappe hook claude SessionStart",
            bin.display()
        )),
    )
    .unwrap();
    let (_, text) = doctor(&env(&home));
    assert!(
        text.contains(&format!(
            "ok    hook in ~/.claude/settings.json  {}/chappe",
            bin.display()
        )) || text.contains(&format!("{}/chappe", bin.display())),
        "{text}"
    );
    assert!(!text.contains("FAIL  hook in"), "{text}");

    // A full path needs no PATH at all.
    std::fs::write(
        home.join(".claude/settings.json"),
        settings(&format!(
            "{}/chappe hook claude SessionStart",
            bin.display()
        )),
    )
    .unwrap();
    let (_, text) = doctor(&env(&home));
    assert!(!text.contains("FAIL  hook in"), "{text}");
}

#[cfg(unix)]
#[test]
fn the_doctor_warns_when_the_agent_path_lacks_the_install_dir() {
    let home = temp_dir("agent-path-home");
    let bin = temp_dir("agent-path-bin");
    let installed = executable(&bin, "chappe");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::write(
        home.join(".claude/settings.json"),
        format!(
            r#"{{"hooks": {{"SessionStart": [{{"hooks": [{{"type": "command", "command": "PATH={}:$PATH chappe hook claude SessionStart"}}]}}]}}}}"#,
            bin.display()
        ),
    )
    .unwrap();
    let env = |path: &str| Env {
        vars: [
            ("HOME".to_string(), home.display().to_string()),
            ("PATH".into(), path.to_string()),
            ("CHAPPE_DOCTOR_HOOK_PATH".into(), "/usr/bin:/bin".into()),
            ("CHAPPE_TOKEN".into(), "x".repeat(40)),
            ("CHAPPE_URL".into(), "http://127.0.0.1:1".into()),
        ]
        .into(),
        cwd: Some(home.display().to_string()),
    };
    let doctor = |env: &Env| {
        let mut out = Vec::new();
        run(env, &mut out);
        String::from_utf8(out).unwrap()
    };

    // The hooks find chappe through their own PATH, but the agent's shell does not.
    let text = doctor(&env("/usr/local/bin:/usr/bin"));
    assert!(text.contains("ok    chappe (PATH of a hook)"), "{text}");
    assert!(text.contains("warn  chappe (PATH of an agent)"), "{text}");
    assert!(
        text.contains("not found with PATH=/usr/local/bin:/usr/bin"),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "ln -s {} /usr/local/bin/chappe",
            installed.display()
        )),
        "{text}"
    );

    // With its directory on the agent's PATH there is nothing to warn about.
    let text = doctor(&env(&bin.display().to_string()));
    let line = text
        .lines()
        .find(|l| l.contains("chappe (PATH of an agent)"))
        .unwrap_or_default();
    assert!(
        line.starts_with("ok") && line.contains(&installed.display().to_string()),
        "{text}"
    );
    assert!(!text.contains("warn  chappe (PATH of an agent)"), "{text}");
    std::fs::remove_dir_all(home).unwrap();
    std::fs::remove_dir_all(bin).unwrap();
}

#[test]
fn a_windows_path_is_split_on_semicolons_and_on_the_colons_git_bash_adds() {
    assert_eq!(
        path_dirs(
            r"C:\Users\dev/.local/bin:/usr/bin:C:\Windows;C:\Users\dev\.cargo\bin",
            true
        ),
        [
            r"C:\Users\dev/.local/bin",
            "/usr/bin",
            r"C:\Windows",
            r"C:\Users\dev\.cargo\bin"
        ]
    );
    assert_eq!(
        path_dirs(r#"C:\a;"C:\Program Files\x";D:\b"#, true),
        [r"C:\a", r"C:\Program Files\x", r"D:\b"]
    );
    assert_eq!(
        path_dirs("/c/Users/dev/bin:/usr/bin;/d", true),
        ["C:/Users/dev/bin", "/usr/bin", "D:/"]
    );
    assert_eq!(path_dirs("/a::/b", false), ["/a", "/b"]);
}

/// A file a `PATH` search accepts: on Unix it also needs the execute bit.
fn runnable(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, "x").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p
}

#[test]
fn on_windows_a_command_is_found_with_its_exe_extension() {
    let bin = temp_dir("win-exe");
    let exe = runnable(&bin, "chappe.exe");
    let path = format!("/usr/bin;{}", bin.display());
    assert_eq!(find_in_path("chappe", &path, true), Some(exe.clone()));
    // A hook that names the program by path runs it the same way.
    let by_path = bin.join("chappe").display().to_string();
    assert_eq!(resolve_program(&by_path, "", true), Some(exe));
    assert_eq!(resolve_program(&by_path, "", false), None);
    assert_eq!(find_in_path("chappe", &path, false), None);
    assert_eq!(find_in_path("missing", &path, true), None);
}

#[test]
fn the_settings_of_a_home_above_the_working_directory_are_read_once() {
    let home = std::env::temp_dir().join("settings-once");
    let env = Env {
        vars: [("HOME".to_string(), home.display().to_string())].into(),
        cwd: Some(home.join("projects").display().to_string()),
    };
    let files = settings_files(&env);
    let user = home.join(".claude/settings.json");
    assert_eq!(files.iter().filter(|f| **f == user).count(), 1, "{files:?}");
}

#[test]
fn on_windows_a_hook_inherits_the_users_path() {
    let env = |pairs: &[(&str, &str)]| Env {
        vars: pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        cwd: None,
    };
    let shell = env(&[("PATH", r"C:\Windows;C:\bin")]);
    assert_eq!(bare_path(&shell, true), r"C:\Windows;C:\bin");
    assert_eq!(bare_path(&shell, false), BARE_PATH);
    let set = env(&[("PATH", r"C:\bin"), ("CHAPPE_DOCTOR_HOOK_PATH", "/x")]);
    assert_eq!(bare_path(&set, true), "/x");
}

#[test]
fn without_home_the_doctor_uses_userprofile_and_appdata() {
    let profile = temp_dir("profile");
    let appdata = temp_dir("appdata");
    std::fs::create_dir_all(appdata.join("chappe")).unwrap();
    std::fs::write(appdata.join("chappe/host-token"), "h".repeat(40)).unwrap();
    std::fs::create_dir_all(profile.join(".claude")).unwrap();
    std::fs::write(
        profile.join(".claude/settings.json"),
        r#"{"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "PATH=$HOME/.local/bin:$PATH chappe hook claude SessionStart"}]}]}}"#,
    )
    .unwrap();
    let mut vars = std::collections::HashMap::new();
    vars.insert("USERPROFILE".to_string(), profile.display().to_string());
    vars.insert("APPDATA".into(), appdata.display().to_string());
    vars.insert("PATH".into(), String::new());
    vars.insert("CHAPPE_DOCTOR_HOOK_PATH".into(), "/nonexistent".into());
    let env = Env { vars, cwd: None };
    let mut out = Vec::new();
    run(&env, &mut out);
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("hook in ~/.claude/settings.json"), "{text}");
    assert!(
        text.contains(&format!("PATH={}/.local/bin:", profile.display())),
        "{text}"
    );
    assert!(!text.contains("no place to look"), "{text}");
    assert!(
        text.contains(&format!("{}/chappe/host-token", appdata.display())),
        "{text}"
    );
}

#[test]
fn the_doctor_without_hooks_or_tokens_says_what_is_missing_and_never_prints_a_token() {
    let home = temp_dir("bare");
    let mut vars = std::collections::HashMap::new();
    vars.insert("HOME".to_string(), home.display().to_string());
    vars.insert("PATH".into(), String::new());
    vars.insert("CHAPPE_DOCTOR_HOOK_PATH".into(), "/nonexistent".into());
    // Not the temp dir: on Windows it is under the real home, whose settings the walk would find.
    let env = Env {
        vars,
        cwd: Some("/nonexistent-doctor-cwd".into()),
    };
    let mut out = Vec::new();
    let code = run(&env, &mut out);
    let text = String::from_utf8(out).unwrap();
    assert_eq!(code, 1, "{text}");
    assert!(
        text.contains("no hook `chappe hook claude <Event>`"),
        "{text}"
    );
    assert!(text.contains("FAIL  agent token"), "{text}");
    assert!(
        text.contains("host token") && text.contains("FAIL  service address"),
        "{text}"
    );
    assert!(
        text.contains("project of this directory")
            && text.contains("CHAPPE_PROJECTS_ROOT is not set"),
        "{text}"
    );
    assert!(text.contains("not working"), "{text}");
}

#[test]
fn the_env_of_a_claude_code_settings_file_is_read() {
    let text = r#"{"env": {"CHAPPE_URL": "https://bus.example", "N": 3}, "hooks": {}}"#;
    assert_eq!(
        settings_env_in(text, "CHAPPE_URL").as_deref(),
        Some("https://bus.example")
    );
    assert_eq!(settings_env_in(text, "N"), None, "only strings");
    assert_eq!(settings_env_in(text, "CHAPPE_PROJECT"), None);
    assert_eq!(settings_env_in("not json", "CHAPPE_URL"), None);
}

#[test]
fn a_plain_shell_is_judged_by_what_a_session_of_the_tool_would_have() {
    let home = temp_dir("plain");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::write(
        home.join(".claude/settings.json"),
        r#"{"env": {"CHAPPE_URL": "http://127.0.0.1:9", "CHAPPE_PROJECTS_ROOT": "/work"}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(home.join(".config/chappe")).unwrap();
    std::fs::write(home.join(".config/chappe/token.claude"), "t".repeat(64)).unwrap();
    let mut vars = std::collections::HashMap::new();
    vars.insert("HOME".to_string(), home.display().to_string());
    vars.insert("PATH".into(), String::new());
    vars.insert("CHAPPE_DOCTOR_HOOK_PATH".into(), "/nonexistent".into());
    let env = Env {
        vars,
        cwd: Some("/nonexistent-doctor-cwd".into()),
    };
    let mut out = Vec::new();
    run(&env, &mut out);
    let text = String::from_utf8(out).unwrap();
    assert!(!text.contains("FAIL  agent token"), "{text}");
    assert!(!text.contains("FAIL  service address"), "{text}");
    assert!(
        text.contains("ok    service address") && text.contains("settings.json"),
        "says where the address came from: {text}"
    );
    assert!(
        text.contains("agent token") && text.contains("token.claude"),
        "{text}"
    );
    assert!(
        !text.contains(&"t".repeat(64)),
        "never prints a token: {text}"
    );
}

#[test]
fn the_hook_of_another_tool_is_not_taken_for_ours() {
    let text = r#"{"hooks": {
        "PreToolUse": [{"hooks": [{"type": "command", "command": "rtk hook claude"}]}],
        "Stop": [{"hooks": [{"type": "command", "command": "PATH=$HOME/.local/bin:$PATH chappe hook claude Stop"},
                            {"type": "command", "command": "\"C:\\Users\\dev\\bin\\chappe.exe\" hook claude SessionStart"}]}]
    }}"#;
    let found = hook_commands_in(text);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found.iter().all(|c| !c.starts_with("rtk")), "{found:?}");
}

/// The same table is pinned in `chappe-host` (`host_token_candidates` there).
#[test]
fn host_token_candidates_are_one_ordered_list() {
    let t = |pairs: &[(&str, &str)]| {
        host_token_candidates(&Env {
            vars: pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            cwd: None,
        })
    };
    assert_eq!(
        t(&[("XDG_CONFIG_HOME", "/x"), ("APPDATA", "/a"), ("HOME", "/h")]),
        [
            "/x/chappe/host-token",
            "/a/chappe/host-token",
            "/h/.config/chappe/host-token"
        ]
    );
    assert_eq!(
        t(&[("APPDATA", "/a"), ("USERPROFILE", "/h")]),
        ["/a/chappe/host-token", "/h/.config/chappe/host-token"]
    );
    assert_eq!(
        t(&[("USERPROFILE", "/h")]),
        ["/h/.config/chappe/host-token"]
    );
    assert_eq!(t(&[("XDG_CONFIG_HOME", "/x")]), ["/x/chappe/host-token"]);
    assert!(t(&[]).is_empty());
}

#[test]
fn a_host_token_under_home_config_is_found_when_appdata_is_set() {
    let home = temp_dir("hc-home");
    let appdata = temp_dir("hc-appdata");
    std::fs::create_dir_all(home.join(".config/chappe")).unwrap();
    std::fs::write(home.join(".config/chappe/host-token"), "h".repeat(40)).unwrap();
    let mut vars = std::collections::HashMap::new();
    vars.insert("USERPROFILE".to_string(), home.display().to_string());
    vars.insert("APPDATA".into(), appdata.display().to_string());
    vars.insert("PATH".into(), String::new());
    vars.insert("CHAPPE_DOCTOR_HOOK_PATH".into(), "/nonexistent".into());
    let mut out = Vec::new();
    run(&Env { vars, cwd: None }, &mut out);
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.contains(&format!("{}/.config/chappe/host-token", home.display())),
        "{text}"
    );
    assert!(!text.contains("none in"), "{text}");
}

/// A git repository in `dir` whose `origin` is `url`; false when git is not available.
fn git_repo(dir: &Path, url: &str) -> bool {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    git(&["init", "-q"]) && git(&["remote", "add", "origin", url])
}

#[test]
fn the_doctor_says_the_origin_remote_decided_the_project_and_never_prints_its_address() {
    let root = temp_dir("remote-root");
    let checkout = root.join("old-name");
    std::fs::create_dir_all(checkout.join("src")).unwrap();
    // Credentials put together at run time, so that no literal looks like a password.
    let (user, secret) = (
        format!("usr{}x", std::process::id()),
        format!("pw{}z", std::process::id()),
    );
    let url = format!("https://{user}:{secret}@forge.example/owner/Renamed.git");
    if !git_repo(&checkout, &url) {
        eprintln!("git is not available: skipped");
        return;
    }
    let mut vars = std::collections::HashMap::new();
    vars.insert("HOME".to_string(), root.display().to_string());
    vars.insert("PATH".into(), String::new());
    vars.insert("CHAPPE_DOCTOR_HOOK_PATH".into(), "/nonexistent".into());
    vars.insert("CHAPPE_PROJECTS_ROOT".into(), root.display().to_string());
    let env = Env {
        vars,
        cwd: Some(checkout.join("src").display().to_string()),
    };
    let mut out = Vec::new();
    run(&env, &mut out);
    let text = String::from_utf8(out).unwrap();
    let line = text
        .lines()
        .find(|l| l.contains("project of this directory"))
        .unwrap_or_default();
    assert!(
        line.contains("renamed (roles dev)") && line.contains("origin remote"),
        "{text}"
    );
    let follows = |text: &str| {
        text.lines()
            .find(|l| l.contains("project follows the session"))
            .unwrap_or_default()
            .to_string()
    };
    let line = follows(&text);
    assert!(
        line.starts_with("ok") && line.contains("CHAPPE_PROJECT_MAP") && line.contains("origin"),
        "{text}"
    );
    // An explicit project stays.
    let mut explicit = env.clone();
    for (k, v) in [("CHAPPE_PROJECT", "demo"), ("CHAPPE_ROLES", "dev")] {
        explicit.vars.insert(k.into(), v.into());
    }
    let mut out = Vec::new();
    run(&explicit, &mut out);
    let other = String::from_utf8(out).unwrap();
    assert!(follows(&other).contains("CHAPPE_PROJECT is set"), "{other}");
    assert!(
        !text.contains(&user) && !text.contains(&secret) && !text.contains("forge.example"),
        "{text}"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn hooks_of_antigravity_are_found_in_a_hooks_file_with_their_events() {
    // The shape `agy` reads: a hook name, its events, and for tool events a matcher group.
    let text = r#"{
        "chappe": {
            "SessionStart": [{"type": "command", "command": "PATH=$HOME/.local/bin:$PATH chappe hook antigravity SessionStart"}],
            "PreInvocation": [{"command": "chappe hook antigravity PreInvocation"}]
        },
        "other": {"PreInvocation": [{"type": "command", "command": "bash ./state.sh session"}]},
        "off": {"enabled": false, "Stop": [{"command": "chappe hook antigravity Stop"}]},
        "tools": {"PostToolUse": [{"matcher": ".*", "hooks": [{"command": "/opt/bin/chappe hook antigravity PostToolUse"}]}]}
    }"#;
    let mut found = antigravity::hooks_in(text);
    found.sort();
    assert_eq!(
        found,
        [
            (
                "PostToolUse".to_string(),
                "/opt/bin/chappe hook antigravity PostToolUse".to_string()
            ),
            (
                "PreInvocation".to_string(),
                "chappe hook antigravity PreInvocation".to_string()
            ),
            (
                "SessionStart".to_string(),
                "PATH=$HOME/.local/bin:$PATH chappe hook antigravity SessionStart".to_string()
            ),
        ]
    );
    assert!(antigravity::hooks_in("not json").is_empty());
    // A hook of Claude Code is not one of Antigravity.
    assert!(
        antigravity::hooks_in(r#"{"x": {"Stop": [{"command": "chappe hook claude Stop"}]}}"#)
            .is_empty()
    );
}

#[test]
fn the_events_of_the_template_that_no_antigravity_hook_covers_are_named() {
    let hook = |e: &str| (e.to_string(), format!("chappe hook antigravity {e}"));
    let table = [
        (Vec::new(), vec!["SessionStart", "PreInvocation"]),
        (vec![hook("SessionStart")], vec!["PreInvocation"]),
        (vec![hook("PreInvocation")], vec!["SessionStart"]),
        (vec![hook("SessionStart"), hook("PreInvocation")], vec![]),
    ];
    for (found, want) in table {
        assert_eq!(antigravity::missing_events(&found), want, "{found:?}");
    }
}

#[cfg(unix)]
#[test]
fn the_doctor_checks_the_antigravity_hooks_where_agy_is_installed() {
    let home = temp_dir("agy-home");
    let bin = temp_dir("agy-bin");
    executable(&bin, "agy");
    executable(&bin, "chappe");
    let env = Env {
        vars: [
            ("HOME".to_string(), home.display().to_string()),
            ("PATH".into(), bin.display().to_string()),
            ("CHAPPE_DOCTOR_HOOK_PATH".into(), "/usr/bin:/bin".into()),
        ]
        .into(),
        cwd: Some("/nonexistent-doctor-cwd".into()),
    };
    let doctor = |env: &Env| {
        let mut out = Vec::new();
        run(env, &mut out);
        String::from_utf8(out).unwrap()
    };

    // Installed, no hooks: its sessions do not register by themselves.
    let text = doctor(&env);
    assert!(
        text.contains("warn  hooks of Antigravity CLI")
            && text.contains("no hook `chappe hook antigravity <Event>`"),
        "{text}"
    );

    // A hook whose PATH lacks chappe fails; the missing event is named.
    std::fs::create_dir_all(home.join(".gemini/config")).unwrap();
    std::fs::write(
        home.join(".gemini/config/hooks.json"),
        r#"{"chappe": {"SessionStart": [{"command": "chappe hook antigravity SessionStart"}]}}"#,
    )
    .unwrap();
    let text = doctor(&env);
    assert!(
        text.contains("FAIL  agy hook in ~/.gemini/config/hooks.json")
            && text.contains("`chappe` is not found with PATH=/usr/bin:/bin"),
        "{text}"
    );
    assert!(text.contains("no hook for PreInvocation"), "{text}");

    // The template's form: the command sets its own PATH.
    std::fs::write(
        home.join(".gemini/config/hooks.json"),
        format!(
            r#"{{"chappe": {{"SessionStart": [{{"command": "PATH={0}:$PATH chappe hook antigravity SessionStart"}}],
                "PreInvocation": [{{"command": "PATH={0}:$PATH chappe hook antigravity PreInvocation"}}]}}}}"#,
            bin.display()
        ),
    )
    .unwrap();
    let text = doctor(&env);
    assert!(
        text.contains("ok    agy hook in ~/.gemini/config/hooks.json"),
        "{text}"
    );
    assert!(!text.contains("hooks of Antigravity CLI"), "{text}");
}

#[test]
fn without_agy_and_its_hooks_the_doctor_says_nothing_about_it() {
    let home = temp_dir("no-agy");
    let env = Env {
        vars: [
            ("HOME".to_string(), home.display().to_string()),
            ("PATH".into(), String::new()),
            ("CHAPPE_DOCTOR_HOOK_PATH".into(), "/nonexistent".into()),
        ]
        .into(),
        cwd: Some("/nonexistent-doctor-cwd".into()),
    };
    let mut out = Vec::new();
    run(&env, &mut out);
    let text = String::from_utf8(out).unwrap();
    assert!(!text.contains("Antigravity"), "{text}");
}

#[test]
fn the_doctor_names_a_claude_config_directory_without_the_chappe_hooks() {
    let home = temp_dir("config-dirs");
    let hooks = r#"{"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "chappe hook claude SessionStart"}]}]}}"#;
    let write = |dir: &str, file: &str, text: &str| {
        std::fs::create_dir_all(home.join(dir)).unwrap();
        std::fs::write(home.join(dir).join(file), text).unwrap();
    };
    write(".claude", "settings.json", hooks);
    write(".claude-work", "settings.json", "{}");
    write(".claude-ready", "settings.json", hooks);
    write(".claude-bare", ".claude.json", "{}");
    write("elsewhere/profile", "settings.json", "{}");
    // Not a config directory: nothing of Claude Code in it.
    std::fs::create_dir_all(home.join(".claude-notes")).unwrap();
    let mut vars = std::collections::HashMap::new();
    vars.insert("HOME".to_string(), home.display().to_string());
    vars.insert("PATH".into(), String::new());
    vars.insert("CHAPPE_DOCTOR_HOOK_PATH".into(), "/nonexistent".into());
    vars.insert(
        "CLAUDE_CONFIG_DIR".into(),
        home.join("elsewhere/profile").display().to_string(),
    );
    let env = Env {
        vars,
        cwd: Some("/nonexistent-doctor-cwd".into()),
    };

    assert_eq!(
        config_dirs::extra_dirs(&env),
        [
            ".claude-bare",
            ".claude-ready",
            ".claude-work",
            "elsewhere/profile"
        ]
        .map(|d| home.join(d))
    );

    let mut out = Vec::new();
    run(&env, &mut out);
    let text = String::from_utf8(out).unwrap();
    let line = |dir: &str| text.lines().find(|l| l.contains(dir)).unwrap_or("");
    for dir in [".claude-work", ".claude-bare", "profile"] {
        assert!(line(dir).starts_with("warn"), "{dir}: {text}");
        assert!(line(dir).contains("no hook `chappe hook claude"), "{text}");
    }
    assert!(line(".claude-ready").starts_with("ok"), "{text}");
    assert!(!text.contains(".claude-notes"), "{text}");
}
