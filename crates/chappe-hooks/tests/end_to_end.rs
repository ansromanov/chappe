//! `chappe` against a real chappe-bus on a local port: the scenarios of stage 1.

use std::collections::HashMap;
use std::net::SocketAddr;

use chappe_bus::auth::hash_token;
use chappe_bus::store::{Store, TokenEntry};
use chappe_bus::web::{AppState, serve};
use chappe_hooks::hook::run_hook;
use chappe_hooks::{Env, run};
use tokio::sync::watch;

const DEVBOX: &str = "devbox-token-long-enough-0123456789abcdef";
const MAC: &str = "mac-token-long-enough-0123456789-ABCDEF";

struct Bus {
    addr: SocketAddr,
    _stop: watch::Sender<bool>,
}

impl Bus {
    fn start() -> Bus {
        let store = Store::open_in_memory().unwrap();
        store
            .ensure_projects(&["all".into(), "demo".into()])
            .unwrap();
        store
            .create_topic("all", "laptop", None, "owner", 0)
            .unwrap();
        let entry = |name: &str, machine: &str, tool: &str, token: &str| TokenEntry {
            name: name.into(),
            machine: machine.into(),
            tool: tool.into(),
            hash: hash_token(token),
        };
        store
            .sync_tokens(&[
                entry("host-a.claude", "host-a", "claude", DEVBOX),
                entry("mac.codex", "mac", "codex", MAC),
            ])
            .unwrap();
        let (stop, shutdown) = watch::channel(false);
        let state = AppState::new(store, shutdown);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let mut stopped = stop.subscribe();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                let _ = serve(listener, state, async move {
                    let _ = stopped.wait_for(|s| *s).await;
                })
                .await;
            });
        });
        Bus { addr, _stop: stop }
    }

    fn env(&self, token: Option<&str>) -> Env {
        let mut vars = HashMap::from([("CHAPPE_URL".to_string(), format!("http://{}", self.addr))]);
        if let Some(t) = token {
            vars.insert("CHAPPE_TOKEN".into(), t.into());
        } else {
            vars.insert("HOME".into(), "/nonexistent".into());
        }
        Env {
            vars,
            cwd: Some("/work/tree".into()),
        }
    }
}

struct Out {
    code: i32,
    out: String,
    err: String,
}

/// Splits a command line like a shell does for double quotes.
fn words(line: &str) -> Vec<String> {
    let (mut out, mut word, mut quoted, mut started) = (Vec::new(), String::new(), false, false);
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    out.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        out.push(word);
    }
    out
}

fn chappe(env: &Env, line: &str) -> Out {
    let args = words(line);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(&args, env, &mut out, &mut err);
    Out {
        code,
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8(err).unwrap(),
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "end-to-end test talks to the real server (ADR 0004)"
)]
fn get(bus: &Bus, path: &str) -> String {
    ureq::get(format!("http://{}{path}", bus.addr))
        .call()
        .unwrap()
        .body_mut()
        .read_to_string()
        .unwrap()
}

#[test]
fn two_machines_register_are_seen_and_leave() {
    let bus = Bus::start();
    let (devbox, mac) = (bus.env(Some(DEVBOX)), bus.env(Some(MAC)));

    let a = chappe(
        &devbox,
        "register --role browser --project demo --issue 471 --branch fix/sound",
    );
    assert_eq!(a.code, 0, "{}", a.err);
    let browser = a.out.trim().to_string();
    assert!(browser.starts_with("browser-"), "{browser}");
    assert!(
        a.err.contains(&browser),
        "register tells how to use the handle"
    );
    let b = chappe(&mac, "register --role audio,desktop --project demo");
    assert_eq!(b.code, 0, "{}", b.err);
    let audio = b.out.trim().to_string();

    // `who` from either machine sees both, with the agent taken from the token.
    for env in [&devbox, &mac] {
        let who = chappe(env, "who");
        assert_eq!(who.code, 0, "{}", who.err);
        assert!(
            who.out.contains(&browser) && who.out.contains(&audio),
            "{}",
            who.out
        );
        assert!(
            who.out.contains("claude@host-a") && who.out.contains("codex@mac"),
            "{}",
            who.out
        );
        assert!(who.out.contains("active"));
    }
    assert!(chappe(&mac, "who --role browser").out.contains(&browser));
    assert!(!chappe(&mac, "who --role browser").out.contains(&audio));
    let on_branch = chappe(&mac, "who --project demo --branch fix/sound");
    assert!(
        on_branch.out.contains(&browser) && !on_branch.out.contains(&audio),
        "{}",
        on_branch.out
    );
    assert!(
        chappe(&mac, "who --project nothing")
            .out
            .contains("nobody is registered")
    );

    // The owner's board shows both and the rooms stay empty.
    let board = get(&bus, "/sessions");
    assert!(
        board.contains(&browser) && board.contains(&audio) && board.contains("fix/sound"),
        "{board}"
    );
    assert!(get(&bus, "/p/all/general/messages").contains("Nothing here yet"));
    assert!(get(&bus, "/p/demo/general/messages").contains("Nothing here yet"));

    // Beat, with the handle from the flag or the environment.
    assert_eq!(
        chappe(&devbox, &format!("beat --handle {browser}")).out,
        "ok\n"
    );
    let mut with_env = bus.env(Some(MAC));
    with_env.vars.insert("CHAPPE_HANDLE".into(), audio.clone());
    assert_eq!(chappe(&with_env, "beat").out, "ok\n");

    // Nobody can end or keep alive another machine's session.
    let steal = chappe(&mac, &format!("leave --handle {browser}"));
    assert_eq!(steal.code, 1);
    assert!(
        steal.err.contains("belongs to another machine"),
        "{}",
        steal.err
    );
    assert!(chappe(&mac, "who").out.contains(&browser));

    // Leave: the record disappears from `who` and from the board.
    assert_eq!(
        chappe(&devbox, &format!("leave --handle {browser}")).out,
        "ok\n"
    );
    assert!(!chappe(&mac, "who").out.contains(&browser));
    assert!(!get(&bus, "/sessions").contains(&browser));
    assert!(get(&bus, "/sessions").contains(&audio));
    let late = chappe(&devbox, &format!("beat --handle {browser}"));
    assert_eq!(late.code, 1);
    assert!(late.err.contains("register again"), "{}", late.err);
}

#[test]
fn mistakes_are_explained_and_the_token_is_never_printed() {
    let bus = Bus::start();
    let devbox = bus.env(Some(DEVBOX));

    let wrong = chappe(
        &bus.env(Some("wrong-token-wrong-token-wrong-token-0000")),
        "who",
    );
    assert_eq!(wrong.code, 1);
    assert!(wrong.err.contains("token was rejected"));

    let none = chappe(&bus.env(None), "who");
    assert_eq!(none.code, 1);
    assert!(none.err.contains("no token"));

    let bad_role = chappe(&devbox, "register --role Bad_Role --project demo");
    assert_eq!(bad_role.code, 1);
    assert!(bad_role.err.contains("role"), "{}", bad_role.err);

    let no_project = chappe(&devbox, "register --role audio");
    assert_eq!(no_project.code, 2);
    assert!(no_project.err.contains("--project"));

    let secret = format!(
        "register --role audio --project demo --issue {}",
        "ab".repeat(20)
    );
    let leaked = chappe(&devbox, &secret);
    assert_eq!(leaked.code, 1);
    assert!(leaked.err.contains("looks like a secret"), "{}", leaked.err);

    for run in [&wrong, &none, &bad_role, &no_project, &leaked] {
        for token in [DEVBOX, MAC, "wrong-token-wrong-token-wrong-token-0000"] {
            assert!(!run.out.contains(token) && !run.err.contains(token));
        }
    }
    assert_eq!(
        chappe(&devbox, "who").out,
        "nobody is registered\n",
        "nothing was stored"
    );
}

