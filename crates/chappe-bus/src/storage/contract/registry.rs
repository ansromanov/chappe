//! The contract of [`RegistryStore`]. Each test runs on every backend, once called
//! directly and once inside `atomic` (see [`Backend::each_way`]).

use super::*;
use crate::registry::{
    DEFAULT_EPHEMERAL_TTL_SECS, Filter, NewSession, PROCESS_GONE_AFTER_SECS, Session,
};
use crate::storage::RegistryStore;
use crate::storage::registry::{METHODS, StoredToken};
use crate::store::{Agent, TokenEntry};

const T0: i64 = 1_800_000_000;
const DAY: i64 = 24 * 60 * 60;

fn agent(tool: &str) -> Agent {
    Agent {
        machine: "host-a".into(),
        tool: tool.into(),
    }
}

fn new(role: &str, project: &str) -> NewSession {
    NewSession {
        roles: vec![role.into()],
        project: project.into(),
        ..NewSession::default()
    }
}

fn with_id(role: &str, session_id: &str) -> NewSession {
    NewSession {
        session_id: Some(session_id.into()),
        ..new(role, "p")
    }
}

fn get(r: &dyn RegistryStore, handle: &str) -> Session {
    r.session(handle).unwrap().unwrap()
}

fn handles(sessions: Vec<Session>) -> Vec<String> {
    let mut out: Vec<String> = sessions.into_iter().map(|s| s.handle).collect();
    out.sort();
    out
}

fn everyone() -> Filter<'static> {
    Filter {
        include_stewards: true,
        ..Filter::default()
    }
}

fn token(name: &str, tool: &str, byte: u8) -> TokenEntry {
    TokenEntry {
        name: name.into(),
        machine: "host-a".into(),
        tool: tool.into(),
        hash: [byte; 32],
    }
}

fn tokens(r: &dyn RegistryStore) -> Vec<StoredToken> {
    let mut out = r.stored_tokens().unwrap();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

impl Backend {
    /// A new, empty backend of the same kind.
    pub(super) fn fresh(&self) -> Backend {
        match self {
            Backend::Sqlite(_) => Backend::sqlite(),
            Backend::Fake(_) => Backend::fake(),
            Backend::Postgres(_) => Backend::new_postgres().expect("the server of this test"),
        }
    }

    pub(super) fn registry(&self) -> &dyn RegistryStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }

    /// Runs `check` on this backend, then on a fresh one inside `atomic`.
    fn each_way(&self, check: impl Fn(&dyn RegistryStore)) {
        check(self.registry());
        self.fresh()
            .atomic(|tx| {
                check(&*tx);
                Ok(())
            })
            .unwrap();
    }
}

