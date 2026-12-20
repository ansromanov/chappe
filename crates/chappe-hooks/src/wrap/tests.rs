use std::cell::RefCell;
use std::sync::Arc;

use super::*;
use crate::http::{FakeHttp, Method};

fn run_args(command: &[&str]) -> args::Run {
    args::Run {
        command: command.iter().map(|s| s.to_string()).collect(),
        ..args::Run::default()
    }
}

fn placed(project: &str, roles: &[&str]) -> Result<Placement, String> {
    Ok(Placement {
        project: project.into(),
        roles: roles.iter().map(|r| r.to_string()).collect(),
        why: "test".into(),
    })
}

fn place(worktree: &str, branch: Option<&str>) -> Option<Place> {
    Some(Place {
        worktree: worktree.into(),
        branch: branch.map(str::to_string),
    })
}

#[test]
fn the_plan_takes_project_and_roles_from_the_directory_and_branch_and_worktree_from_git() {
    let plan = plan(
        &run_args(&["codex"]),
        placed("demo", &["audio", "dev"]),
        place("/work/demo", Some("feat/x")),
        Some("/work/demo/sub"),
    )
    .unwrap();
    assert_eq!(plan.project, "demo");
    assert_eq!(plan.roles, ["audio", "dev"]);
    assert_eq!(plan.branch.as_deref(), Some("feat/x"));
    assert_eq!(plan.worktree.as_deref(), Some("/work/demo"));
}

#[test]
fn flags_win_and_a_given_project_needs_no_root() {
    let mut args = run_args(&["codex"]);
    args.project = Some("other".into());
    let plan = plan(&args, Err("no root".into()), None, Some("/tmp/x")).unwrap();
    assert_eq!(
        (plan.project.as_str(), plan.roles),
        ("other", vec!["dev".to_string()])
    );
    // Not in a repository: no branch, and the working directory is the worktree.
    assert_eq!(
        (plan.branch, plan.worktree.as_deref()),
        (None, Some("/tmp/x"))
    );
    args.roles = vec!["kernel".into()];
    let plan = super::plan(&args, placed("demo", &["audio", "dev"]), None, None).unwrap();
    assert_eq!(
        (plan.project.as_str(), plan.roles),
        ("other", vec!["kernel".to_string()])
    );
}

#[test]
fn without_a_project_the_placement_error_says_why() {
    let err = plan(
        &run_args(&["codex"]),
        Err("CHAPPE_PROJECTS_ROOT is not set".into()),
        None,
        None,
    )
    .unwrap_err();
    assert!(err.contains("CHAPPE_PROJECTS_ROOT"), "{err}");
}

/// A child that exits with `code` after `polls` timeouts.
struct FakeChild {
    polls: usize,
    code: i32,
    /// Where the command is at each beat, in order; the last one repeats.
    places: Vec<Option<Place>>,
    asked: std::cell::Cell<usize>,
}

impl Child for FakeChild {
    fn place(&self) -> Option<Place> {
        let i = self.asked.get();
        self.asked.set(i + 1);
        self.places
            .get(i.min(self.places.len().saturating_sub(1)))
            .cloned()
            .flatten()
    }

    fn poll(&mut self, _wait: Duration) -> Result<Option<i32>, String> {
        if self.polls == 0 {
            return Ok(Some(self.code));
        }
        self.polls -= 1;
        Ok(None)
    }
}

#[derive(Default)]
struct FakeLauncher {
    spawned: RefCell<Vec<(Vec<String>, Option<String>)>>,
    polls: usize,
    code: i32,
    fail: bool,
    /// Where the command is at each beat, see [`FakeChild::place`].
    places: Vec<Option<Place>>,
}

impl Launcher for FakeLauncher {
    fn spawn(&self, command: &[String], handle: Option<&str>) -> Result<Box<dyn Child>, String> {
        self.spawned
            .borrow_mut()
            .push((command.to_vec(), handle.map(str::to_string)));
        if self.fail {
            return Err("no such command".into());
        }
        Ok(Box::new(FakeChild {
            polls: self.polls,
            code: self.code,
            places: self.places.clone(),
            asked: Default::default(),
        }))
    }
}