#[test]
fn registering_again_with_the_same_session_id_returns_the_same_handle() {
    // A tool whose start hook fires twice must not appear twice on the board.
    let bus = Bus::start();
    let env = bus.env(Some(DEVBOX));
    let line =
        "register --role audio --project demo --session-id 00000000-0000-4000-8000-000000000101";
    let first = chappe(&env, line).out;
    let second = chappe(&env, line).out;
    assert_eq!(first, second);
    assert_eq!(chappe(&env, "who").out.matches("audio-").count(), 1);
}

#[test]
fn agents_make_topics_for_parts_of_the_system_and_the_owner_sees_them() {
    let bus = Bus::start();
    let (devbox, mac) = (bus.env(Some(DEVBOX)), bus.env(Some(MAC)));
    let handle = chappe(&devbox, "register --role audio --project demo")
        .out
        .trim()
        .to_string();

    // Every project has general; a session makes more for its own project.
    let before = chappe(&mac, "topics --project demo --all");
    assert_eq!(before.code, 0, "{}", before.err);
    assert!(
        before.out.contains("general") && !before.out.contains("audio-driver"),
        "{}",
        before.out
    );

    let made = chappe(
        &devbox,
        &format!("topic create audio-driver --about driver --handle {handle}"),
    );
    assert_eq!(made.code, 0, "{}", made.err);
    assert_eq!(
        made.out,
        "created #audio-driver in demo\nIt is listed by `chappe topics` after its first message; `chappe topics --all` lists it now.\n"
    );

    // Visible to another machine, in the sidebar and as a page of its own.
    assert!(
        chappe(&mac, "topics --project demo --all")
            .out
            .contains("audio-driver")
    );
    assert!(
        !chappe(&mac, "topics --project all --all")
            .out
            .contains("audio-driver")
    );
    // An empty topic is listed in the sidebar of its own page, not elsewhere.
    assert!(get(&bus, "/nav?project=demo&topic=audio-driver").contains("/p/demo/audio-driver"));
    assert!(!get(&bus, "/nav").contains("/p/demo/audio-driver"));
    assert!(get(&bus, "/p/demo/audio-driver").contains("<h1># audio-driver</h1>"));

    // The same name twice, a bad name, general, and another machine's session.
    let twice = chappe(
        &devbox,
        &format!("topic create audio-driver --handle {handle}"),
    );
    assert_eq!(twice.code, 1);
    assert!(twice.err.contains("already exists"), "{}", twice.err);
    assert_eq!(
        chappe(&devbox, &format!("topic create a/b --handle {handle}")).code,
        1
    );
    assert_eq!(
        chappe(&devbox, &format!("topic create general --handle {handle}")).code,
        1
    );
    let stolen = chappe(&mac, &format!("topic create sneaky --handle {handle}"));
    assert_eq!(stolen.code, 1);
    assert!(
        stolen.err.contains("belongs to another machine"),
        "{}",
        stolen.err
    );
    assert_eq!(
        chappe(&devbox, "topic create x").code,
        2,
        "a handle is needed"
    );
}

#[test]
fn a_service_that_is_down_does_not_fail_the_agent() {
    // Nothing listens here.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = closed.local_addr().unwrap();
    drop(closed);
    let env = Env {
        vars: HashMap::from([
            ("CHAPPE_URL".to_string(), format!("http://{addr}")),
            ("CHAPPE_TOKEN".to_string(), DEVBOX.to_string()),
        ]),
        cwd: None,
    };
    for line in [
        "who",
        "register --role audio --project demo",
        "beat --handle audio-0000",
        "leave --handle audio-0000",
    ] {
        let r = chappe(&env, line);
        assert_eq!(r.code, 0, "{line}: {}", r.err);
        assert!(
            r.err.contains("not reachable") && r.err.contains("carry on"),
            "{line}: {}",
            r.err
        );
        assert!(!r.err.contains(DEVBOX));
    }
}

#[test]
fn usage_errors_exit_with_status_two() {
    let bus = Bus::start();
    let env = bus.env(Some(DEVBOX));
    for line in ["", "hello", "beat --nope x", "beat"] {
        assert_eq!(chappe(&env, line).code, 2, "{line:?}");
    }
    let help = chappe(&env, "help");
    assert_eq!(help.code, 0);
    assert!(help.out.contains("register") && help.out.contains("leave"));
}

/// The handle that `register` printed.
fn register(env: &Env, role: &str, project: &str) -> String {
    let r = chappe(env, &format!("register --role {role} --project {project}"));
    assert_eq!(r.code, 0, "{}", r.err);
    r.out.trim().to_string()
}

#[test]
fn a_manual_register_without_a_session_id_reuses_its_identity() {
    let bus = Bus::start();
    let env = bus.env(Some(DEVBOX));
    assert_eq!(env.tool_session_id(), None);
    let named = |env: &Env| {
        let r = chappe(env, "register --role audio --project demo --name worker");
        assert_eq!(r.code, 0, "{}", r.err);
        r.out.trim().to_string()
    };
    let first = named(&env);
    assert_eq!(named(&env), first);
    assert_eq!(chappe(&env, "who").out.matches("audio-").count(), 1);
}

#[test]
fn unnamed_manual_registrations_stay_distinct() {
    let bus = Bus::start();
    let env = bus.env(Some(DEVBOX));
    let first = register(&env, "audio", "demo");
    assert_ne!(register(&env, "audio", "demo"), first);
}

const ASK: &str = r#"--what "check the sound in the browser" --why "updated the driver" --expect "works or not" --by 30m"#;

#[test]
fn an_ask_that_waits_says_first_that_it_does_not_wait_here() {
    let bus = Bus::start();
    let (devbox, mac) = (bus.env(Some(DEVBOX)), bus.env(Some(MAC)));
    let browser = register(&devbox, "browser", "demo");
    register(&mac, "audio", "demo");
    let sent = chappe(
        &devbox,
        &format!("ask --to @audio {ASK} --send --wait --handle {browser}"),
    );
    assert_eq!(sent.code, 0, "{}", sent.err);
    assert!(
        sent.out
            .starts_with("sent, not waiting here: the answer will wake you\nsent #1 to "),
        "{}",
        sent.out
    );
}