contract_tests! {
    a_new_session_is_stored_as_given => |s| {
        s.each_way(|r| {
            let new = NewSession {
                roles: vec!["audio".into(), "kernel".into()],
                project: "p".into(),
                issue: Some("#4".into()),
                branch: Some("main".into()),
                worktree: Some("/w".into()),
                session_id: Some("s-1".into()),
                transcript: Some("/t".into()),
                name: Some("Sound".into()),
                name_by_hand: false,
                roles_by_hand: false,
                project_by_hand: false,
                ephemeral: false,
            };
            r.insert_session("audio-1", &agent("claude"), &new, false, T0).unwrap();
            let got = get(r, "audio-1");
            assert_eq!(
                got,
                Session {
                    handle: "audio-1".into(),
                    machine: "host-a".into(),
                    tool: "claude".into(),
                    roles: vec!["audio".into(), "kernel".into()],
                    project: "p".into(),
                    issue: Some("#4".into()),
                    branch: Some("main".into()),
                    worktree: Some("/w".into()),
                    session_id: Some("s-1".into()),
                    transcript: Some("/t".into()),
                    name: Some("Sound".into()),
                    registered_at: T0,
                    last_seen: T0,
                    left_at: None,
                    process_gone_at: None,
                    steward: false,
                    activity: None,
                    ephemeral: false,
                    alive_at: None,
                }
            );
            assert!(r.session("other").unwrap().is_none());
        });
    }

    an_ephemeral_session_leaves_the_live_list_after_its_ttl_and_a_plain_register_clears_it => |s| {
        s.each_way(|r| {
            let a = agent("claude");
            let run = NewSession { ephemeral: true, ..new("dev", "p") };
            r.insert_session("dev-1", &a, &run, false, T0).unwrap();
            r.insert_session("dev-2", &a, &new("dev", "p"), false, T0).unwrap();
            assert!(get(r, "dev-1").ephemeral);
            let ttl = DEFAULT_EPHEMERAL_TTL_SECS;
            assert_eq!(handles(r.live_sessions(Filter::default(), T0 + ttl - 1).unwrap()), ["dev-1", "dev-2"]);
            assert_eq!(handles(r.live_sessions(Filter::default(), T0 + ttl).unwrap()), ["dev-2"]);
            // Registered again without the flag, it is a session like any other.
            r.update_registered("dev-1", &new("dev", "p"), false, T0).unwrap();
            assert!(!get(r, "dev-1").ephemeral);
            assert_eq!(handles(r.live_sessions(Filter::default(), T0 + ttl).unwrap()), ["dev-1", "dev-2"]);
        });
    }

    live_sessions_follow_the_filter => |s| {
        s.each_way(|r| {
            let a = agent("claude");
            r.insert_session("audio-1", &a, &new("audio", "p"), false, T0).unwrap();
            r.insert_session("kernel-1", &a, &NewSession { branch: Some("b".into()), ..new("kernel", "q") }, false, T0).unwrap();
            r.insert_session("left-1", &a, &new("audio", "p"), false, T0).unwrap();
            r.end_session("left-1", T0).unwrap();
            r.insert_session("old-1", &a, &new("audio", "p"), false, T0 - DAY).unwrap();
            r.insert_session("steward-1", &agent("bot"), &new("steward", "p"), true, T0 - 2 * DAY).unwrap();

            assert_eq!(handles(r.live_sessions(Filter::default(), T0).unwrap()), ["audio-1", "kernel-1"]);
            assert_eq!(handles(r.live_sessions(everyone(), T0).unwrap()), ["audio-1", "kernel-1", "steward-1"]);
            let project = Filter { project: Some("p"), ..everyone() };
            assert_eq!(handles(r.live_sessions(project, T0).unwrap()), ["audio-1", "steward-1"]);
            let role = Filter { role: Some("kernel"), ..Filter::default() };
            assert_eq!(handles(r.live_sessions(role, T0).unwrap()), ["kernel-1"]);
            let branch = Filter { branch: Some("b"), ..Filter::default() };
            assert_eq!(handles(r.live_sessions(branch, T0).unwrap()), ["kernel-1"]);
        });
    }

    branch_sessions_are_those_of_the_branch_of_any_state => |s| {
        s.each_way(|r| {
            let a = agent("claude");
            let on = |branch: &str, project: &str| NewSession {
                branch: Some(branch.into()),
                ..new("dev", project)
            };
            r.insert_session("live-1", &a, &on("b", "p"), false, T0).unwrap();
            r.insert_session("left-1", &a, &on("b", "p"), false, T0).unwrap();
            r.end_session("left-1", T0).unwrap();
            r.insert_session("old-1", &a, &on("b", "p"), false, T0 - 3 * DAY).unwrap();
            r.insert_session("other-branch", &a, &on("c", "p"), false, T0).unwrap();
            r.insert_session("other-project", &a, &on("b", "q"), false, T0).unwrap();
            r.insert_session("no-branch", &a, &new("dev", "p"), false, T0).unwrap();
            r.insert_session("steward-1", &agent("bot"), &on("b", "p"), true, T0).unwrap();

            let found = r.branch_sessions("p", "b", T0 - 2 * DAY).unwrap();
            assert_eq!(handles(found), ["left-1", "live-1"]);
            let all = r.branch_sessions("p", "b", T0 - 4 * DAY).unwrap();
            assert_eq!(handles(all), ["left-1", "live-1", "old-1"]);
            assert!(r.branch_sessions("p", "nope", T0 - 4 * DAY).unwrap().is_empty());
        });
    }

    purge_sessions_deletes_old_records => |s| {
        s.each_way(|r| {
            let a = agent("claude");
            let old = T0 - 10 * DAY;
            r.insert_session("left-old", &a, &new("audio", "p"), false, old).unwrap();
            r.end_session("left-old", old).unwrap();
            r.insert_session("silent-old", &a, &new("audio", "p"), false, old).unwrap();
            r.insert_session("steward-old", &agent("bot"), &new("steward", "p"), true, old).unwrap();
            r.insert_session("left-new", &a, &new("audio", "p"), false, T0).unwrap();
            r.end_session("left-new", T0).unwrap();
            r.purge_sessions(T0 - 7 * DAY, T0 - DAY).unwrap();
            for gone in ["left-old", "silent-old"] {
                assert!(r.session(gone).unwrap().is_none(), "{gone}");
            }
            for kept in ["steward-old", "left-new"] {
                assert!(r.session(kept).unwrap().is_some(), "{kept}");
            }
        });
    }

    find_registered_finds_a_live_session_of_the_agent => |s| {
        s.each_way(|r| {
            let a = agent("claude");
            r.insert_session("audio-1", &a, &with_id("audio", "s-1"), false, T0).unwrap();
            r.insert_session("left-1", &a, &with_id("audio", "s-2"), false, T0).unwrap();
            r.end_session("left-1", T0).unwrap();
            r.insert_session("old-1", &a, &with_id("audio", "s-3"), false, T0 - DAY).unwrap();
            r.insert_session("steward-1", &a, &with_id("steward", "s-4"), true, T0 - DAY).unwrap();
            let manual = NewSession { name: Some("worker".into()), ..new("audio", "p") };
            r.insert_session("manual-1", &a, &manual, false, T0).unwrap();
            r.insert_session("manual-left-old", &a, &manual, false, T0 + 5).unwrap();
            r.end_session("manual-left-old", T0 + 6).unwrap();
            r.insert_session("manual-left-new", &a, &manual, false, T0 + 10).unwrap();
            r.end_session("manual-left-new", T0 + 11).unwrap();
            let find = |id: &str| r.find_registered(&a, &with_id("audio", id), T0 - DAY).unwrap();
            assert_eq!(find("s-1").as_deref(), Some("audio-1"));
            assert_eq!(find("s-2").as_deref(), Some("left-1"), "recently left");
            assert_eq!(find("s-3"), None, "silent");
            assert_eq!(find("s-4").as_deref(), Some("steward-1"), "a steward whenever");
            assert_eq!(r.find_registered(&agent("codex"), &with_id("audio", "s-1"), T0 - DAY).unwrap(), None);
            assert_eq!(r.find_registered(&a, &manual, T0 - DAY).unwrap().as_deref(), Some("manual-1"));
            r.end_session("manual-1", T0 + 12).unwrap();
            assert_eq!(
                r.find_registered(&a, &manual, T0 - DAY).unwrap().as_deref(),
                Some("manual-left-new"),
                "newest recently ended row wins after no live match"
            );
            let tie = NewSession { name: Some("same-time".into()), ..new("audio", "p") };
            r.insert_session("tie-z", &a, &tie, false, T0 + 20).unwrap();
            r.insert_session("tie-a", &a, &tie, false, T0 + 20).unwrap();
            assert_eq!(
                r.find_registered(&a, &tie, T0 - DAY).unwrap().as_deref(),
                Some("tie-a"),
                "handle breaks equal-time ties"
            );
            let different_name = NewSession { name: Some("other".into()), ..manual };
            assert_eq!(r.find_registered(&a, &different_name, T0 - DAY).unwrap(), None);
            assert_eq!(r.find_registered(&a, &NewSession::default(), T0 - DAY).unwrap(), None);
        });
    }

    update_registered_replaces_the_fields => |s| {
        s.each_way(|r| {
            let a = agent("claude");
            let first = NewSession {
                name: Some("By hand".into()),
                name_by_hand: true,
                issue: Some("#1".into()),
                ..with_id("audio", "s-1")
            };
            r.insert_session("audio-1", &a, &first, false, T0).unwrap();
            r.end_session("audio-1", T0 + 1).unwrap();
            let again = NewSession {
                roles: vec!["kernel".into()],
                project: "q".into(),
                branch: Some("b".into()),
                name: Some("Title".into()),
                ..NewSession::default()
            };
            r.update_registered("audio-1", &again, true, T0 + 5).unwrap();
            let got = get(r, "audio-1");
            assert_eq!(got.left_at, None, "registration revives the row");
            assert_eq!(got.roles, ["kernel"]);
            assert_eq!(got.project, "q");
            assert_eq!((got.issue, got.branch.as_deref()), (None, Some("b")));
            assert_eq!(got.session_id.as_deref(), Some("s-1"), "kept");
            assert_eq!((got.last_seen, got.registered_at, got.steward), (T0 + 5, T0, true));
            assert_eq!(got.name.as_deref(), Some("By hand"), "a name given by hand stays");
            let by_hand = NewSession { name: Some("New".into()), name_by_hand: true, ..again.clone() };
            r.update_registered("audio-1", &by_hand, false, T0 + 6).unwrap();
            assert_eq!(get(r, "audio-1").name.as_deref(), Some("New"));
            r.update_registered("audio-1", &NewSession { name: None, ..again }, false, T0 + 7).unwrap();
            assert_eq!(get(r, "audio-1").name.as_deref(), Some("New"), "no name keeps the old one");
        });
    }

    hand_set_roles_and_project_stay_until_explicitly_replaced => |s| {
        s.each_way(|r| {
            let a = agent("claude");
            let hand = NewSession {
                roles: vec!["owner-role".into()],
                project: "owner-project".into(),
                roles_by_hand: true,
                project_by_hand: true,
                ..NewSession::default()
            };
            r.insert_session("audio-1", &a, &hand, false, T0).unwrap();

            let hook = NewSession {
                roles: vec!["hook-role".into()],
                project: "hook-project".into(),
                ..NewSession::default()
            };
            r.update_registered("audio-1", &hook, false, T0 + 1).unwrap();
            let got = get(r, "audio-1");
            assert_eq!(got.roles, ["owner-role"]);
            assert_eq!(got.project, "owner-project");

            let replacement = NewSession {
                roles: vec!["new-owner-role".into()],
                project: "new-owner-project".into(),
                roles_by_hand: true,
                project_by_hand: true,
                ..NewSession::default()
            };
            r.update_registered("audio-1", &replacement, false, T0 + 2).unwrap();
            let got = get(r, "audio-1");
            assert_eq!(got.roles, ["new-owner-role"]);
            assert_eq!(got.project, "new-owner-project");

            r.update_registered("audio-1", &hook, false, T0 + 3).unwrap();
            let got = get(r, "audio-1");
            assert_eq!(got.roles, ["new-owner-role"]);
            assert_eq!(got.project, "new-owner-project");
        });
    }

    end_other_stewards_keeps_one_per_bot => |s| {
        s.each_way(|r| {
            let bot = agent("bot");
            for h in ["steward-1", "steward-2", "steward-3"] {
                r.insert_session(h, &bot, &new("steward", "p"), true, T0).unwrap();
            }
            r.insert_session("audio-1", &bot, &new("audio", "p"), false, T0).unwrap();
            r.insert_session("steward-9", &agent("other"), &new("steward", "p"), true, T0).unwrap();
            r.end_other_stewards(&bot, "steward-3", T0 + 1).unwrap();
            for h in ["steward-1", "steward-2"] {
                assert_eq!(get(r, h).left_at, Some(T0 + 1), "{h}");
            }
            for h in ["steward-3", "audio-1", "steward-9"] {
                assert_eq!(get(r, h).left_at, None, "{h}");
            }
        });
    }

    live_steward_tools_and_ending_them_by_tool => |s| {
        s.each_way(|r| {
            r.insert_session("steward-1", &agent("bot"), &new("steward", "p"), true, T0).unwrap();
            r.insert_session("steward-2", &agent("bot"), &new("steward", "p"), true, T0).unwrap();
            r.insert_session("steward-3", &agent("other"), &new("steward", "p"), true, T0).unwrap();
            r.insert_session("steward-4", &agent("gone"), &new("steward", "p"), true, T0).unwrap();
            r.end_session("steward-4", T0).unwrap();
            r.insert_session("audio-1", &agent("bot"), &new("audio", "p"), false, T0).unwrap();
            let mut tools = r.live_steward_tools().unwrap();
            tools.sort();
            assert_eq!(tools, ["bot", "other"]);
            r.end_stewards_of_tool("bot", T0 + 1).unwrap();
            assert_eq!(r.live_steward_tools().unwrap(), ["other"]);
            assert_eq!(get(r, "steward-2").left_at, Some(T0 + 1));
            assert_eq!(get(r, "audio-1").left_at, None, "not a steward");
        });
    }

    rename_unless_by_hand_respects_a_hand_given_name => |s| {
        s.each_way(|r| {
            let a = agent("claude");
            r.insert_session("audio-1", &a, &new("audio", "p"), false, T0).unwrap();
            let by_hand = NewSession { name: Some("Mine".into()), name_by_hand: true, ..new("audio", "p") };
            r.insert_session("audio-2", &a, &by_hand, false, T0).unwrap();
            let flag_only = NewSession { name_by_hand: true, ..new("audio", "p") };
            r.insert_session("audio-3", &a, &flag_only, false, T0).unwrap();
            for h in ["audio-1", "audio-2", "audio-3"] {
                r.rename_unless_by_hand(h, "Title").unwrap();
            }
            assert_eq!(get(r, "audio-1").name.as_deref(), Some("Title"));
            assert_eq!(get(r, "audio-2").name.as_deref(), Some("Mine"));
            assert_eq!(get(r, "audio-3").name.as_deref(), Some("Title"), "no name, nothing by hand");
        });
    }

    move_place_says_whether_anything_changed => |s| {
        s.each_way(|r| {
            r.insert_session("audio-1", &agent("claude"), &new("audio", "p"), false, T0).unwrap();
            assert!(r.move_place("audio-1", Some("/w"), None).unwrap());
            assert!(!r.move_place("audio-1", Some("/w"), None).unwrap());
            assert!(!r.move_place("audio-1", None, None).unwrap());
            assert!(r.move_place("audio-1", None, Some("b")).unwrap());
            let got = get(r, "audio-1");
            assert_eq!((got.worktree.as_deref(), got.branch.as_deref()), (Some("/w"), Some("b")));
            assert!(!r.move_place("nobody", Some("/w"), None).unwrap());
        });
    }

    move_project_changes_only_the_project => |s| {
        s.each_way(|r| {
            let a = agent("claude");
            let first = NewSession {
                issue: Some("7".into()),
                branch: Some("main".into()),
                worktree: Some("/w".into()),
                name: Some("Mine".into()),
                name_by_hand: true,
                ..new("audio", "parent")
            };
            r.insert_session("audio-1", &a, &first, true, T0).unwrap();
            let before = get(r, "audio-1");
            assert!(r.move_project("audio-1", "repo").unwrap());
            assert!(!r.move_project("audio-1", "repo").unwrap(), "already there");
            let after = get(r, "audio-1");
            assert_eq!(after.project, "repo");
            assert_eq!(Session { project: "parent".into(), ..after }, before);
            let found = r.live_sessions(Filter { project: Some("repo"), ..everyone() }, T0).unwrap();
            assert_eq!(handles(found), ["audio-1"]);
            let gone = r.live_sessions(Filter { project: Some("parent"), ..everyone() }, T0).unwrap();
            assert!(gone.is_empty());
            assert!(!r.move_project("nobody", "repo").unwrap());
        });
    }

    touch_and_end_session => |s| {
        s.each_way(|r| {
            r.insert_session("audio-1", &agent("claude"), &new("audio", "p"), false, T0).unwrap();
            r.touch("audio-1", T0 + 9).unwrap();
            assert_eq!(get(r, "audio-1").last_seen, T0 + 9);
            r.end_session("audio-1", T0 + 10).unwrap();
            r.end_session("audio-1", T0 + 20).unwrap();
            assert_eq!(get(r, "audio-1").left_at, Some(T0 + 10), "the first end stays");
        });
    }

    replace_token_adds_rotates_and_frees_the_hash => |s| {
        s.each_way(|r| {
            r.replace_token(&token("a.claude", "claude", 1), T0).unwrap();
            r.replace_token(&token("b.codex", "codex", 2), T0).unwrap();
            r.touch_token("a.claude", T0 + 1, T0).unwrap();
            r.replace_token(&token("a.claude", "claude", 3), T0 + 2).unwrap();
            let stored = tokens(r);
            assert_eq!(stored.len(), 2);
            assert_eq!(
                stored[0],
                StoredToken {
                    name: "a.claude".into(),
                    machine: "host-a".into(),
                    tool: "claude".into(),
                    hash: vec![3; 32],
                    last_used_at: Some(T0 + 1),
                },
                "rotated, the last use kept"
            );
            r.replace_token(&token("c.claude", "claude", 2), T0 + 3).unwrap();
            let names: Vec<_> = tokens(r).into_iter().map(|t| t.name).collect();
            assert_eq!(names, ["a.claude", "c.claude"], "the old holder of the hash is gone");
        });
    }

    remove_token_ends_the_stewards_of_its_tool => |s| {
        s.each_way(|r| {
            r.replace_token(&token("a.bot", "bot", 1), T0).unwrap();
            r.replace_token(&token("a.other", "other", 2), T0).unwrap();
            r.insert_session("steward-1", &agent("bot"), &new("steward", "p"), true, T0).unwrap();
            r.insert_session("audio-1", &agent("bot"), &new("audio", "p"), false, T0).unwrap();
            r.insert_session("steward-2", &agent("other"), &new("steward", "p"), true, T0).unwrap();
            r.remove_token("a.bot", T0 + 1).unwrap();
            r.remove_token("nobody", T0 + 1).unwrap();
            let names: Vec<_> = tokens(r).into_iter().map(|t| t.name).collect();
            assert_eq!(names, ["a.other"]);
            assert_eq!(get(r, "steward-1").left_at, Some(T0 + 1));
            assert_eq!(get(r, "audio-1").left_at, None);
            assert_eq!(get(r, "steward-2").left_at, None);
        });
    }

    token_owner_finds_the_hash => |s| {
        s.each_way(|r| {
            r.replace_token(&token("a.claude", "claude", 1), T0).unwrap();
            assert_eq!(
                r.token_owner(&[1; 32]).unwrap(),
                Some(("a.claude".to_string(), agent("claude")))
            );
            assert_eq!(r.token_owner(&[2; 32]).unwrap(), None);
        });
    }

    touch_token_writes_only_when_the_last_use_is_old => |s| {
        s.each_way(|r| {
            r.replace_token(&token("a.claude", "claude", 1), T0).unwrap();
            let last = || tokens(r)[0].last_used_at;
            r.touch_token("a.claude", T0, T0 - 60).unwrap();
            assert_eq!(last(), Some(T0));
            r.touch_token("a.claude", T0 + 30, T0 - 30).unwrap();
            assert_eq!(last(), Some(T0), "recent: not written");
            r.touch_token("a.claude", T0 + 60, T0).unwrap();
            assert_eq!(last(), Some(T0 + 60));
        });
    }

    live_sessions_leave_out_one_silent_without_a_process => |s| {
        // Written by the wake area, which knows what the host daemons report.
        s.both_ways(|_| {}, |r, w| {
            let a = agent("claude");
            r.insert_session("audio-1", &a, &new("audio", "p"), false, T0).unwrap();
            r.insert_session("audio-2", &a, &new("audio", "p"), false, T0).unwrap();
            r.insert_session("steward-1", &agent("bot"), &new("steward", "p"), true, T0).unwrap();
            let later = T0 + PROCESS_GONE_AFTER_SECS;
            assert_eq!(handles(r.live_sessions(everyone(), later).unwrap()), ["audio-1", "audio-2", "steward-1"]);
            for handle in ["audio-1", "steward-1"] {
                w.set_process_gone(handle, Some(T0 + 1)).unwrap();
            }
            assert_eq!(handles(r.live_sessions(everyone(), later - 1).unwrap()), ["audio-1", "audio-2", "steward-1"], "a signal is recent");
            assert_eq!(handles(r.live_sessions(everyone(), later).unwrap()), ["audio-2", "steward-1"], "a steward whenever");
            r.touch("audio-1", later).unwrap();
            assert_eq!(handles(r.live_sessions(everyone(), later).unwrap()), ["audio-1", "audio-2", "steward-1"], "a signal clears it");
        });
    }

    a_failed_atomic_keeps_no_registry_change => |s| {
        let a = agent("claude");
        let err = s.atomic::<()>(|tx| {
            tx.insert_session("audio-1", &a, &new("audio", "p"), false, T0)?;
            tx.replace_token(&token("a.claude", "claude", 1), T0)?;
            Err(StoreError::NoSuchProject)
        });
        assert!(err.is_err());
        assert!(s.registry().session("audio-1").unwrap().is_none());
        assert!(s.registry().stored_tokens().unwrap().is_empty());
    }
}

/// ADR 0004: every trait method has a contract test. The list of methods must match the
/// trait, and each must be called in this file.
#[test]
fn every_registry_store_method_has_a_contract_test() {
    let source = include_str!("../registry.rs");
    let start = source.find("pub trait RegistryStore").unwrap();
    let body = &source[start..start + source[start..].find("\n}").unwrap()];
    let declared: Vec<&str> = body
        .lines()
        .filter_map(|l| l.trim().strip_prefix("fn "))
        .map(|l| &l[..l.find(['(', '<']).unwrap()])
        .collect();
    assert_eq!(
        declared, METHODS,
        "METHODS lists the trait's methods in order"
    );
    let tests = include_str!("registry.rs");
    let tests = &tests[tests.find("contract_tests! {").unwrap()..];
    let untested: Vec<&&str> = METHODS
        .iter()
        .filter(|m| !tests.contains(&format!(".{m}(")))
        .collect();
    assert!(untested.is_empty(), "no contract test calls {untested:?}");
}
