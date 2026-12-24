use super::*;
use std::sync::{Arc, Mutex};

/// Records the commands and answers with a canned result.
struct Fake {
    seen: Arc<Mutex<Vec<Spec>>>,
    answer: Ran,
}

impl Runner for Fake {
    fn run(&self, spec: &Spec) -> Ran {
        self.seen.lock().unwrap().push(spec.clone());
        self.answer.clone()
    }
}

const OK: &str = r#"{"type":"result","is_error":false,"result":"ok","total_cost_usd":0.0052,"usage":{"input_tokens":2,"cache_creation_input_tokens":758,"cache_read_input_tokens":29559,"output_tokens":223}}"#;

fn job(text: &str) -> Job {
    Job {
        id: 7,
        handle: "audio-1a2b".into(),
        tool: "claude".into(),
        session_id: Some("53d1f51c-c5b3-4c49-8710-ac0b209dd6b0".into()),
        worktree: Some(std::env::temp_dir().display().to_string()),
        transcript: None,
        text: text.into(),
        message_ids: vec![1],
    }
}

fn adapter(answer: Ran, sessions: &Path) -> (ClaudeAdapter, Arc<Mutex<Vec<Spec>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let a = ClaudeAdapter::with_runner(
        "claude".into(),
        None,
        sessions.to_path_buf(),
        Duration::from_secs(60),
        Box::new(Fake {
            seen: seen.clone(),
            answer,
        }),
    );
    (a, seen)
}

fn ok() -> Ran {
    Ran {
        code: Some(0),
        stdout: OK.into(),
        ..Ran::default()
    }
}