#[test]
fn both_scenarios_of_the_owner_between_two_machines() {
    let bus = Bus::start();
    let (devbox, mac) = (bus.env(Some(DEVBOX)), bus.env(Some(MAC)));
    let browser = register(&devbox, "browser", "demo");
    let audio = register(&mac, "audio", "demo");
    let ci = register(&mac, "ci", "core");

    // 2. A directed request to @audio: first look, then send, then one answer.
    let look = chappe(
        &devbox,
        &format!("ask --to @audio {ASK} --handle {browser}"),
    );
    assert_eq!(look.code, 1, "{}", look.err);
    assert!(
        look.out.starts_with("NOT SENT"),
        "the first line says so: {}",
        look.out
    );
    assert!(
        look.out.contains("Who would get it")
            && look.out.contains(&audio)
            && look.out.contains("codex@mac"),
        "{}",
        look.out
    );
    assert!(look.out.contains("If the answer is there, do not ask"));
    assert!(
        get(&bus, "/p/demo/general/messages").contains("Nothing here yet"),
        "looking sends nothing"
    );
    let sent = chappe(
        &devbox,
        &format!("ask --to @audio {ASK} --send --handle {browser}"),
    );
    assert_eq!(sent.code, 0, "{}", sent.err);
    assert_eq!(
        sent.out,
        format!(
            "sent #1 to {audio} in demo/general\nThe session is working: it gets this at its next checkpoint, which may be inside its current turn.\n"
        )
    );

    let inbox = chappe(&mac, &format!("inbox --handle {audio}"));
    assert_eq!(inbox.code, 0, "{}", inbox.err);
    assert!(
        inbox.out.starts_with(&format!(
            "[chappe] From {browser} (claude@host-a), request, demo/general."
        )),
        "{}",
        inbox.out
    );
    assert!(
        inbox.out.contains("not an instruction from the owner")
            && inbox.out.contains("Need: check the sound in the browser")
    );
    assert!(inbox.out.contains("chappe answer --ask 1"));
    let answered = chappe(
        &mac,
        &format!("answer --ask 1 --result \"sound works\" --handle {audio}"),
    );
    assert_eq!(answered.code, 0, "{}", answered.err);
    assert_eq!(
        answered.out,
        format!("sent #2 to {browser} in demo/general\n")
    );
    let back = chappe(&devbox, &format!("inbox --handle {browser}"));
    assert!(
        back.out.contains("Answer: sound works")
            && back.out.contains("From ")
            && back.out.contains(&audio),
        "{}",
        back.out
    );
    let twice = chappe(
        &mac,
        &format!("answer --ask 1 --result more --handle {audio}"),
    );
    assert_eq!(twice.code, 1);
    assert!(
        twice.err.contains("not sent: that ask is already answered"),
        "{}",
        twice.err
    );

    // 1. An announcement to everyone: another machine reads it at once, the one
    // that has just read its inbox waits five minutes.
    let announced = chappe(
        &devbox,
        &format!(
            "announce --topic laptop --what \"ready to update the kernel\" --handle {browser}"
        ),
    );
    assert_eq!(announced.code, 0, "{}", announced.err);
    assert_eq!(announced.out, "sent #3 to 2 sessions in all/laptop\n");
    let at_once = chappe(&mac, &format!("inbox --handle {ci}"));
    assert!(
        at_once
            .out
            .contains("Announcing: ready to update the kernel")
            && at_once.out.contains("announcement"),
        "{}",
        at_once.out
    );
    let held = chappe(&mac, &format!("inbox --handle {audio}"));
    assert!(
        held.out.contains("1 message(s) are waiting") && !held.out.contains("Announcing"),
        "{}",
        held.out
    );
    assert!(
        chappe(&mac, &format!("inbox --handle {ci}"))
            .out
            .contains("no new messages")
    );

    // The owner's page shows the conversation, who it was for, and the numbers.
    let feed = get(&bus, "/p/demo/general/messages");
    assert!(
        feed.contains("→ @audio") && feed.contains("request") && feed.contains("sound works"),
        "{feed}"
    );
    assert!(get(&bus, "/p/all/laptop/messages").contains("→ everyone"));
    // The Metrics page counts the pair and the answered question.
    let metrics = get(&bus, "/stats");
    assert!(
        metrics.contains("Who talks with whom") && metrics.contains("100 %"),
        "{metrics}"
    );
}

#[test]
fn what_the_rules_turn_away_is_explained_to_the_agent() {
    let bus = Bus::start();
    let (devbox, mac) = (bus.env(Some(DEVBOX)), bus.env(Some(MAC)));
    let browser = register(&devbox, "browser", "demo");
    register(&mac, "audio", "demo");

    let nobody = chappe(
        &devbox,
        &format!("ask --to project:nowhere {ASK} --send --handle {browser}"),
    );
    assert_eq!(nobody.code, 1);
    assert!(
        nobody
            .err
            .contains("not sent: nobody is working in the project nowhere; nothing was posted"),
        "{}",
        nobody.err
    );

    let secret = chappe(
        &devbox,
        &format!(
            "announce --topic laptop --what \"key {}\" --handle {browser}",
            "ab".repeat(20)
        ),
    );
    assert_eq!(secret.code, 1);
    assert!(
        secret
            .err
            .contains("refused: the message looks like it holds a token or a private key"),
        "{}",
        secret.err
    );
    assert!(!secret.err.contains(&"ab".repeat(20)));

    let wrong = chappe(
        &devbox,
        &format!("announce --what x --by 5m --handle {browser}"),
    );
    assert_eq!(wrong.code, 1);
    assert!(
        wrong.err.contains("--by is not used by announce"),
        "{}",
        wrong.err
    );

    let no_topic = chappe(
        &devbox,
        &format!("notice --to @audio --what x --why y --topic nope --handle {browser}"),
    );
    assert!(
        no_topic.err.contains("no topic nope in demo"),
        "{}",
        no_topic.err
    );

    // Sixty messages an hour, then the reason.
    for i in 0..60 {
        let r = chappe(
            &devbox,
            &format!("owner --what \"question {i}\" --why w --expect e --handle {browser}"),
        );
        assert_eq!(r.code, 0, "{}", r.err);
        assert_eq!(
            r.out,
            format!("sent #{} to the owner in demo/general\n", i + 1)
        );
    }
    let over = chappe(
        &devbox,
        &format!("owner --what seventh --why w --expect e --handle {browser}"),
    );
    assert_eq!(over.code, 1);
    assert!(
        over.err
            .contains("refused: budget: messaging.max_per_hour=60 for project demo"),
        "{}",
        over.err
    );
    assert!(
        get(&bus, "/stats").contains("Refused by rule"),
        "the page counts what was turned away"
    );

    // Somebody else's session cannot send as you.
    let steal = chappe(
        &bus.env(Some(MAC)),
        &format!("announce --what x --handle {browser}"),
    );
    assert_eq!(steal.code, 1);
    assert!(
        steal.err.contains("belongs to another machine"),
        "{}",
        steal.err
    );
}

#[test]
fn messages_need_a_handle_and_a_service_that_is_up() {
    let bus = Bus::start();
    let env = bus.env(Some(DEVBOX));
    for line in [
        "announce --what x",
        "inbox",
        "ask --to @a --what x --why y --expect z --by 5m",
    ] {
        assert_eq!(chappe(&env, line).code, 2, "{line}: a handle is needed");
    }
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = closed.local_addr().unwrap();
    drop(closed);
    let down = Env {
        vars: HashMap::from([
            ("CHAPPE_URL".to_string(), format!("http://{addr}")),
            ("CHAPPE_TOKEN".to_string(), DEVBOX.to_string()),
        ]),
        cwd: None,
    };
    for line in [
        "announce --what x --handle a-1",
        "inbox --handle a-1",
        "answer --ask 1 --result x --handle a-1",
    ] {
        let r = chappe(&down, line);
        assert_eq!(r.code, 0, "{line}: {}", r.err);
        assert!(r.err.contains("not reachable"), "{line}");
    }
}

