//! The waiter (`chappe hook claude Wait`) against a real chappe-bus on a local port.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use chappe_bus::auth::hash_token;
use chappe_bus::store::{Store, TokenEntry};
use chappe_bus::web::{AppState, serve};
use chappe_hooks::hook::{WaitLimits, wait};
use chappe_hooks::{Env, run};
use serde_json::json;
use tokio::sync::watch;

const DEVBOX: &str = "devbox-token-long-enough-0123456789abcdef";
const MAC: &str = "mac-token-long-enough-0123456789-ABCDEF";

struct Bus {
    addr: SocketAddr,
    state: std::sync::Arc<AppState>,
    _stop: watch::Sender<bool>,
}

impl Bus {
    fn start() -> Bus {
        let store = Store::open_in_memory().unwrap();
        store
            .ensure_projects(&["all".into(), "demo".into()])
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
                entry("mac.claude", "mac", "claude", MAC),
            ])
            .unwrap();
        let (stop, shutdown) = watch::channel(false);
        let state = AppState::new(store, shutdown);
        let shared = state.clone();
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
        Bus {
            addr,
            state: shared,
            _stop: stop,
        }
    }
}

/// A state directory of its own for each test, removed at the end.
struct StateDir(PathBuf);

impl StateDir {
    fn new(name: &str) -> StateDir {
        let dir = std::env::temp_dir().join(format!("chappe-waiter-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        StateDir(dir)
    }
}

impl Drop for StateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn env(bus: &Bus, token: &str, state: &StateDir, extra: &[(&str, &str)]) -> Env {
    let mut vars = HashMap::from([
        ("CHAPPE_URL".to_string(), format!("http://{}", bus.addr)),
        ("CHAPPE_TOKEN".to_string(), token.to_string()),
        (
            "XDG_STATE_HOME".to_string(),
            state.0.to_string_lossy().into_owned(),
        ),
    ]);
    for (k, v) in extra {
        vars.insert((*k).into(), (*v).into());
    }
    Env {
        vars,
        cwd: Some("/work/tree".into()),
    }
}

fn chappe(env: &Env, args: &[&str]) -> (i32, String) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(&args, env, &mut out, &mut err);
    assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
    (code, String::from_utf8(out).unwrap())
}

/// Registers a session the way a hand-registered Claude Code session is: the
/// handle is remembered for the session id of the tool.
fn register(env: &Env, role: &str) -> String {
    let (_, out) = chappe(env, &["register", "--role", role, "--project", "demo"]);
    out.lines().next().unwrap().trim().to_string()
}

/// `CLAUDE_PID` as Claude Code sets it for its hooks: the hook's parent.
fn claude_pid() -> String {
    #[cfg(unix)]
    return std::os::unix::process::parent_id().to_string();
    #[cfg(not(unix))]
    return "1".to_string();
}

fn fast() -> WaitLimits {
    WaitLimits {
        poll_secs: 1,
        lifetime: Duration::from_secs(20),
        handle_grace: Duration::from_millis(200),
    }
}

fn run_wait(env: &Env, session_id: &str, limits: WaitLimits) -> (i32, String) {
    run_wait_on(
        env,
        json!({"session_id": session_id, "hook_event_name": "Stop"}),
        limits,
    )
}

fn run_wait_on(env: &Env, payload: serde_json::Value, limits: WaitLimits) -> (i32, String) {
    let mut err = Vec::new();
    let code = wait(env, &payload, &limits, &mut err);
    (code, String::from_utf8(err).unwrap())
}

#[test]
fn an_ask_wakes_the_waiting_session_within_seconds() {
    let bus = Bus::start();
    let state = StateDir::new("ask");
    let idle_env = env(
        &bus,
        DEVBOX,
        &state,
        &[
            (
                "CLAUDE_CODE_SESSION_ID",
                "00000000-0000-4000-8000-000000000203",
            ),
            ("CLAUDE_PID", &claude_pid()),
        ],
    );
    let idle = register(&idle_env, "browser");
    let mac_state = StateDir::new("ask-mac");
    let mac = env(
        &bus,
        MAC,
        &mac_state,
        &[(
            "CLAUDE_CODE_SESSION_ID",
            "00000000-0000-4000-8000-000000000205",
        )],
    );
    let asker = register(&mac, "audio");

    let waiter = std::thread::spawn(move || {
        let started = Instant::now();
        let (code, err) = run_wait(&idle_env, "00000000-0000-4000-8000-000000000203", fast());
        (code, err, started.elapsed())
    });
    std::thread::sleep(Duration::from_millis(1500));
    let (_, sent) = chappe(
        &mac,
        &[
            "ask",
            "--handle",
            &asker,
            "--to",
            &idle,
            "--what",
            "check the sound",
            "--why",
            "new driver",
            "--expect",
            "works or not",
            "--by",
            "30m",
            "--send",
        ],
    );
    assert!(
        sent.contains("within seconds"),
        "the sender is told: {sent}"
    );
    let sent_at = Instant::now();
    let (code, err, _) = waiter.join().unwrap();
    assert_eq!(code, 2, "exit 2 wakes Claude Code: {err}");
    assert!(
        err.starts_with("[chappe] Woken by a message from the bus"),
        "{err}"
    );
    assert!(err.contains("check the sound"), "{err}");
    assert!(err.contains("chappe answer --ask"), "{err}");
    // Nothing is left handed over: the hook acknowledged what it printed.
    let agent = chappe_bus::store::Agent {
        machine: "host-a".into(),
        tool: "claude".into(),
    };
    let settled = bus
        .state
        .store
        .ack_handed(&agent, &idle, &[1, 2, 3], chappe_bus::store::now())
        .unwrap();
    assert_eq!(settled, 0, "the hook acknowledged what it printed");
    assert!(
        sent_at.elapsed() < Duration::from_secs(5),
        "woken {:?} after the ask",
        sent_at.elapsed()
    );
}

#[test]
fn with_nothing_to_deliver_the_waiter_ends_quietly() {
    let bus = Bus::start();
    let state = StateDir::new("quiet");
    let e = env(
        &bus,
        DEVBOX,
        &state,
        &[(
            "CLAUDE_CODE_SESSION_ID",
            "00000000-0000-4000-8000-000000000214",
        )],
    );
    register(&e, "browser");
    let limits = WaitLimits {
        lifetime: Duration::from_secs(2),
        ..fast()
    };
    let started = Instant::now();
    assert_eq!(
        run_wait(&e, "00000000-0000-4000-8000-000000000214", limits),
        (0, String::new())
    );
    assert!(started.elapsed() < Duration::from_secs(6));
}

#[test]
fn a_newer_waiter_of_the_same_claude_process_takes_over() {
    let bus = Bus::start();
    let state = StateDir::new("newer");
    let e = env(
        &bus,
        DEVBOX,
        &state,
        &[
            (
                "CLAUDE_CODE_SESSION_ID",
                "00000000-0000-4000-8000-000000000210",
            ),
            ("CLAUDE_PID", &claude_pid()),
        ],
    );
    register(&e, "browser");
    let e2 = e.clone();
    let older = std::thread::spawn(move || {
        let started = Instant::now();
        let r = run_wait(&e2, "00000000-0000-4000-8000-000000000210", fast());
        (r, started.elapsed())
    });
    std::thread::sleep(Duration::from_millis(1200));
    let lock = state
        .0
        .join("chappe")
        .join("handles")
        .join(format!("waiter-{}", claude_pid()));
    assert_eq!(
        std::fs::read_to_string(&lock).unwrap().trim(),
        std::process::id().to_string(),
        "the running waiter holds the lock"
    );
    // A newer waiter of the same Claude Code process (a later Stop) writes its own pid.
    std::fs::write(&lock, "999999\n").unwrap();
    let ((code, err), took) = older.join().unwrap();
    assert_eq!((code, err.as_str()), (0, ""), "the older one ends quietly");
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert_eq!(
        std::fs::read_to_string(&lock).unwrap(),
        "999999\n",
        "the newer waiter's lock is left alone"
    );
}

#[test]
fn the_owner_can_keep_a_session_quiet() {
    let bus = Bus::start();
    let state = StateDir::new("off");
    let e = env(
        &bus,
        DEVBOX,
        &state,
        &[
            (
                "CLAUDE_CODE_SESSION_ID",
                "00000000-0000-4000-8000-000000000212",
            ),
            ("CHAPPE_WAKE", "off"),
        ],
    );
    register(&e, "browser");
    let started = Instant::now();
    assert_eq!(
        run_wait(&e, "00000000-0000-4000-8000-000000000212", fast()),
        (0, String::new())
    );
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn an_unregistered_session_or_an_older_service_ends_the_waiter() {
    let bus = Bus::start();
    let state = StateDir::new("none");
    let e = env(&bus, DEVBOX, &state, &[]);
    let started = Instant::now();
    assert_eq!(
        run_wait(&e, "00000000-0000-4000-8000-000000000202", fast()),
        (0, String::new())
    );
    // A service without /v1/wait answers 404.
    let registered = env(
        &bus,
        DEVBOX,
        &state,
        &[(
            "CLAUDE_CODE_SESSION_ID",
            "00000000-0000-4000-8000-000000000204",
        )],
    );
    register(&registered, "browser");
    let mut old = registered.clone();
    old.vars.insert(
        "CHAPPE_URL".into(),
        format!("http://{}/no-such-prefix", bus.addr),
    );
    assert_eq!(
        run_wait(&old, "00000000-0000-4000-8000-000000000204", fast()),
        (0, String::new())
    );
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[cfg(target_os = "linux")]
#[test]
fn a_waiter_whose_claude_code_is_gone_ends() {
    let bus = Bus::start();
    let state = StateDir::new("orphan");
    // Claude Code crashed: the hook's parent is no longer CLAUDE_PID.
    let e = env(
        &bus,
        DEVBOX,
        &state,
        &[
            (
                "CLAUDE_CODE_SESSION_ID",
                "00000000-0000-4000-8000-000000000211",
            ),
            ("CLAUDE_PID", "1999999999"),
        ],
    );
    register(&e, "browser");
    let started = Instant::now();
    assert_eq!(
        run_wait(&e, "00000000-0000-4000-8000-000000000211", fast()),
        (0, String::new())
    );
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn locks_left_by_waiters_that_were_killed_are_cleared() {
    let bus = Bus::start();
    let state = StateDir::new("stale");
    let dir = state.0.join("chappe").join("handles");
    std::fs::create_dir_all(&dir).unwrap();
    // Claude Code ends a waiter with SIGTERM, so its lock stays behind.
    let stale = dir.join("waiter-12345");
    std::fs::write(&stale, "1\n").unwrap();
    let two_days = std::time::SystemTime::now() - Duration::from_secs(2 * 86_400);
    std::fs::File::options()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(two_days)
        .unwrap();
    let fresh = dir.join("waiter-67890");
    std::fs::write(&fresh, "2\n").unwrap();
    let e = env(
        &bus,
        DEVBOX,
        &state,
        &[(
            "CLAUDE_CODE_SESSION_ID",
            "00000000-0000-4000-8000-000000000213",
        )],
    );
    assert_eq!(
        run_wait(&e, "00000000-0000-4000-8000-000000000213", fast()),
        (0, String::new())
    );
    assert!(!stale.exists(), "older than any waiter can live");
    assert!(fresh.exists(), "a live waiter's lock is kept");
}

fn ask_from_mac(bus: &Bus, state: &StateDir, to: &str) -> String {
    let mac = env(
        bus,
        MAC,
        state,
        &[(
            "CLAUDE_CODE_SESSION_ID",
            "00000000-0000-4000-8000-000000000205",
        )],
    );
    let asker = register(&mac, "audio");
    chappe(
        &mac,
        &[
            "ask",
            "--handle",
            &asker,
            "--to",
            to,
            "--what",
            "check the sound",
            "--why",
            "new driver",
            "--expect",
            "works or not",
            "--by",
            "30m",
            "--send",
        ],
    )
    .1
}

#[test]
fn a_waiter_started_by_a_compaction_does_not_mark_a_working_session_idle() {
    let bus = Bus::start();
    let state = StateDir::new("compact");
    let e = env(
        &bus,
        DEVBOX,
        &state,
        &[(
            "CLAUDE_CODE_SESSION_ID",
            "00000000-0000-4000-8000-000000000209",
        )],
    );
    let me = register(&e, "browser");
    let waiter = std::thread::spawn(move || {
        let payload = json!({"session_id": "00000000-0000-4000-8000-000000000209", "hook_event_name": "SessionStart", "source": "compact"});
        let limits = WaitLimits {
            lifetime: Duration::from_secs(3),
            ..fast()
        };
        run_wait_on(&e, payload, limits)
    });
    std::thread::sleep(Duration::from_millis(1200));
    let mac_state = StateDir::new("compact-mac");
    let sent = ask_from_mac(&bus, &mac_state, &me);
    assert!(!sent.contains("within seconds"), "{sent}");
    assert_eq!(
        waiter.join().unwrap(),
        (0, String::new()),
        "left to the checkpoint"
    );
}

#[test]
fn a_waiter_whose_parent_is_a_shell_keeps_waiting() {
    let bus = Bus::start();
    let state = StateDir::new("shell");
    // Claude Code is alive but is not the direct parent (a shell runs the hook).
    let alive = std::process::id().to_string();
    let e = env(
        &bus,
        DEVBOX,
        &state,
        &[
            (
                "CLAUDE_CODE_SESSION_ID",
                "00000000-0000-4000-8000-000000000208",
            ),
            ("CLAUDE_PID", &alive),
        ],
    );
    register(&e, "browser");
    let limits = WaitLimits {
        lifetime: Duration::from_secs(2),
        ..fast()
    };
    let started = Instant::now();
    assert_eq!(
        run_wait(&e, "00000000-0000-4000-8000-000000000208", limits),
        (0, String::new())
    );
    assert!(
        started.elapsed() >= Duration::from_secs(2),
        "it did not give up at once"
    );
}

#[test]
fn a_lock_that_cannot_be_written_does_not_stop_the_waiter() {
    let bus = Bus::start();
    let state = StateDir::new("rolock");
    let e = env(
        &bus,
        DEVBOX,
        &state,
        &[
            (
                "CLAUDE_CODE_SESSION_ID",
                "00000000-0000-4000-8000-000000000207",
            ),
            ("CLAUDE_PID", &claude_pid()),
        ],
    );
    let me = register(&e, "browser");
    // Something that is not a file sits where the lock goes.
    let lock = state
        .0
        .join("chappe")
        .join("handles")
        .join(format!("waiter-{}", claude_pid()));
    std::fs::create_dir_all(&lock).unwrap();
    let waiter =
        std::thread::spawn(move || run_wait(&e, "00000000-0000-4000-8000-000000000207", fast()));
    std::thread::sleep(Duration::from_millis(1500));
    let mac_state = StateDir::new("rolock-mac");
    ask_from_mac(&bus, &mac_state, &me);
    let (code, err) = waiter.join().unwrap();
    assert_eq!(code, 2, "{err}");
}

#[cfg(unix)]
#[test]
fn without_claude_pid_the_lock_is_kept_per_parent_process() {
    let bus = Bus::start();
    let state = StateDir::new("noclaudepid");
    let e = env(
        &bus,
        DEVBOX,
        &state,
        &[(
            "CLAUDE_CODE_SESSION_ID",
            "00000000-0000-4000-8000-000000000206",
        )],
    );
    register(&e, "browser");
    let waiter = std::thread::spawn(move || {
        let limits = WaitLimits {
            lifetime: Duration::from_secs(2),
            ..fast()
        };
        run_wait(&e, "00000000-0000-4000-8000-000000000206", limits)
    });
    std::thread::sleep(Duration::from_millis(800));
    let lock = state
        .0
        .join("chappe")
        .join("handles")
        .join(format!("waiter-{}", claude_pid()));
    assert!(lock.exists(), "keyed by the parent, not by the session id");
    waiter.join().unwrap();
}

#[test]
fn a_headless_run_is_never_held_by_the_waiter() {
    let bus = Bus::start();
    let state = StateDir::new("headless");
    let e = env(
        &bus,
        DEVBOX,
        &state,
        &[
            (
                "CLAUDE_CODE_SESSION_ID",
                "00000000-0000-4000-8000-000000000201",
            ),
            ("CLAUDE_CODE_ENTRYPOINT", "sdk-cli"),
        ],
    );
    register(&e, "browser");
    let started = Instant::now();
    let (code, err) = run_wait(&e, "00000000-0000-4000-8000-000000000201", fast());
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "held for {:?}",
        started.elapsed()
    );
}
