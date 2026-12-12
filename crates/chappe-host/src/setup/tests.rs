use std::collections::HashMap;

use super::*;

/// A machine made of a few facts.
#[derive(Default)]
struct FakeProbe {
    programs: Vec<&'static str>,
    files: HashMap<PathBuf, String>,
    modes: HashMap<PathBuf, u32>,
}

impl Probe for FakeProbe {
    fn find_program(&self, program: &str) -> bool {
        self.programs.contains(&program)
    }
    fn read(&self, path: &Path) -> Option<String> {
        self.files.get(path).cloned()
    }
    fn exists(&self, path: &Path) -> bool {
        self.files.contains_key(path)
    }
    fn mode(&self, path: &Path) -> Option<u32> {
        self.modes.get(path).copied()
    }
}

fn inputs() -> Inputs {
    Inputs {
        tools: vec![
            ("claude".into(), "claude".into()),
            ("codex".into(), "/opt/codex".into()),
        ],
        host_token_file: Some("/made/up/host-token".into()),
        config_dir: Some("/made/up/chappe".into()),
        claude_settings: Some("/made/up/settings.json".into()),
    }
}

/// A token value, built at run time so no secret-looking literal is in the source.
fn token_value() -> String {
    "7f".repeat(32)
}

fn checks(report: &Value) -> Vec<(String, Value, String)> {
    report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["name"].as_str().unwrap().to_string(),
                c["ok"].clone(),
                c["detail"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[test]
fn a_machine_set_up_well_reports_every_check_ok() {
    let probe = FakeProbe {
        programs: vec!["chappe", "claude", "/opt/codex"],
        files: [
            (
                "/made/up/settings.json",
                r#"{"command":"chappe hook claude Wait"}"#.to_string(),
            ),
            ("/made/up/chappe/token", token_value()),
            ("/made/up/chappe/token.codex", token_value()),
        ]
        .into_iter()
        .map(|(p, t)| (PathBuf::from(p), t))
        .collect(),
        modes: [(PathBuf::from("/made/up/host-token"), 0o100600)].into(),
    };
    let report = report(&inputs(), &probe);
    assert_eq!(report["os"], std::env::consts::OS);
    assert_eq!(report["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(report["served_tools"], json!(["claude", "codex"]));
    assert_eq!(
        report["tools"],
        json!({"claude": {"binary_found": true}, "codex": {"binary_found": true}})
    );
    assert_eq!(
        checks(&report),
        vec![
            ("host_token_file".into(), json!(true), "mode 600".into()),
            (
                "hooks_on_path".into(),
                json!(true),
                "chappe is on the PATH of the daemon".into()
            ),
            ("wait_hook".into(), json!(true), "configured".into()),
            (
                "token_files".into(),
                json!(true),
                "a shared token; tokens for codex".into()
            ),
        ]
    );
    // Never a token value or a path.
    let text = report.to_string();
    assert!(!text.contains(&token_value()), "{text}");
    assert!(!text.contains("/made/up"), "{text}");
}

#[test]
fn a_broken_machine_says_what_is_wrong() {
    let probe = FakeProbe {
        programs: vec!["claude"],
        files: [(PathBuf::from("/made/up/settings.json"), "{}".to_string())].into(),
        modes: [(PathBuf::from("/made/up/host-token"), 0o100644)].into(),
    };
    let report = report(&inputs(), &probe);
    assert_eq!(report["tools"]["codex"]["binary_found"], json!(false));
    let oks: Vec<(String, Value)> = checks(&report)
        .into_iter()
        .map(|(n, ok, _)| (n, ok))
        .collect();
    assert_eq!(
        oks,
        vec![
            ("host_token_file".into(), json!(false)),
            ("hooks_on_path".into(), json!(false)),
            ("wait_hook".into(), json!(false)),
            ("token_files".into(), json!(false)),
        ]
    );
    assert!(checks(&report)[0].2.contains("mode 644"));
}

#[test]
fn what_cannot_be_told_is_null() {
    let probe = FakeProbe::default();
    let unknown = Inputs {
        host_token_file: None,
        config_dir: None,
        claude_settings: None,
        ..inputs()
    };
    let oks: Vec<Value> = checks(&report(&unknown, &probe))
        .into_iter()
        .map(|(_, ok, _)| ok)
        .collect();
    assert_eq!(
        oks,
        vec![Value::Null, json!(false), Value::Null, Value::Null]
    );
    // A token file whose mode cannot be read (Windows) is not a failure either.
    let c = checks(&report(&inputs(), &probe));
    assert_eq!(c[0].1, Value::Null);
}