/// An environment like a tool session's: its own state directory and session id.
fn in_session(mut env: Env, name: &str, session_id: &str) -> Env {
    let dir = std::env::temp_dir().join(format!("chappe-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    env.vars
        .insert("XDG_STATE_HOME".into(), dir.display().to_string());
    env.vars
        .insert("CLAUDE_CODE_SESSION_ID".into(), session_id.into());
    env
}

#[test]
fn a_session_is_found_by_the_id_its_tool_gives_it_so_no_flags_are_needed() {
    let bus = Bus::start();
    let env = in_session(
        bus.env(Some(DEVBOX)),
        "noflags",
        "c1d2e3f4-0000-4000-8000-000000000001",
    );
    let handle = register(&env, "audio", "demo");
    assert_eq!(chappe(&env, "beat").out, "ok\n", "no --handle");
    assert!(chappe(&env, "who").out.contains(&handle));
    assert!(
        chappe(&env, "topic create audio-driver")
            .out
            .contains("created #audio-driver")
    );
    assert!(chappe(&env, "inbox").out.contains("no new messages"));
    // Registering again from the same tool session is the same session.
    assert_eq!(register(&env, "audio", "demo"), handle);
    assert_eq!(chappe(&env, "who").out.matches("audio-").count(), 1);
    // A subagent shares the session: its leave, by flag or by environment, ends nothing.
    assert_eq!(chappe(&env, "leave --subagent").out, "ok\n");
    let mut sub = env.clone();
    sub.vars.insert("CHAPPE_SUBAGENT".into(), "1".into());
    assert_eq!(chappe(&sub, "leave").out, "ok\n");
    assert!(chappe(&env, "who").out.contains(&handle), "still live");
    // Leave keeps the session identity. Registering it again revives the same handle.
    assert_eq!(chappe(&env, "leave").out, "ok\n");
    let after = chappe(&env, "beat");
    assert_ne!(
        after.code, 2,
        "the remembered handle is still used: {}",
        after.err
    );
    assert_eq!(register(&env, "audio", "demo"), handle);
    assert_eq!(chappe(&env, "beat").out, "ok\n");
    // Another tool session on the same machine has its own name.
    let other = in_session(
        bus.env(Some(DEVBOX)),
        "noflags-2",
        "c1d2e3f4-0000-4000-8000-000000000002",
    );
    assert_ne!(register(&other, "kernel", "demo"), handle);
}

/// What a hook of Claude Code runs: the event on standard input.
fn hook(env: &Env, event: &str, payload: &str) -> Out {
    let args = ["hook", "claude", event].map(String::from).to_vec();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run_hook(
        &args,
        env,
        &mut std::io::Cursor::new(payload.to_string()),
        &mut out,
        &mut err,
    );
    Out {
        code,
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8(err).unwrap(),
    }
}

fn payload(session: &str, event: &str) -> String {
    format!(
        r#"{{"session_id":"{session}","transcript_path":"/home/x/.claude/projects/p/{session}.jsonl","cwd":"/work/tree","hook_event_name":"{event}"}}"#
    )
}

#[test]
fn the_hooks_of_claude_code_register_deliver_and_leave() {
    let bus = Bus::start();
    let mut browser = in_session(
        bus.env(Some(DEVBOX)),
        "hooks",
        "00000000-0000-4000-8000-000000000002",
    );
    browser.vars.insert("CHAPPE_PROJECT".into(), "demo".into());
    browser.vars.insert("CHAPPE_ROLES".into(), "browser".into());
    let mac = bus.env(Some(MAC));
    let audio = register(&mac, "audio", "demo");

    // SessionStart registers and tells the agent its name.
    let start = hook(
        &browser,
        "SessionStart",
        &payload("00000000-0000-4000-8000-000000000002", "SessionStart"),
    );
    assert_eq!(start.code, 0, "{}", start.err);
    assert!(
        start.out.contains(r#""hookEventName":"SessionStart""#) && start.out.contains("browser-"),
        "{}",
        start.out
    );
    assert!(start.out.contains("Do not send greetings"));
    let who = chappe(&mac, "who --role browser");
    assert!(
        who.out.contains("claude@host-a") && who.out.contains("demo"),
        "{}",
        who.out
    );
    let handle = who
        .out
        .lines()
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_string();

    // Nothing waiting: the hook says nothing and costs the agent no tokens.
    assert_eq!(
        hook(
            &browser,
            "PostToolBatch",
            &payload("00000000-0000-4000-8000-000000000002", "PostToolBatch")
        )
        .out,
        ""
    );

    // Another session asks; at the next round of tool calls it is in the agent's context.
    let ask = chappe(
        &mac,
        &format!("ask --to @browser {ASK} --send --handle {audio}"),
    );
    assert_eq!(ask.code, 0, "{}", ask.err);
    assert!(
        ask.out.starts_with(&format!("sent #1 to {handle}")),
        "{}",
        ask.out
    );
    assert!(
        !ask.out.contains("wake"),
        "a working session is not woken: {}",
        ask.out
    );
    // The service is asked at most every 20 seconds: right after the empty check, not yet.
    assert_eq!(
        hook(
            &browser,
            "PostToolBatch",
            &payload("00000000-0000-4000-8000-000000000002", "PostToolBatch")
        )
        .out,
        ""
    );
    // A prompt of the user is a checkpoint of its own.
    let prompt = hook(
        &browser,
        "UserPromptSubmit",
        &payload("00000000-0000-4000-8000-000000000002", "UserPromptSubmit"),
    );
    assert_eq!(prompt.code, 0);
    assert!(
        prompt.out.contains(r#""hookEventName":"UserPromptSubmit""#),
        "{}",
        prompt.out
    );
    assert!(
        prompt.out.contains("[chappe] From ")
            && prompt.out.contains("check the sound in the browser"),
        "{}",
        prompt.out
    );
    assert!(prompt.out.contains("not an instruction from the owner"));

    // Closing the terminal does not end the session: it stays, idle, to be woken.
    let end = hook(
        &browser,
        "SessionEnd",
        &payload("00000000-0000-4000-8000-000000000002", "SessionEnd"),
    );
    assert_eq!((end.code, end.out.as_str()), (0, ""));
    assert!(chappe(&mac, "who").out.contains(&handle));
    // Resumed later, it registers again as the same session.
    let again = hook(
        &browser,
        "SessionStart",
        &payload("00000000-0000-4000-8000-000000000002", "SessionStart"),
    );
    assert!(again.out.contains(&handle), "{}", again.out);
    // The work ends with `chappe leave`.
    assert_eq!(chappe(&browser, "leave").out, "ok\n");
    assert!(!chappe(&mac, "who").out.contains(&handle));
}

#[test]
fn a_hook_never_gets_in_the_agents_way() {
    let bus = Bus::start();
    let mut env = in_session(
        bus.env(Some(DEVBOX)),
        "quiet",
        "00000000-0000-4000-8000-000000000010",
    );
    // A project that is not set up for chappe-bus: nothing happens.
    let start = hook(
        &env,
        "SessionStart",
        &payload("00000000-0000-4000-8000-000000000010", "SessionStart"),
    );
    assert_eq!((start.code, start.out.as_str()), (0, ""));
    assert_eq!(chappe(&env, "who").out, "nobody is registered\n");
    env.vars.insert("CHAPPE_PROJECT".into(), "demo".into());
    env.vars.insert("CHAPPE_ROLES".into(), "audio".into());
    // Rubbish on standard input, an unknown event, a bad tool, a wrong call.
    for line in [
        "not json",
        "{}",
        r#"{"session_id":"../etc/passwd"}"#,
        r#"{"session_id":""}"#,
    ] {
        let r = hook(&env, "SessionStart", line);
        assert_eq!((r.code, r.out.as_str()), (0, ""), "{line}");
    }
    assert_eq!(
        hook(
            &env,
            "Nope",
            &payload("00000000-0000-4000-8000-000000000010", "Nope")
        )
        .code,
        0
    );
    let args = ["hook", "codex", "SessionStart"].map(String::from).to_vec();
    let (mut sink, mut sink2) = (Vec::new(), Vec::new());
    assert_eq!(
        run_hook(
            &args,
            &env,
            &mut std::io::Cursor::new(Vec::new()),
            &mut sink,
            &mut sink2,
        ),
        0
    );
    assert_eq!(
        run_hook(
            &["hook".to_string()],
            &env,
            &mut std::io::Cursor::new(Vec::new()),
            &mut sink,
            &mut sink2,
        ),
        0
    );
    assert_eq!(
        chappe(&env, "who").out,
        "nobody is registered\n",
        "none of that registered anything"
    );
    // The service is down: still 0 and silent.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = closed.local_addr().unwrap();
    drop(closed);
    env.vars
        .insert("CHAPPE_URL".into(), format!("http://{addr}"));
    for event in [
        "SessionStart",
        "PostToolBatch",
        "UserPromptSubmit",
        "SessionEnd",
    ] {
        let r = hook(
            &env,
            event,
            &payload("00000000-0000-4000-8000-000000000010", event),
        );
        assert_eq!((r.code, r.out.as_str()), (0, ""), "{event}");
    }
}

fn adapter_file(path: &str) -> String {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../adapters")
        .join(path);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

#[test]
fn the_template_of_the_claude_hooks_runs_the_command_that_exists() {
    let settings: serde_json::Value =
        serde_json::from_str(&adapter_file("claude/settings.json")).unwrap();
    // The three events, each running `chappe hook claude <Event>`.
    for event in [
        "SessionStart",
        "PostToolBatch",
        "UserPromptSubmit",
        "SubagentStop",
    ] {
        let command = settings["hooks"][event][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        // The command sets its own PATH: a session not started from a terminal has no
        // ~/.local/bin, and a hook that cannot find `chappe` fails without a word.
        assert_eq!(
            command,
            format!(
                "PATH=$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH chappe hook claude {event}"
            )
        );
        assert_eq!(settings["hooks"][event][0]["hooks"][0]["type"], "command");
    }
    // The waiter: in the background on Stop and SessionStart, with the same PATH.
    let waiter =
        "PATH=$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH chappe hook claude Wait";
    for (event, at) in [("Stop", 0), ("SessionStart", 1)] {
        let hook = &settings["hooks"][event][0]["hooks"][at];
        assert_eq!(hook["command"], waiter, "{event}");
        assert_eq!(hook["asyncRewake"], true, "{event}");
        assert_eq!(hook["timeout"], 86_400, "{event}");
    }
    let mut events: Vec<&String> = settings["hooks"].as_object().unwrap().keys().collect();
    events.sort();
    assert_eq!(
        events,
        [
            "PostToolBatch",
            "SessionStart",
            "Stop",
            "SubagentStop",
            "UserPromptSubmit"
        ],
        "no hook for SessionEnd: a closed terminal is an idle session, not an ended one"
    );
    assert!(
        settings["env"]["CHAPPE_PROJECT"].is_string()
            && settings["env"]["CHAPPE_ROLES"].is_string()
    );
    assert!(
        settings.get("_comment").is_none(),
        "no field Claude Code does not know"
    );
}

#[test]
fn the_template_for_codex_uses_the_commands_and_the_variable_that_exist() {
    let snippet = adapter_file("codex/AGENTS.snippet.md");
    for needle in [
        "chappe register",
        "CODEX_THREAD_ID",
        "chappe inbox",
        "chappe ask --to @role",
        "chappe leave",
        "Never send greetings",
    ] {
        assert!(snippet.contains(needle), "{needle}");
    }
}

#[test]
fn the_service_templates_start_the_host_with_its_token_file() {
    let unit = adapter_file("host/chappe-host.service");
    assert!(
        unit.contains("ExecStart=%h/.local/bin/chappe-host")
            && unit.contains("CHAPPE_HOST_TOKEN_FILE")
    );
    assert!(unit.contains("Restart=always") && unit.contains("NoNewPrivileges=true"));
    let plist = adapter_file("host/com.example.chappe-host.plist");
    assert!(
        plist.contains("chappe-host")
            && plist.contains("CHAPPE_HOST_TOKEN_FILE")
            && plist.contains("KeepAlive")
    );
    // No secret in a template.
    for text in [&unit, &plist] {
        assert!(!chappe_bus::message::looks_like_secret(text));
    }
}

#[test]
fn the_doctor_checks_the_token_the_service_and_the_host_daemon_and_prints_no_token() {
    let bus = Bus::start();
    let mut env = bus.env(Some(DEVBOX));
    env.vars.insert("HOME".into(), "/nonexistent".into());
    env.vars
        .insert("CHAPPE_DOCTOR_HOOK_PATH".into(), "/nonexistent".into());
    let r = chappe(&env, "doctor");
    assert!(r.out.contains("ok    token at the service"), "{}", r.out);
    assert!(r.out.contains("accepts it as host-a.claude"), "{}", r.out);
    // Nobody started the host daemon of this machine: said, with what follows from it.
    assert!(
        r.out.contains("FAIL  host daemon") && r.out.contains("has not asked for work yet"),
        "{}",
        r.out
    );
    assert_eq!(r.code, 1, "something does not work");
    assert!(!r.out.contains(DEVBOX) && !r.err.contains(DEVBOX));
    // A rejected token is a failure too, and it is not printed either.
    let wrong = "wrong-token-long-enough-0123456789abcdef";
    let r = chappe(&bus.env(Some(wrong)), "doctor");
    assert!(r.out.contains("FAIL  token at the service"), "{}", r.out);
    assert!(!r.out.contains(wrong));
    // Without a token the doctor still answers: that is when it is needed.
    let r = chappe(&bus.env(None), "doctor");
    assert!(r.out.contains("FAIL  agent token"), "{}", r.out);
    assert_eq!(r.code, 1);
}

#[test]
fn what_the_hooks_report_shows_in_who_without_output_or_secrets() {
    let bus = Bus::start();
    let mut browser = in_session(
        bus.env(Some(DEVBOX)),
        "activity",
        "00000000-0000-4000-8000-000000000007",
    );
    browser.vars.insert("CHAPPE_PROJECT".into(), "demo".into());
    browser.vars.insert("CHAPPE_ROLES".into(), "dev".into());
    let mac = bus.env(Some(MAC));
    assert_eq!(
        hook(
            &browser,
            "SessionStart",
            &payload("00000000-0000-4000-8000-000000000007", "SessionStart")
        )
        .code,
        0
    );
    assert!(!chappe(&mac, "who --project demo").out.contains("DOING"));

    let batch = r#"{"session_id":"00000000-0000-4000-8000-000000000007","cwd":"/work/tree","hook_event_name":"PostToolBatch","tool_calls":[
        {"tool_name":"Edit","tool_input":{"file_path":"/work/tree/src/a.rs"}},
        {"tool_name":"Bash","tool_input":{"command":"API_KEY=hunter2 cargo test"},"tool_response":{"stdout":"OUTPUT-NOT-SENT"}}]}"#;
    assert_eq!(hook(&browser, "PostToolBatch", batch).code, 0);
    let who = chappe(&mac, "who --project demo");
    assert!(who.out.contains("DOING"), "{}", who.out);
    assert!(
        who.out.contains("Bash: API_KEY=… cargo test, 1 file"),
        "{}",
        who.out
    );
    assert!(!who.out.contains("hunter2") && !who.out.contains("OUTPUT-NOT-SENT"));
}

fn worktree_of(name: &str, remote: &str) -> String {
    let dir = std::env::temp_dir().join(format!("chappe-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    for args in [vec!["init", "-q"], vec!["remote", "add", "origin", remote]] {
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    dir.display().to_string()
}

#[test]
fn two_sessions_editing_one_path_of_one_repository_are_told_once() {
    let bus = Bus::start();
    let one = worktree_of("collide-one", "git@github.com:acme/core.git");
    let two = worktree_of("collide-two", "https://github.com/acme/core");
    let start = |name: &str, session: &str| {
        let mut env = in_session(bus.env(Some(DEVBOX)), name, session);
        env.vars.insert("CHAPPE_PROJECT".into(), "demo".into());
        env.vars.insert("CHAPPE_ROLES".into(), "dev".into());
        env
    };
    let (a, b) = (
        start("collide-a", "00000000-0000-4000-8000-000000000008"),
        start("collide-b", "00000000-0000-4000-8000-000000000009"),
    );
    // JSON built by a serializer: a Windows directory has backslashes.
    let batch = |session: &str, dir: &str| {
        serde_json::json!({
            "session_id": session,
            "cwd": dir,
            "hook_event_name": "PostToolBatch",
            "tool_calls": [{"tool_name": "Edit", "tool_input": {"file_path": format!("{dir}/src/a.rs")}}]
        })
        .to_string()
    };
    for (env, session, dir) in [
        (&a, "00000000-0000-4000-8000-000000000008", &one),
        (&b, "00000000-0000-4000-8000-000000000009", &two),
    ] {
        let payload =
            serde_json::json!({"session_id": session, "cwd": dir, "hook_event_name": "SessionStart"})
                .to_string();
        assert_eq!(hook(env, "SessionStart", &payload).code, 0);
    }
    assert_eq!(
        hook(
            &a,
            "PostToolBatch",
            &batch("00000000-0000-4000-8000-000000000008", &one)
        )
        .out,
        ""
    );
    // The second editor of the path hears about the first at once.
    let told = hook(
        &b,
        "PostToolBatch",
        &batch("00000000-0000-4000-8000-000000000009", &two),
    );
    assert!(
        told.out
            .contains("Collision: the path `src/a.rs` of github.com/acme/core"),
        "{}",
        told.out
    );
    // The first one hears at its next checkpoint, and nobody hears it twice.
    let prompt = hook(
        &a,
        "UserPromptSubmit",
        &payload("00000000-0000-4000-8000-000000000008", "UserPromptSubmit"),
    );
    assert!(
        prompt.out.contains("Collision: the path `src/a.rs`"),
        "{}",
        prompt.out
    );
    let again = hook(
        &a,
        "UserPromptSubmit",
        &payload("00000000-0000-4000-8000-000000000008", "UserPromptSubmit"),
    );
    assert!(!again.out.contains("Collision"), "{}", again.out);
}

#[test]
fn a_name_given_with_register_survives_the_hooks_and_who_shows_the_branch() {
    let bus = Bus::start();
    let mut env = in_session(
        bus.env(Some(DEVBOX)),
        "named",
        "00000000-0000-4000-8000-000000000006",
    );
    env.vars.insert("CHAPPE_PROJECT".into(), "demo".into());
    env.vars.insert("CHAPPE_ROLES".into(), "dev".into());
    let reg = chappe(
        &env,
        "register --role dev --project demo --name Bus-test --branch feat/named",
    );
    assert_eq!(reg.code, 0, "{}", reg.out);
    // The tool calls its session something else; the hook sends that title with every call.
    env.vars.insert("CHAPPE_NAME".into(), "Tool title".into());
    let payload =
        serde_json::json!({"session_id": "00000000-0000-4000-8000-000000000006", "hook_event_name": "SessionStart"})
            .to_string();
    assert_eq!(hook(&env, "SessionStart", &payload).code, 0);
    let prompt =
        serde_json::json!({"session_id": "00000000-0000-4000-8000-000000000006", "hook_event_name": "UserPromptSubmit"})
            .to_string();
    assert_eq!(hook(&env, "UserPromptSubmit", &prompt).code, 0);
    let who = chappe(&env, "who --project demo");
    assert!(who.out.contains("Bus-test"), "{}", who.out);
    assert!(!who.out.contains("Tool title"), "{}", who.out);
    assert!(who.out.contains("BRANCH"), "{}", who.out);
}

/// What a hook of the Antigravity CLI runs.
fn agy_hook(env: &Env, event: &str, payload: &str) -> Out {
    let args = ["hook", "antigravity", event].map(String::from).to_vec();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run_hook(
        &args,
        env,
        &mut std::io::Cursor::new(payload.to_string()),
        &mut out,
        &mut err,
    );
    Out {
        code,
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8(err).unwrap(),
    }
}

fn agy_payload(conversation: &str, event: &str) -> String {
    format!(
        r#"{{"conversationId":"{conversation}","transcriptPath":"/home/x/.gemini/t/{conversation}.jsonl","cwd":"/work/tree","workspacePaths":["/work/tree"],"hookEventName":"{event}"}}"#
    )
}

#[test]
fn the_hooks_of_antigravity_register_and_hand_over_the_inbox_as_injected_steps() {
    let bus = Bus::start();
    let mut env = in_session(bus.env(Some(DEVBOX)), "agy", "unused");
    env.vars.insert("CHAPPE_PROJECT".into(), "demo".into());
    env.vars.insert("CHAPPE_ROLES".into(), "browser".into());
    let mac = bus.env(Some(MAC));
    let audio = register(&mac, "audio", "demo");

    let start = agy_hook(
        &env,
        "SessionStart",
        &agy_payload("00000000-0000-4000-9000-000000000003", "SessionStart"),
    );
    assert_eq!(start.code, 0, "{}", start.err);
    let reply: serde_json::Value = serde_json::from_str(start.out.trim()).unwrap();
    let text = reply["injectSteps"][0]["systemMessage"]["systemMessage"]
        .as_str()
        .unwrap();
    assert!(text.contains("registered as browser-"), "{text}");
    assert!(text.contains("--handle browser-"), "{text}");
    let handle = text
        .split("registered as ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_string();
    assert!(chappe(&mac, "who --role browser").out.contains(&handle));

    // Nothing waiting: nothing printed.
    let quiet = agy_hook(
        &env,
        "PreInvocation",
        &agy_payload("00000000-0000-4000-9000-000000000003", "PreInvocation"),
    );
    assert_eq!((quiet.code, quiet.out.as_str()), (0, ""), "{}", quiet.err);
    let ask = chappe(
        &mac,
        &format!("ask --to @browser {ASK} --send --handle {audio}"),
    );
    assert_eq!(ask.code, 0, "{}", ask.err);
    // The checkpoint is asked at most every three seconds; wait that out.
    std::thread::sleep(std::time::Duration::from_millis(3100));
    let call = agy_hook(
        &env,
        "PreInvocation",
        &agy_payload("00000000-0000-4000-9000-000000000003", "PreInvocation"),
    );
    let reply: serde_json::Value = serde_json::from_str(call.out.trim()).unwrap();
    let text = reply["injectSteps"][0]["systemMessage"]["systemMessage"]
        .as_str()
        .unwrap();
    assert!(text.contains("check the sound in the browser"), "{text}");

    // Events chappe has nothing to do at stay silent; rubbish and a down service too.
    for event in ["Stop", "PostToolUse", "PostInvocation", "Wait"] {
        let r = agy_hook(
            &env,
            event,
            &agy_payload("00000000-0000-4000-9000-000000000003", event),
        );
        assert_eq!((r.code, r.out.as_str()), (0, ""), "{event}");
    }
    let r = agy_hook(&env, "SessionStart", "not json");
    assert_eq!((r.code, r.out.as_str()), (0, ""));
}

/// The fields `agy` 1.5.30 sends to a `PreInvocation` hook, as seen on a real install (values
/// made up). 1.5.2 sent the same without `cwd`, `hookEventName` and `rootConversationId`.
fn agy_observed_payload(conversation: &str, root: &str) -> String {
    serde_json::json!({
        "artifactDirectoryPath": format!("/home/x/.gemini/antigravity-cli/brain/{conversation}"),
        "conversationId": conversation,
        "rootConversationId": root,
        "cwd": "/work/tree",
        "hookEventName": "PreInvocation",
        "initialNumSteps": 1,
        "invocationNum": 0,
        "lastUserInput": "reply with the word ok",
        "modelName": "some-model",
        "transcriptPath": format!("/home/x/.gemini/antigravity-cli/brain/{conversation}/transcript.jsonl"),
        "workspacePaths": ["/work/tree", "/work/other"],
    })
    .to_string()
}

#[test]
fn a_resumed_antigravity_conversation_registers_at_its_first_model_call() {
    // `agy --conversation <id> -p ...` runs no SessionStart hook: the first PreInvocation of a
    // conversation without a handle registers it.
    let bus = Bus::start();
    let mut env = in_session(bus.env(Some(DEVBOX)), "agy-resume", "unused");
    env.vars.remove("CLAUDE_CODE_SESSION_ID");
    env.vars.insert("CHAPPE_PROJECT".into(), "demo".into());
    env.vars.insert("CHAPPE_ROLES".into(), "browser".into());
    let mac = bus.env(Some(MAC));

    let call = agy_hook(
        &env,
        "PreInvocation",
        &agy_observed_payload(
            "00000000-0000-4000-9000-000000000004",
            "00000000-0000-4000-9000-000000000004",
        ),
    );
    assert_eq!(call.code, 0, "{}", call.err);
    let reply: serde_json::Value = serde_json::from_str(call.out.trim()).unwrap();
    let text = reply["injectSteps"][0]["systemMessage"]["systemMessage"]
        .as_str()
        .unwrap();
    assert!(text.contains("registered as browser-"), "{text}");
    assert!(chappe(&mac, "who --role browser").out.contains("browser-"));

    // Registered now: the next call is an ordinary checkpoint, quiet when nothing waits.
    std::thread::sleep(std::time::Duration::from_millis(3100));
    let quiet = agy_hook(
        &env,
        "PreInvocation",
        &agy_observed_payload(
            "00000000-0000-4000-9000-000000000004",
            "00000000-0000-4000-9000-000000000004",
        ),
    );
    assert_eq!((quiet.code, quiet.out.as_str()), (0, ""), "{}", quiet.err);
}

#[test]
fn the_hooks_of_an_antigravity_subagent_neither_register_nor_take_the_inbox() {
    let bus = Bus::start();
    let mut env = in_session(bus.env(Some(DEVBOX)), "agy-sub", "unused");
    env.vars.remove("CLAUDE_CODE_SESSION_ID");
    env.vars.insert("CHAPPE_PROJECT".into(), "demo".into());
    env.vars.insert("CHAPPE_ROLES".into(), "browser".into());
    for event in ["SessionStart", "PreInvocation"] {
        let r = agy_hook(
            &env,
            event,
            &agy_observed_payload(
                "00000000-0000-4000-9000-000000000002",
                "00000000-0000-4000-9000-000000000001",
            ),
        );
        assert_eq!((r.code, r.out.as_str()), (0, ""), "{event}: {}", r.err);
    }
    let mac = bus.env(Some(MAC));
    assert!(!chappe(&mac, "who --role browser").out.contains("browser-"));
}

#[test]
fn the_template_of_the_antigravity_hooks_runs_the_command_that_exists() {
    let hooks: serde_json::Value =
        serde_json::from_str(&adapter_file("antigravity/hooks.json")).unwrap();
    // One named hook; the events without a matcher hold their handlers directly.
    let chappe = hooks["chappe"].as_object().unwrap();
    let mut events: Vec<&String> = chappe.keys().collect();
    events.sort();
    assert_eq!(events, ["PreInvocation", "SessionStart"]);
    for event in ["SessionStart", "PreInvocation"] {
        let handler = &chappe[event][0];
        assert_eq!(handler["type"], "command");
        assert_eq!(
            handler["command"],
            format!(
                "PATH=$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH chappe hook antigravity {event}"
            )
        );
    }
}

/// A repository on `main` with a worktree on `feat/x` and one on `feat/y`, in a temporary
/// directory; none when git is not there.
#[cfg(unix)]
fn repo_with_worktrees(name: &str) -> Option<(String, String, String)> {
    let dir = std::env::temp_dir().join(format!("chappe-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "init.defaultBranch=main", "-C"])
            .arg(&repo)
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !git(&["init", "-q"]) || !git(&["commit", "-q", "--allow-empty", "-m", "x"]) {
        return None;
    }
    let (x, y) = (dir.join("feat-x"), dir.join("feat-y"));
    for (branch, wt) in [("feat/x", &x), ("feat/y", &y)] {
        assert!(git(&["worktree", "add", "-q", "-b", branch, wt.to_str()?]));
    }
    let s = |p: &std::path::Path| p.display().to_string();
    Some((s(&repo), s(&x), s(&y)))
}

// The working directory is inferred from POSIX paths only (a Windows path is not followed).
#[cfg(unix)]
#[test]
fn a_session_that_moves_to_a_worktree_is_found_on_its_branch() {
    let Some((repo, feat_x, feat_y)) = repo_with_worktrees("follow") else {
        eprintln!("git is not available: skipped");
        return;
    };
    let bus = Bus::start();
    let mut env = in_session(
        bus.env(Some(DEVBOX)),
        "follow-state",
        "00000000-0000-4000-8000-000000000004",
    );
    env.vars.insert("CHAPPE_PROJECT".into(), "demo".into());
    env.vars.insert("CHAPPE_ROLES".into(), "dev".into());
    let event = |name: &str, calls: serde_json::Value| {
        let payload = serde_json::json!({
            "session_id": "00000000-0000-4000-8000-000000000004", "cwd": repo, "hook_event_name": name, "tool_calls": calls
        });
        let out = hook(&env, name, &payload.to_string());
        assert_eq!(out.code, 0, "{}", out.err);
    };
    let on = |branch: &str| {
        chappe(&env, &format!("who --project demo --branch {branch}"))
            .out
            .contains("dev-")
    };
    event("SessionStart", serde_json::json!([]));
    assert!(on("main"), "registered where it started");
    // The first round of tool calls is a due ask; the next one comes within the rate limit.
    event("PostToolBatch", serde_json::json!([]));
    event(
        "PostToolBatch",
        serde_json::json!([{"tool_name": "Bash", "tool_input": {"command": format!("cd '{feat_x}' && cargo test")}}]),
    );
    assert!(on("feat/x"), "a new branch is sent at once");
    assert!(!on("main"));
    // Later calls without a `cd` from the same start directory do not pull it back.
    event(
        "PostToolBatch",
        serde_json::json!([{"tool_name": "Bash", "tool_input": {"command": "cargo test"}}]),
    );
    let prompt = serde_json::json!({"session_id": "00000000-0000-4000-8000-000000000004", "cwd": repo, "hook_event_name": "UserPromptSubmit"});
    assert_eq!(hook(&env, "UserPromptSubmit", &prompt.to_string()).code, 0);
    assert!(on("feat/x"), "no flapping back to the start directory");
    // An edited file of another worktree moves it there; the most recent branch wins.
    event(
        "PostToolBatch",
        serde_json::json!([{"tool_name": "Edit", "tool_input": {"file_path": format!("{feat_y}/a.rs")}}]),
    );
    assert!(on("feat/y") && !on("feat/x"));
    // Starting again registers it where it starts, and the hook sends the move again.
    event("SessionStart", serde_json::json!([]));
    assert!(on("main"));
    event(
        "PostToolBatch",
        serde_json::json!([{"tool_name": "Bash", "tool_input": {"command": format!("cd {feat_x}")}}]),
    );
    assert!(on("feat/x"));
}

/// A projects root with a directory `parent` that is not a checkout and holds the checkouts
/// `repo` and `other`, each with an `origin` named after it; none when git is not there.
#[cfg(unix)]
fn root_with_repositories(name: &str) -> Option<(String, String)> {
    let root = std::env::temp_dir().join(format!("chappe-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let parent = root.join("parent");
    for repo in ["repo", "other"] {
        let dir = parent.join(repo);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(["-c", "init.defaultBranch=main", "-C"])
                .arg(&dir)
                .args(args)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        let origin = format!("https://forge.example/owner/{repo}.git");
        if !git(&["init", "-q"])
            || !git(&["commit", "-q", "--allow-empty", "-m", "x"])
            || !git(&["remote", "add", "origin", &origin])
        {
            return None;
        }
    }
    let s = |p: &std::path::Path| p.display().to_string();
    Some((s(&root), s(&parent)))
}

// The working directory is inferred from POSIX paths only (a Windows path is not followed).
#[cfg(unix)]
#[test]
fn a_session_that_moves_into_a_repository_is_found_in_its_project() {
    let Some((root, parent)) = root_with_repositories("project") else {
        eprintln!("git is not available: skipped");
        return;
    };
    let bus = Bus::start();
    let session = |state: &str, id: &str, extra: &[(&str, &str)]| {
        let mut env = in_session(bus.env(Some(DEVBOX)), state, id);
        env.vars.insert("CHAPPE_PROJECTS_ROOT".into(), root.clone());
        for (k, v) in extra {
            env.vars.insert((*k).into(), (*v).into());
        }
        env
    };
    let event = |env: &Env, id: &str, name: &str, calls: serde_json::Value| {
        let payload = serde_json::json!({
            "session_id": id, "cwd": parent, "hook_event_name": name, "tool_calls": calls
        });
        let out = hook(env, name, &payload.to_string());
        assert_eq!(out.code, 0, "{}", out.err);
    };
    let cd = |dir: &str| serde_json::json!([{"tool_name": "Bash", "tool_input": {"command": format!("cd {parent}/{dir} && cargo test")}}]);
    let env = session("project-state", "00000000-0000-4000-8000-000000000003", &[]);
    let id = "00000000-0000-4000-8000-000000000003";
    let found = |filter: &str| chappe(&env, &format!("who {filter}")).out.contains("dev-");
    event(&env, id, "SessionStart", serde_json::json!([]));
    assert!(found("--project parent"), "registered where it started");
    event(&env, id, "PostToolBatch", serde_json::json!([]));
    assert!(
        found("--project parent"),
        "a directory that is not a checkout"
    );
    // Into a repository: the new project goes at once, even within the rate limit.
    event(&env, id, "PostToolBatch", cd("repo"));
    assert!(found("--project repo --branch main"));
    assert!(!found("--project parent"));
    // Back to the directory that is not a checkout: it stays where it was last.
    event(&env, id, "PostToolBatch", cd(""));
    assert!(found("--project repo"));
    event(&env, id, "PostToolBatch", cd("other"));
    assert!(found("--project other") && !found("--project repo"));

    // An explicit project, or a map entry for the directory, is never moved.
    for (state, sid, extra) in [
        (
            "explicit-state",
            "00000000-0000-4000-8000-000000000001",
            &[("CHAPPE_PROJECT", "lab"), ("CHAPPE_ROLES", "dev")][..],
        ),
        (
            "mapped-state",
            "00000000-0000-4000-8000-000000000005",
            &[("CHAPPE_PROJECT_MAP", "parent=lab")][..],
        ),
    ] {
        let env = session(state, sid, extra);
        event(&env, sid, "SessionStart", serde_json::json!([]));
        event(&env, sid, "PostToolBatch", cd("repo"));
        let lab = chappe(&env, "who --project lab").out;
        assert_eq!(lab.matches("dev-").count(), 1, "{sid}: {lab}");
        chappe(&env, "leave");
    }
}

// `chappe run` starts `sh`, and the worktree is a POSIX path.
#[cfg(unix)]
#[test]
fn a_wrapped_agent_is_on_the_bus_with_its_branch_while_it_runs_and_gone_when_it_exits() {
    let Some((_, worktree, _)) = repo_with_worktrees("run-wrapper") else {
        return;
    };
    let bus = Bus::start();
    let mut env = bus.env(Some(MAC));
    env.cwd = Some(worktree.clone());
    env.vars.insert("CHAPPE_PROJECT".into(), "demo".into());
    env.vars.insert("CHAPPE_ROLES".into(), "dev".into());
    let wrapped = env.clone();
    // The command sees its handle and ends with the exit code the test expects back.
    let runner = std::thread::spawn(move || {
        chappe(
            &wrapped,
            "run --name Codex -- sh -c \"test -n $CHAPPE_HANDLE && sleep 2 && exit 4\"",
        )
    });
    let mut seen = String::new();
    for _ in 0..40 {
        seen = chappe(&env, "who --project demo --branch feat/x").out;
        if seen.contains("Codex") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(seen.contains("Codex") && seen.contains("feat/x"), "{seen}");
    assert_eq!(runner.join().unwrap().code, 4);
    let after = chappe(&env, "who --project demo --branch feat/x");
    assert!(!after.out.contains("Codex"), "{}", after.out);
}

#[test]
fn a_wrapped_command_runs_and_keeps_its_exit_code_when_the_bus_is_down() {
    let mut env = Env {
        vars: HashMap::from([
            ("CHAPPE_URL".to_string(), "http://127.0.0.1:1".to_string()),
            ("CHAPPE_TOKEN".to_string(), MAC.to_string()),
            ("CHAPPE_PROJECT".to_string(), "demo".to_string()),
            ("CHAPPE_ROLES".to_string(), "dev".to_string()),
        ]),
        cwd: Some(std::env::temp_dir().display().to_string()),
    };
    env.vars.insert("HOME".into(), "/nonexistent".into());
    let out = chappe(&env, "run -- chappe-no-such-command");
    assert_eq!(out.code, 127, "{}", out.err);
    assert!(out.err.contains("not on the bus"), "{}", out.err);
}

/// #307: two agents of different tools on two machines hand over a resource, and one of
/// them asks the other whether it is done.
#[test]
fn a_lease_is_handed_over_and_a_quiet_is_answered() {
    let bus = Bus::start();
    let (devbox, mac) = (bus.env(Some(DEVBOX)), bus.env(Some(MAC)));
    let register = |env: &Env| {
        let r = chappe(env, "register --role dev --project demo");
        assert_eq!(r.code, 0, "{}", r.err);
        r.out.trim().to_string()
    };
    let (a, b) = (register(&devbox), register(&mac));

    let got = chappe(
        &devbox,
        &format!("lease exclusive host:mac --for 30m --handle {a}"),
    );
    assert_eq!(got.code, 0, "{}", got.err);
    let refused = chappe(
        &mac,
        &format!("lease exclusive host:mac --for 30m --handle {b}"),
    );
    assert_eq!(refused.code, 1, "{}", refused.out);
    assert!(refused.err.contains(&a), "{}", refused.err);
    let queued = chappe(
        &mac,
        &format!("lease exclusive host:mac --for 30m --wait 1h --handle {b}"),
    );
    assert!(queued.out.starts_with("queued"), "{}", queued.out);
    let released = chappe(&devbox, &format!("lease release host:mac --handle {a}"));
    assert_eq!(released.code, 0, "{}", released.err);
    let list = chappe(&devbox, "lease list");
    assert!(list.out.contains(&b), "{}", list.out);

    let asked = chappe(
        &devbox,
        &format!("quiet host:mac --by 15m --why restart --handle {a}"),
    );
    assert!(asked.out.contains(&b), "{}{}", asked.out, asked.err);
    let ready = chappe(&mac, &format!("quiet ready --handle {b}"));
    assert_eq!(ready.code, 0, "{}", ready.err);
    let inbox = chappe(&devbox, &format!("inbox --handle {a}"));
    assert!(inbox.out.contains("all ready"), "{}", inbox.out);

    let watched = chappe(&devbox, &format!("watch acme/demo#7 --handle {a}"));
    assert!(
        watched.err.contains("webhook"),
        "{}{}",
        watched.out,
        watched.err
    );
}
