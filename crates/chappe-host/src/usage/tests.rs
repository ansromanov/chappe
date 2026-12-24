//! Synthetic logs with the key shapes of the real ones; every value is made up.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{Collector, Places};

/// 2026-12-20T10:00:00Z
const T: i64 = 1_797_760_800;
const SECRET: &str = "SECRET-do-not-send";

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("chappe-usage-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    fn write(&self, path: &str, lines: &[Value]) -> PathBuf {
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        self.text(path, &text)
    }

    fn text(&self, path: &str, text: &str) -> PathBuf {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    fn places(&self) -> Places {
        Places {
            claude: vec![(self.0.join("claude"), self.0.join("claude/.claude.json"))],
            codex: vec![self.0.join("codex")],
            limits: self.0.join("limits"),
            state: self.0.join("state.json"),
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn answer(id: &str, cwd: &Path, output: i64, content: Value) -> Value {
    json!({"type": "assistant", "sessionId": "s-1", "version": "2.1.0", "cwd": cwd,
           "timestamp": "2026-12-20T10:15:00.000Z", "requestId": "r",
           "message": {"id": id, "model": "claude-opus-5-5", "role": "assistant",
                       "content": content,
                       "usage": {"input_tokens": 10, "cache_read_input_tokens": 100,
                                 "cache_creation_input_tokens": 20, "output_tokens": output}}})
}

fn rows(c: &Collector) -> Vec<Value> {
    c.reports("salt")
        .iter()
        .flat_map(|r| r["rows"].as_array().unwrap().clone())
        .collect()
}

fn claude_logs(dir: &Dir) {
    let repo = dir.0.join("work/demo-checkout");
    dir.text(
        "work/demo-checkout/.git/config",
        &format!("[remote \"origin\"]\n\turl = https://{SECRET}@host.test/owner/demo.git\n"),
    );
    dir.text(
        "claude/.claude.json",
        &json!({"oauthAccount": {"accountUuid": "uuid-1", "emailAddress": SECRET,
                 "organizationName": SECRET, "organizationType": "claude_max"}})
        .to_string(),
    );
    let text = json!([{"type": "text", "text": SECRET}]);
    let send = json!([{"type": "tool_use", "id": "tu-1", "name": "SendMessage",
                       "input": {"to": SECRET, "message": SECRET}},
                      {"type": "tool_use", "id": "tu-2", "name": "Bash",
                       "input": {"command": SECRET}}]);
    dir.write(
        "claude/projects/p/s-1.jsonl",
        &[
            json!({"type": "user", "message": {"content": SECRET}}),
            // The same answer on several lines: counted once, with its final numbers.
            answer("m1", &repo, 1, text.clone()),
            answer("m1", &repo, 50, send.clone()),
            answer("m1", &repo, 50, send),
        ],
    );
    dir.write(
        "claude/projects/p/s-1/subagents/agent-a.jsonl",
        &[answer("m2", &repo, 7, text)],
    );
    dir.text(
        "claude/projects/p/s-1/subagents/agent-a.meta.json",
        &json!({"agentType": "Explore", "description": SECRET}).to_string(),
    );
}

#[test]
fn claude_answers_count_once_and_only_numbers_leave() {
    let dir = Dir::new("claude");
    claude_logs(&dir);
    let mut c = Collector::open(dir.places());
    c.collect(T + 3600);
    let mut got = rows(&c);
    got.sort_by_key(|r| r["subagent"].as_str().unwrap().to_string());
    assert_eq!(got.len(), 2, "{got:?}");
    let main = &got[0];
    assert_eq!(
        (
            main["input"].as_i64(),
            main["cache_read"].as_i64(),
            main["cache_write"].as_i64()
        ),
        (Some(10), Some(100), Some(20))
    );
    assert_eq!(
        (
            main["output"].as_i64(),
            main["calls"].as_i64(),
            main["direct"].as_i64()
        ),
        (Some(50), Some(1), Some(1))
    );
    assert_eq!(
        (
            main["session"].as_str(),
            main["project"].as_str(),
            main["at"].as_i64()
        ),
        (Some("s-1"), Some("demo"), Some(T))
    );
    assert_eq!(got[1]["subagent"], "Explore");
    let account = main["account"].as_str().unwrap();
    assert_eq!(account.len(), 16);
    let sent = serde_json::to_string(&c.reports("salt")).unwrap();
    assert!(
        !sent.contains(SECRET) && !sent.contains("uuid-1") && !sent.contains("checkout"),
        "{sent}"
    );
    assert!(sent.contains("claude_max"), "{sent}");
    assert_ne!(c.reports("other")[0]["rows"][0]["account"], account);
}

#[test]
fn what_is_read_is_not_read_again_and_a_partial_line_waits() {
    let dir = Dir::new("offsets");
    claude_logs(&dir);
    let mut c = Collector::open(dir.places());
    c.collect(T + 3600);
    c.sent();
    c.save();
    let mut c = Collector::open(dir.places());
    c.collect(T + 3600);
    assert!(rows(&c).is_empty(), "nothing changed");
    let path = dir.0.join("claude/projects/p/s-1.jsonl");
    let line = answer("m3", &dir.0.join("work/demo-checkout"), 5, json!([])).to_string();
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str(&line[..20]);
    std::fs::write(&path, &text).unwrap();
    c.collect(T + 3600);
    assert!(rows(&c).is_empty(), "half a line");
    text.push_str(&line[20..]);
    text.push('\n');
    std::fs::write(&path, text).unwrap();
    c.collect(T + 3600);
    // The row holds the whole hour, not the difference.
    let got = rows(&c);
    assert_eq!(
        (got.len(), got[0]["output"].as_i64()),
        (1, Some(55)),
        "{got:?}"
    );
}

fn token_count(ordinal: i64, input: i64, cached: i64, output: i64) -> Value {
    json!({"type": "event_msg", "ordinal": ordinal, "timestamp": "2026-12-20T10:30:00Z",
           "payload": {"type": "token_count",
               "info": {"total_token_usage": {"input_tokens": input, "cached_input_tokens": cached,
                        "cache_write_input_tokens": 0, "output_tokens": output}},
               "rate_limits": {"plan_type": "plus",
                   "primary": {"used_percent": 12.5, "window_minutes": 300, "resets_at": T + 7200},
                   "secondary": {"used_percent": 40.0, "window_minutes": 10080, "resets_at": T + 90000}}}})
}

#[test]
fn codex_totals_are_cumulative_and_subagents_count_for_their_parent() {
    let dir = Dir::new("codex");
    let meta = |id: &str, extra: Value| {
        let mut payload = json!({"id": id, "cli_version": "0.9.0", "creator_account_id": "acc-1",
                                 "cwd": "/nowhere", "base_instructions": SECRET});
        for (k, v) in extra.as_object().unwrap() {
            payload[k] = v.clone();
        }
        json!({"type": "session_meta", "ordinal": 0, "timestamp": "2026-12-20T10:00:00Z", "payload": payload})
    };
    let turn = json!({"type": "turn_context", "ordinal": 1, "payload": {"model": "gpt-6-sol"}});
    dir.write(
        "codex/sessions/2026/12/20/rollout-a.jsonl",
        &[
            meta("th-1", json!({})),
            turn.clone(),
            token_count(2, 100, 60, 10),
            token_count(3, 300, 200, 30),
            token_count(4, 300, 200, 30),
        ],
    );
    let spawn = json!({"source": {"subagent": {"thread_spawn": {"parent_thread_id": "th-1", "agent_role": null}}},
                       "subagent_history_start_ordinal": 5});
    dir.write(
        "codex/sessions/2026/12/20/rollout-b.jsonl",
        &[
            meta("th-2", spawn),
            turn,
            token_count(2, 300, 200, 30),
            token_count(6, 350, 200, 31),
        ],
    );
    let mut c = Collector::open(dir.places());
    c.collect(T + 3600);
    let got = rows(&c);
    let main = got.iter().find(|r| r["subagent"] == "").unwrap();
    assert_eq!(
        (
            main["input"].as_i64(),
            main["cache_read"].as_i64(),
            main["output"].as_i64(),
            main["calls"].as_i64()
        ),
        (Some(100), Some(200), Some(30), Some(2))
    );
    let sub = got.iter().find(|r| r["subagent"] == "subagent").unwrap();
    assert_eq!(
        (
            sub["session"].as_str(),
            sub["input"].as_i64(),
            sub["output"].as_i64()
        ),
        (Some("th-1"), Some(50), Some(1))
    );
    let report = &c.reports("salt")[0];
    assert_eq!(report["limits"].as_array().unwrap().len(), 2, "{report}");
    assert!(
        report["limits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["window"] == "seven_day" && l["used_permille"] == 400)
    );
    assert!(!report.to_string().contains(SECRET) && !report.to_string().contains("acc-1"));
}

#[test]
fn an_unknown_format_is_reported_with_its_version_and_not_guessed() {
    let dir = Dir::new("unknown");
    dir.write(
        "claude/projects/p/s.jsonl",
        &[
            json!({"type": "assistant", "version": "9.0.0", "sessionId": "s",
                 "timestamp": "2026-12-20T10:00:00Z",
                 "message": {"id": "m", "model": "x", "usage": {"tokens_in": 5}}}),
        ],
    );
    let mut c = Collector::open(dir.places());
    c.collect(T);
    assert!(rows(&c).is_empty());
    assert_eq!(
        c.reports("salt")[0]["unknown"],
        json!([{"tool": "claude", "version": "9.0.0"}])
    );
}

#[test]
fn the_limits_the_status_line_saw_go_with_the_account_of_that_directory() {
    let dir = Dir::new("limits");
    claude_logs(&dir);
    dir.text(
        "limits/a.json",
        &json!({"config_dir": dir.0.join("claude"), "observed_at": T,
                "five_hour": {"used_percentage": 23.5, "resets_at": T + 100}})
        .to_string(),
    );
    let mut c = Collector::open(dir.places());
    c.collect(T);
    let report = &c.reports("salt")[0];
    assert_eq!(report["limits"][0]["used_permille"], 235);
    assert_eq!(report["limits"][0]["account"], report["rows"][0]["account"]);
}

#[test]
fn a_report_fits_in_one_request() {
    let dir = Dir::new("large");
    let lines: Vec<Value> = (0..5000)
        .map(|i| {
            let mut line = answer(&format!("m{i}"), &dir.0, 1, json!([]));
            line["sessionId"] = json!(format!("00000000-0000-0000-0000-{i:012}"));
            line
        })
        .collect();
    dir.write("claude/projects/p/s.jsonl", &lines);
    let mut c = Collector::open(dir.places());
    c.collect(T);
    for report in c.reports("salt") {
        let body = serde_json::to_string_pretty(&report).unwrap();
        // The service takes 2 MB a request.
        assert!(body.len() < 1 << 20, "{} bytes", body.len());
    }
    assert_eq!(rows(&c).len(), 5000);
}

/// The service keeps one row per session, subagent, model and hour: what was counted under
/// two projects of the same hour is sent as their sum, not as two rows of which one wins.
#[test]
fn a_session_that_changes_directory_is_one_row_with_the_sum() {
    let dir = Dir::new("moved");
    dir.text("work/demo/.git/config", "");
    dir.write(
        "claude/projects/p/s.jsonl",
        &[
            answer("m1", &dir.0.join("work/demo"), 5, json!([])),
            answer("m2", &dir.0, 7, json!([])),
        ],
    );
    let mut c = Collector::open(dir.places());
    c.collect(T);
    let got = rows(&c);
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(
        (got[0]["output"].as_i64(), got[0]["calls"].as_i64()),
        (Some(12), Some(2))
    );
    assert_eq!(got[0]["project"], "demo");
    // One more answer in one of them: still the whole hour.
    c.sent();
    let mut text = std::fs::read_to_string(dir.0.join("claude/projects/p/s.jsonl")).unwrap();
    text.push_str(&format!("{}\n", answer("m3", &dir.0, 1, json!([]))));
    std::fs::write(dir.0.join("claude/projects/p/s.jsonl"), text).unwrap();
    c.collect(T);
    assert_eq!(rows(&c)[0]["output"], 13);
}

#[test]
fn an_answer_without_a_model_is_counted_as_unknown() {
    let dir = Dir::new("nomodel");
    let mut line = answer("m1", &dir.0, 5, json!([]));
    line["message"].as_object_mut().unwrap().remove("model");
    dir.write("claude/projects/p/s.jsonl", &[line]);
    let mut c = Collector::open(dir.places());
    c.collect(T);
    assert_eq!(rows(&c)[0]["model"], "unknown");
}

fn line(id: &str, session: &str, cwd: &Path, content: Value) -> Value {
    let mut v = answer(id, cwd, 1, content);
    v["sessionId"] = json!(session);
    v
}

fn repository(dir: &Dir, name: &str) -> PathBuf {
    dir.text(
        &format!("work/{name}/.git/config"),
        &format!("[remote \"origin\"]\n\turl = https://host.test/owner/{name}.git\n"),
    );
    dir.0.join("work").join(name)
}

#[test]
fn cache_written_for_an_hour_is_counted_apart() {
    let dir = Dir::new("ttl");
    let repo = repository(&dir, "demo");
    let mut v = answer("m1", &repo, 1, json!([]));
    v["message"]["usage"]["cache_creation_input_tokens"] = json!(30);
    v["message"]["usage"]["cache_creation"] =
        json!({"ephemeral_1h_input_tokens": 25, "ephemeral_5m_input_tokens": 5});
    dir.write("claude/projects/p/s-1.jsonl", &[v]);
    let mut c = Collector::open(dir.places());
    c.collect(T + 3600);
    let got = rows(&c);
    assert_eq!(
        (
            got[0]["cache_write"].as_i64(),
            got[0]["cache_write_1h"].as_i64()
        ),
        (Some(30), Some(25))
    );
}

#[test]
fn messages_to_own_subagents_are_counted_apart() {
    let dir = Dir::new("kinds");
    let repo = repository(&dir, "demo");
    let send = |id: &str, to: &str, kind: Option<&str>| {
        let mut input = json!({"to": to, "message": SECRET});
        if let Some(kind) = kind {
            input["recipient_kind"] = json!(kind);
        }
        json!({"type": "tool_use", "id": id, "name": "SendMessage", "input": input})
    };
    let content = json!([
        send("t1", "another session", Some("name")),
        send("t2", "another session", Some("session")),
        send("t3", "a0123456789abcdef", Some("agent")),
        // Logs of an older version have no kind.
        send("t4", "a0123456789abcdef", None),
        send("t5", "main", None),
        send("t6", "another session", None),
    ]);
    dir.write(
        "claude/projects/p/s-1.jsonl",
        &[answer("m1", &repo, 1, content)],
    );
    let mut c = Collector::open(dir.places());
    c.collect(T + 3600);
    let got = rows(&c);
    assert_eq!(
        (got[0]["direct"].as_i64(), got[0]["direct_sub"].as_i64()),
        (Some(6), Some(3))
    );
}

#[test]
fn a_subagent_counts_for_the_repository_it_works_in() {
    let dir = Dir::new("worktree");
    let (parent, other, third) = (
        repository(&dir, "parent"),
        repository(&dir, "other"),
        repository(&dir, "third"),
    );
    let cd = json!([{"type": "tool_use", "id": "b1", "name": "Bash",
                     "input": {"command": format!("cd {} && ls", other.display())}}]);
    let edit = json!([{"type": "tool_use", "id": "e1", "name": "Edit",
                       "input": {"file_path": third.join("src/lib.rs")}}]);
    dir.write(
        "claude/projects/p/s-1/subagents/agent-a.jsonl",
        &[
            line("m1", "s-1", &parent, cd),
            line("m2", "s-1", &parent, json!([])),
            // A file in no repository says nothing about where the work is.
            line(
                "m3",
                "s-1",
                &parent,
                json!([{"type": "tool_use", "id": "w1", "name": "Write",
                 "input": {"file_path": dir.0.join("scratch/notes")}}]),
            ),
        ],
    );
    dir.write(
        "claude/projects/p/s-2/subagents/agent-b.jsonl",
        &[
            line("m4", "s-2", &parent, edit),
            line("m5", "s-2", &parent, json!([])),
            line("m8", "s-2", &parent, json!([])),
        ],
    );
    // A session of its own stays where it is, whatever it looks into.
    dir.write(
        "claude/projects/p/s-3.jsonl",
        &[
            line(
                "m6",
                "s-3",
                &parent,
                json!([{"type": "tool_use", "id": "b2", "name": "Bash",
                 "input": {"command": format!("cd '{}'; ls", other.display())}}]),
            ),
            line("m7", "s-3", &parent, json!([])),
        ],
    );
    let mut c = Collector::open(dir.places());
    c.collect(T + 3600);
    let mut got: Vec<(String, String, i64)> = rows(&c)
        .iter()
        .map(|r| {
            let text = |k: &str| r[k].as_str().unwrap().to_string();
            (
                text("session"),
                text("project"),
                r["calls"].as_i64().unwrap(),
            )
        })
        .collect();
    got.sort();
    // m1 to m3 share an hour, session and type: the larger repository names them.
    assert_eq!(
        got,
        vec![
            ("s-1".into(), "other".into(), 3),
            ("s-2".into(), "third".into(), 3),
            ("s-3".into(), "parent".into(), 2),
        ]
    );
}

#[test]
fn the_repository_file_names_the_project() {
    let dir = Dir::new("named");
    let repo = repository(&dir, "demo-checkout");
    dir.text("work/demo-checkout/.chappe.yaml", "project: demo\n");
    dir.write(
        "claude/projects/p/s-1.jsonl",
        &[answer("m1", &repo, 1, json!([]))],
    );
    let mut c = Collector::open(dir.places());
    c.collect(T + 3600);
    assert_eq!(rows(&c)[0]["project"], "demo");
}