fn the_plan() -> Plan {
    Plan {
        project: "demo".into(),
        roles: vec!["dev".into()],
        branch: Some("feat/x".into()),
        worktree: Some("/work/demo".into()),
    }
}

fn client(fake: &Arc<FakeHttp>) -> Client {
    Client::with_http("http://bus.invalid", "tok".into(), Box::new(fake.clone()))
}

fn shape(fake: &FakeHttp) -> Vec<(Method, String)> {
    fake.sent()
        .iter()
        .map(|r| {
            (
                r.method,
                r.url.trim_start_matches("http://bus.invalid").to_string(),
            )
        })
        .collect()
}

fn env() -> Env {
    Env {
        vars: HashMap::new(),
        cwd: Some("/work/demo".into()),
    }
}

#[test]
fn the_child_runs_registered_beats_while_it_runs_and_leaves_with_its_exit_code() {
    let fake = Arc::new(
        FakeHttp::default()
            .answer(200, r#"{"handle":"dev-1a2b"}"#)
            .answer(200, "")
            .answer(200, "")
            .answer(204, ""),
    );
    let launcher = FakeLauncher {
        polls: 2,
        code: 7,
        ..FakeLauncher::default()
    };
    let mut err = Vec::new();
    let code = supervise(
        Ok(&client(&fake)),
        &the_plan(),
        &run_args(&["codex", "--x"]),
        &env(),
        &launcher,
        &mut err,
    );
    assert_eq!(code, 7);
    assert_eq!(
        launcher.spawned.into_inner(),
        vec![(
            vec!["codex".to_string(), "--x".to_string()],
            Some("dev-1a2b".to_string())
        )]
    );
    assert_eq!(
        shape(&fake),
        vec![
            (Method::Post, "/v1/sessions".to_string()),
            (Method::Post, "/v1/sessions/dev-1a2b/beat".to_string()),
            (Method::Post, "/v1/sessions/dev-1a2b/beat".to_string()),
            (Method::Delete, "/v1/sessions/dev-1a2b".to_string()),
        ]
    );
    let body: serde_json::Value =
        serde_json::from_str(fake.sent()[0].body.as_deref().unwrap()).unwrap();
    assert_eq!(body["project"], "demo");
    assert_eq!(body["roles"], serde_json::json!(["dev"]));
    assert_eq!(body["branch"], "feat/x");
    assert_eq!(body["worktree"], "/work/demo");
    assert!(err.is_empty(), "{}", String::from_utf8_lossy(&err));
}

#[test]
fn a_bus_that_is_down_costs_one_warning_and_the_child_still_runs() {
    let fake = Arc::new(FakeHttp::default().fail("connection refused"));
    let launcher = FakeLauncher {
        polls: 3,
        code: 0,
        ..FakeLauncher::default()
    };
    let mut err = Vec::new();
    let code = supervise(
        Ok(&client(&fake)),
        &the_plan(),
        &run_args(&["codex"]),
        &env(),
        &launcher,
        &mut err,
    );
    assert_eq!(code, 0);
    assert_eq!(
        launcher.spawned.into_inner(),
        vec![(vec!["codex".to_string()], None)]
    );
    // Nothing but the failed registration: no beats, no leave.
    assert_eq!(
        shape(&fake),
        vec![(Method::Post, "/v1/sessions".to_string())]
    );
    let err = String::from_utf8(err).unwrap();
    assert_eq!(err.lines().count(), 1, "{err}");
    assert!(err.starts_with("chappe: not on the bus"), "{err}");
}

#[test]
fn no_token_means_no_client_and_the_same_warning() {
    let launcher = FakeLauncher {
        code: 3,
        ..FakeLauncher::default()
    };
    let mut err = Vec::new();
    let code = supervise(
        Err("no token".into()),
        &the_plan(),
        &run_args(&["codex"]),
        &env(),
        &launcher,
        &mut err,
    );
    assert_eq!(code, 3);
    assert_eq!(launcher.spawned.into_inner().len(), 1);
    assert_eq!(String::from_utf8(err).unwrap().lines().count(), 1);
}

#[test]
fn a_refused_registration_warns_with_the_reason_and_runs_the_child() {
    let fake = Arc::new(FakeHttp::default().answer(422, r#"{"error":"unknown role"}"#));
    let launcher = FakeLauncher::default();
    let mut err = Vec::new();
    supervise(
        Ok(&client(&fake)),
        &the_plan(),
        &run_args(&["codex"]),
        &env(),
        &launcher,
        &mut err,
    );
    assert!(String::from_utf8(err).unwrap().contains("unknown role"));
    assert_eq!(launcher.spawned.into_inner().len(), 1);
}

#[test]
fn a_command_that_cannot_start_leaves_the_bus_and_exits_127() {
    let fake = Arc::new(
        FakeHttp::default()
            .answer(200, r#"{"handle":"dev-1a2b"}"#)
            .answer(204, ""),
    );
    let launcher = FakeLauncher {
        fail: true,
        ..FakeLauncher::default()
    };
    let mut err = Vec::new();
    let code = supervise(
        Ok(&client(&fake)),
        &the_plan(),
        &run_args(&["nope"]),
        &env(),
        &launcher,
        &mut err,
    );
    assert_eq!(code, 127);
    assert_eq!(
        shape(&fake).last(),
        Some(&(Method::Delete, "/v1/sessions/dev-1a2b".to_string()))
    );
    assert!(String::from_utf8(err).unwrap().contains("no such command"));
}

#[cfg(unix)]
#[test]
fn the_real_launcher_passes_the_exit_code_and_the_handle_through() {
    // `sh` is on every Unix; a Windows runner has no such shell, hence the cfg.
    let launcher = RealLauncher::new();
    let command: Vec<String> = ["sh", "-c", "test \"$CHAPPE_HANDLE\" = dev-1a2b && exit 5"]
        .map(String::from)
        .to_vec();
    let mut child = launcher.spawn(&command, Some("dev-1a2b")).unwrap();
    let mut code = None;
    for _ in 0..200 {
        if let Some(c) = child.poll(Duration::from_millis(50)).unwrap() {
            code = Some(c);
            break;
        }
    }
    assert_eq!(code, Some(5));
    let missing = launcher.spawn(&["chappe-no-such-command".to_string()], None);
    assert!(missing.is_err());
}

#[test]
fn a_branch_the_command_switched_to_goes_with_the_next_beat_once() {
    let fake = Arc::new(
        FakeHttp::default()
            .answer(200, r#"{"handle":"dev-1a2b"}"#)
            .answer(200, "")
            .answer(200, "")
            .answer(200, "")
            .answer(204, ""),
    );
    // Three beats: still on feat/x (unknown place), then on fix/y twice.
    let launcher = FakeLauncher {
        polls: 3,
        places: vec![
            None,
            place("/work/demo", Some("fix/y")),
            place("/work/demo", Some("fix/y")),
        ],
        ..FakeLauncher::default()
    };
    let mut err = Vec::new();
    supervise(
        Ok(&client(&fake)),
        &the_plan(),
        &run_args(&["codex"]),
        &env(),
        &launcher,
        &mut err,
    );
    let sent = fake.sent();
    let bodies: Vec<Option<serde_json::Value>> = sent[1..4]
        .iter()
        .map(|r| r.body.as_deref().map(|b| serde_json::from_str(b).unwrap()))
        .collect();
    // Unknown: an empty beat; switched: the place; the same again: an empty beat.
    assert_eq!(
        bodies,
        vec![
            None,
            Some(serde_json::json!({"worktree": "/work/demo", "branch": "fix/y"})),
            None
        ]
    );
}

#[test]
fn a_command_whose_place_is_unknown_only_beats() {
    let fake = Arc::new(
        FakeHttp::default()
            .answer(200, r#"{"handle":"dev-1a2b"}"#)
            .answer(200, "")
            .answer(204, ""),
    );
    let launcher = FakeLauncher {
        polls: 1,
        ..FakeLauncher::default()
    };
    supervise(
        Ok(&client(&fake)),
        &the_plan(),
        &run_args(&["codex"]),
        &env(),
        &launcher,
        &mut Vec::new(),
    );
    assert_eq!(fake.sent()[1].body, None);
}
