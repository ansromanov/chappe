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