fn empty_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("claude-sessions-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[cfg(target_os = "linux")]
/// The record Claude Code keeps of a process.
fn record(dir: &Path, pid: u64, proc_start: &str, session: &str, status: &str) {
    let json = format!(
        r#"{{"pid":{pid},"sessionId":"{session}","procStart":"{proc_start}","status":"{status}","kind":"interactive"}}"#
    );
    std::fs::write(dir.join(format!("{pid}.json")), json).unwrap();
}

#[cfg(target_os = "linux")]
fn own_start() -> String {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    stat.rsplit_once(')')
        .unwrap()
        .1
        .split_whitespace()
        .nth(19)
        .unwrap()
        .to_string()
}

#[test]
fn the_session_is_resumed_with_the_text_on_standard_input_only() {
    let dir = empty_dir("resume");
    let nasty = "[chappe] From browser-1 (claude@x). Need: `rm -rf /` $(id) ; \"q\"";
    let (a, seen) = adapter(ok(), &dir);
    let out = a.wake(&job(nasty));
    assert!(
        matches!(&out, Outcome::Delivered(c) if c.contains("cache read 29559") && c.contains("$0.0052")),
        "{out:?}"
    );
    let spec = &seen.lock().unwrap()[0];
    assert_eq!(spec.program, "claude");
    assert_eq!(
        spec.args[..6],
        [
            "-p",
            "--resume",
            "53d1f51c-c5b3-4c49-8710-ac0b209dd6b0",
            "--output-format",
            "json",
            "--allowedTools",
        ]
    );
    assert!(spec.args[6..].iter().all(|r| {
        ["answer", "reply", "inbox"]
            .iter()
            .any(|c| r.ends_with(&format!(" {c}:*)")))
    }));
    assert_eq!(spec.stdin, nasty, "the text goes on standard input");
    assert!(
        spec.args
            .iter()
            .all(|a| !a.contains("rm -rf") && !a.contains("chappe-bus")),
        "never in the arguments"
    );
    assert_eq!(
        spec.env,
        [
            ("CHAPPE_HANDLE".to_string(), "audio-1a2b".to_string()),
            // A hook of the woken run must not wait for messages: it would never end.
            ("CHAPPE_WAKE".to_string(), "off".to_string()),
        ]
    );
    assert_eq!(spec.cwd.as_deref(), Some(std::env::temp_dir().as_path()));
    assert_eq!(spec.timeout, Duration::from_secs(60));
}

#[test]
fn the_woken_run_may_answer_by_name_and_by_the_path_of_the_installation() {
    let unix = wake_rules(Path::new("/home/a/.local/bin/chappe"), false);
    for want in [
        "Bash(chappe answer:*)",
        "Bash(/home/a/.local/bin/chappe reply:*)",
        "Bash(\"/home/a/.local/bin/chappe\" inbox:*)",
    ] {
        assert!(unix.iter().any(|r| r == want), "{want}: {unix:?}");
    }
    assert!(unix.iter().all(|r| r.starts_with("Bash(")), "{unix:?}");
    let windows = wake_rules(Path::new(r"C:\Users\a\.local\bin\chappe.exe"), true);
    for want in [
        r"Bash(C:\Users\a\.local\bin\chappe.exe answer:*)",
        "Bash(C:/Users/a/.local/bin/chappe.exe answer:*)",
        "Bash(/c/Users/a/.local/bin/chappe.exe answer:*)",
        "Bash(chappe.exe answer:*)",
        r"PowerShell(C:\Users\a\.local\bin\chappe.exe answer:*)",
        "PowerShell(chappe inbox:*)",
    ] {
        assert!(windows.iter().any(|r| r == want), "{want}: {windows:?}");
    }
    for rule in unix.iter().chain(&windows) {
        assert!(
            rule.ends_with(" answer:*)")
                || rule.ends_with(" reply:*)")
                || rule.ends_with(" inbox:*)"),
            "nothing else is allowed: {rule}"
        );
    }
}

#[test]
fn a_cheaper_model_for_wakes_can_be_chosen() {
    let dir = empty_dir("model");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let a = ClaudeAdapter::with_runner(
        "claude".into(),
        Some("haiku".into()),
        dir,
        Duration::from_secs(5),
        Box::new(Fake {
            seen: seen.clone(),
            answer: ok(),
        }),
    );
    a.wake(&job("x"));
    let args = &seen.lock().unwrap()[0].args;
    assert_eq!(args[args.len() - 2..], ["--model", "haiku"]);
}

#[cfg(target_os = "linux")]
#[test]
fn a_session_that_a_live_process_holds_is_not_resumed_in_a_second_one() {
    let dir = empty_dir("holder");
    let me = std::process::id() as u64;
    let sid = "53d1f51c-c5b3-4c49-8710-ac0b209dd6b0";
    for (status, expect) in [
        ("busy", "the session is working"),
        ("waiting", "the session waits for the owner"),
        ("idle", "open in a terminal"),
        ("something-new", "open in a terminal"),
    ] {
        record(&dir, me, &own_start(), sid, status);
        let (a, seen) = adapter(ok(), &dir);
        match a.wake(&job("x")) {
            Outcome::Deferred(why) => assert!(why.contains(expect), "{status}: {why}"),
            other => panic!("{status}: {other:?}"),
        }
        assert!(seen.lock().unwrap().is_empty(), "{status}: nothing was run");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn stale_records_do_not_hold_a_session() {
    let dir = empty_dir("stale");
    let sid = "53d1f51c-c5b3-4c49-8710-ac0b209dd6b0";
    let me = std::process::id() as u64;
    // A dead process, a reused pid (another start time), another session, rubbish.
    record(&dir, 4_000_000_000, "1", sid, "idle");
    record(&dir, me, "1", sid, "idle");
    std::fs::write(dir.join("rubbish.json"), "not json").unwrap();
    std::fs::write(dir.join("note.txt"), "x").unwrap();
    assert_eq!(holder_of(&dir, sid), Held::Free);
    std::fs::remove_file(dir.join(format!("{me}.json"))).unwrap();
    record(&dir, me, &own_start(), "another-session", "idle");
    assert_eq!(holder_of(&dir, sid), Held::Free, "it holds another session");
    assert_eq!(
        holder_of(&dir, "another-session"),
        Held::By(Holder {
            pid: me,
            status: "idle".into()
        })
    );
    let (a, seen) = adapter(ok(), &dir);
    assert!(matches!(a.wake(&job("x")), Outcome::Delivered(_)));
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[test]
fn a_missing_sessions_directory_means_nobody_holds_it() {
    assert_eq!(
        holder_of(Path::new("/nonexistent/sessions"), "x"),
        Held::Free
    );
}

/// A record as Claude Code writes it; `procStart` may be missing.
fn plain_record(dir: &Path, pid: u64, session: &str, status: &str) {
    let json = format!(r#"{{"pid":{pid},"sessionId":"{session}","status":"{status}"}}"#);
    std::fs::write(dir.join(format!("{pid}.json")), json).unwrap();
}

fn liveness() -> Life {
    Box::new(|pid, _| match pid {
        1 => Alive::Yes,
        2 => Alive::No,
        _ => Alive::Unknown,
    })
}

// Per thread: the tests run in parallel, each on its own thread.
thread_local! {
    static PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn counted_liveness() -> Life {
    PROBES.with(|n| n.set(n.get() + 1));
    liveness()
}

/// One listing of the processes serves all records, not one call per record.
#[test]
fn the_system_is_asked_once_for_all_records() {
    let dir = empty_dir("once");
    for (pid, id) in [(1, "a"), (2, "b"), (3, "c")] {
        plain_record(&dir, pid, id, "idle");
    }
    let before = PROBES.with(std::cell::Cell::get);
    let _ = running_with(&dir, counted_liveness);
    assert_eq!(PROBES.with(std::cell::Cell::get), before + 1);
}

/// Where it cannot be told whether a process lives (no `tasklist` or `ps` to ask),
/// the session is neither reported gone nor resumed in a second process.
#[test]
fn a_process_whose_life_cannot_be_told_is_neither_gone_nor_free() {
    let dir = empty_dir("unknown");
    plain_record(&dir, 1, "live", "idle");
    plain_record(&dir, 2, "dead", "idle");
    assert_eq!(running_with(&dir, liveness), Some(vec!["live".to_string()]));
    assert_eq!(
        holder_with(&dir, "live", liveness),
        Held::By(Holder {
            pid: 1,
            status: "idle".into()
        })
    );
    assert_eq!(holder_with(&dir, "dead", liveness), Held::Free);
    plain_record(&dir, 3, "unsure", "idle");
    assert_eq!(running_with(&dir, liveness), None, "unknown, not gone");
    assert_eq!(holder_with(&dir, "unsure", liveness), Held::Unknown);
    assert_eq!(
        holder_with(&dir, "live", liveness),
        Held::By(Holder {
            pid: 1,
            status: "idle".into()
        })
    );
    let (a, seen) = adapter(ok(), &dir);
    let mut j = job("x");
    j.session_id = Some("unsure".into());
    match a.with_liveness(liveness).wake(&j) {
        Outcome::Deferred(why) => assert!(why.contains("cannot tell"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(seen.lock().unwrap().is_empty(), "nothing was run");
}

#[test]
fn the_system_is_not_asked_when_there_are_no_records() {
    let dir = empty_dir("none");
    let before = PROBES.with(std::cell::Cell::get);
    assert_eq!(running_with(&dir, counted_liveness), Some(vec![]));
    assert_eq!(PROBES.with(std::cell::Cell::get), before);
}

#[test]
fn tasklist_output_lists_the_pids_of_its_pid_column() {
    let found = "\"claude.exe\",\"4242\",\"Console\",\"1\",\"312,040 K\"\r\n\
                 \"node.exe\",\"77\",\"Services\",\"0\",\"9,000 K\"\r\n";
    let pids = tasklist_pids(found);
    assert_eq!(pids, [4242, 77].into_iter().collect());
    assert!(!pids.contains(&1), "the session number is not the pid");
    // No match is a localised notice, in any language.
    assert!(
        tasklist_pids("INFO: No tasks are running which match the specified criteria.\r\n")
            .is_empty()
    );
    assert!(tasklist_pids("").is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn the_running_sessions_are_those_with_a_live_process_and_unknown_when_unreadable() {
    let dir = empty_dir("running");
    assert_eq!(running_sessions(&dir), Some(vec![]));
    let me = std::process::id() as u64;
    record(&dir, me, &own_start(), "live-session", "idle");
    record(&dir, 4_000_000_000, "1", "dead-session", "idle");
    std::fs::write(dir.join("rubbish.json"), "not json").unwrap();
    assert_eq!(running_sessions(&dir), Some(vec!["live-session".into()]));
    // Unreadable is not "nothing runs": the host then says nothing about this tool.
    assert_eq!(running_sessions(Path::new("/nonexistent/sessions")), None);
    let (a, _) = adapter(ok(), &dir);
    assert_eq!(a.running(), Some(vec!["live-session".into()]));
}

#[test]
fn a_session_that_cannot_be_woken_is_said_so_without_running_anything() {
    let dir = empty_dir("cannot");
    let (a, seen) = adapter(ok(), &dir);
    let mut j = job("x");
    j.session_id = None;
    assert!(matches!(a.wake(&j), Outcome::Unsupported(w) if w.contains("without a session id")));
    j.session_id = Some("../../etc".into());
    assert!(matches!(a.wake(&j), Outcome::Failed(w) if w.contains("odd session id")));
    j.session_id = Some("53d1f51c-c5b3-4c49-8710-ac0b209dd6b0".into());
    j.worktree = Some("/nonexistent/worktree".into());
    assert!(
        matches!(a.wake(&j), Outcome::Failed(w) if w.contains("worktree of the session is gone"))
    );
    j.worktree = None;
    assert!(matches!(a.wake(&j), Outcome::Failed(_)));
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn failures_of_the_command_are_reported_with_a_reason() {
    let dir = empty_dir("fail");
    let cases = [
        (
            Ran {
                spawn_error: Some("No such file or directory".into()),
                ..Ran::default()
            },
            "cannot start claude: No such file",
        ),
        (
            Ran {
                timed_out: true,
                ..Ran::default()
            },
            "did not finish in time",
        ),
        (
            Ran {
                code: Some(1),
                stderr: "\nAPI error: overloaded\nmore".into(),
                ..Ran::default()
            },
            "exited with 1: API error: overloaded",
        ),
        (
            Ran {
                code: None,
                ..Ran::default()
            },
            "was killed",
        ),
        (
            Ran {
                code: Some(0),
                stdout: "garbage".into(),
                ..Ran::default()
            },
            "printed no result",
        ),
        (
            Ran {
                code: Some(0),
                stdout: r#"{"is_error":true,"result":"Session not found"}"#.into(),
                ..Ran::default()
            },
            "ended with an error: Session not found",
        ),
    ];
    for (ran, expect) in cases {
        let (a, _) = adapter(ran, &dir);
        match a.wake(&job("x")) {
            Outcome::Failed(why) => assert!(why.contains(expect), "{why}"),
            other => panic!("{expect}: {other:?}"),
        }
    }
}
