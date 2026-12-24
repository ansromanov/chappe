use crate::Env;

fn env_of(pairs: &[(&str, &str)]) -> Env {
    Env {
        vars: pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        cwd: None,
    }
}

#[test]
fn a_headless_run_is_told_from_an_interactive_one_by_its_environment() {
    for (vars, headless) in [
        (vec![], false),
        // An interactive Claude Code session.
        (
            vec![("CLAUDECODE", "1"), ("CLAUDE_CODE_ENTRYPOINT", "cli")],
            false,
        ),
        // `claude -p`.
        (
            vec![("CLAUDECODE", "1"), ("CLAUDE_CODE_ENTRYPOINT", "sdk-cli")],
            true,
        ),
        // An app on the Agent SDK may be interactive: it says so itself.
        (vec![("CLAUDE_CODE_ENTRYPOINT", "sdk-ts")], false),
        (
            vec![
                ("CLAUDE_CODE_ENTRYPOINT", "sdk-ts"),
                ("CHAPPE_EPHEMERAL", "1"),
            ],
            true,
        ),
        // CI jobs.
        (vec![("CI", "true")], true),
        (vec![("GITHUB_ACTIONS", "true")], true),
        (vec![("GITLAB_CI", "true")], true),
        (vec![("CI", "false")], false),
        (vec![("CI", "")], false),
        // The explicit setting wins either way.
        (vec![("CHAPPE_EPHEMERAL", "1")], true),
        (vec![("CHAPPE_EPHEMERAL", "yes")], true),
        (vec![("CHAPPE_EPHEMERAL", "0"), ("CI", "true")], false),
        (
            vec![
                ("CHAPPE_EPHEMERAL", "false"),
                ("CLAUDE_CODE_ENTRYPOINT", "sdk-cli"),
            ],
            false,
        ),
    ] {
        assert_eq!(env_of(&vars).headless(), headless, "{vars:?}");
    }
}

/// What a session served by `claude remote-control` has in the environment of its hooks. A
/// `claude -p` started inside it inherits all of it except `CLAUDE_PID`, which is its own.
fn remote_control_env(pid: &str) -> Env {
    env_of(&[
        ("CLAUDECODE", "1"),
        ("CLAUDE_CODE_ENTRYPOINT", "sdk-cli"),
        ("CLAUDE_CODE_ENVIRONMENT_KIND", "bridge"),
        ("CLAUDE_PID", pid),
    ])
}

fn processes(pid: u32) -> Option<Vec<String>> {
    let line = match pid {
        // The session of Remote Control.
        100 => {
            "claude --print --sdk-url https://api.example.com/s/1 --session-id cse_1 \
                --input-format stream-json --output-format stream-json"
        }
        // `claude -p` started inside it, even with a prompt that names the flag.
        200 => "claude -p explain --sdk-url --model haiku",
        // A script that feeds `claude -p` through the stream format.
        300 => "claude -p --input-format stream-json --output-format stream-json",
        _ => return None,
    };
    Some(line.split_whitespace().map(str::to_string).collect())
}

#[test]
fn a_remote_control_session_is_not_headless_and_a_run_inside_it_is() {
    for (pid, headless) in [
        ("100", false),
        ("200", true),
        ("300", true),
        // Not readable, or not a number: the entrypoint decides.
        ("999", true),
        ("", true),
        ("x", true),
    ] {
        assert_eq!(
            remote_control_env(pid).headless_with(processes),
            headless,
            "{pid}"
        );
    }
}

#[test]
fn the_explicit_setting_and_ci_win_over_remote_control() {
    for name in ["CHAPPE_EPHEMERAL", "CI"] {
        let mut env = remote_control_env("100");
        env.vars.insert(name.into(), "1".into());
        assert!(env.headless_with(processes), "{name}");
    }
}

#[test]
fn the_arguments_of_a_process_can_be_read() {
    let args = crate::headless::process_args(std::process::id()).expect("own arguments");
    assert!(args[0].contains("chappe"), "{args:?}");
}
