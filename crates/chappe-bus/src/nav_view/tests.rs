use super::*;

const NOW: i64 = 10_000_000;
const WEEK: i64 = 7 * 86_400;

#[test]
fn a_project_is_active_with_a_live_session_something_unread_a_recent_message_or_when_open() {
    let quiet = ProjectFacts::default();
    let cases: &[(&str, ProjectFacts, ProjectClass)] = &[
        ("nothing at all", quiet, ProjectClass::Quiet),
        (
            "a live session",
            ProjectFacts {
                live_sessions: 1,
                ..quiet
            },
            ProjectClass::Active,
        ),
        (
            "an unread message",
            ProjectFacts { unread: 2, ..quiet },
            ProjectClass::Active,
        ),
        (
            "the open project",
            ProjectFacts {
                is_current: true,
                ..quiet
            },
            ProjectClass::Active,
        ),
        (
            "a message a second inside the window",
            ProjectFacts {
                last_message_at: Some(NOW - WEEK + 1),
                ..quiet
            },
            ProjectClass::Active,
        ),
        (
            "a message exactly the window old",
            ProjectFacts {
                last_message_at: Some(NOW - WEEK),
                ..quiet
            },
            ProjectClass::Quiet,
        ),
        (
            "an old message",
            ProjectFacts {
                last_message_at: Some(NOW - 30 * 86_400),
                ..quiet
            },
            ProjectClass::Quiet,
        ),
        (
            "an old message, but open",
            ProjectFacts {
                last_message_at: Some(NOW - 30 * 86_400),
                is_current: true,
                ..quiet
            },
            ProjectClass::Active,
        ),
    ];
    for (name, facts, want) in cases {
        assert_eq!(project_class(*facts, NOW, WEEK), *want, "{name}");
    }
}

#[test]
fn a_window_of_zero_or_less_is_the_default_week() {
    let facts = ProjectFacts {
        last_message_at: Some(NOW - 86_400),
        ..ProjectFacts::default()
    };
    for window in [0, -5] {
        assert_eq!(project_class(facts, NOW, window), ProjectClass::Active);
        assert_eq!(
            session_visibility(NOW - 86_400, NOW, window),
            SessionView::Shown
        );
    }
    assert_eq!(project_class(facts, NOW, 3600), ProjectClass::Quiet);
}

#[test]
fn a_topic_is_listed_when_it_has_messages_or_is_open() {
    for (messages, open, want) in [
        (0, false, false),
        (0, true, true),
        (1, false, true),
        (5, true, true),
    ] {
        assert_eq!(topic_visible(messages, open), want, "{messages} {open}");
    }
}

#[test]
fn a_session_without_a_signal_for_the_window_is_folded() {
    for (age, want) in [
        (0, SessionView::Shown),
        (600, SessionView::Shown),
        (WEEK - 1, SessionView::Shown),
        (WEEK, SessionView::Folded),
        (WEEK * 4, SessionView::Folded),
    ] {
        assert_eq!(session_visibility(NOW - age, NOW, WEEK), want, "{age}");
    }
}

fn topic(name: &str, messages: i64, last_at: Option<i64>, unread: i64) -> TopicInfo {
    TopicInfo {
        name: name.into(),
        about: None,
        messages,
        last_at,
        unread,
    }
}

fn project(name: &str, live_sessions: i64, topics: Vec<TopicInfo>) -> ProjectNav {
    ProjectNav {
        name: name.into(),
        topics,
        live_sessions,
    }
}

fn nav(projects: Vec<ProjectNav>) -> Nav {
    Nav {
        projects,
        unseen: 0,
        now: NOW,
        quiet_after_secs: WEEK,
    }
}

fn names<'a>(projects: &[ProjectView<'a>]) -> Vec<&'a str> {
    projects.iter().map(|p| p.project.name.as_str()).collect()
}

#[test]
fn active_projects_keep_the_store_order_and_quiet_ones_are_sorted_by_name() {
    let empty = || vec![topic("general", 0, None, 0), topic("events", 0, None, 0)];
    let n = nav(vec![
        project("all", 0, empty()),
        project("zeta", 1, empty()),
        project("beta", 0, empty()),
        project("alpha", 0, vec![topic("general", 4, Some(NOW - 60), 0)]),
        project(
            "gamma",
            0,
            vec![topic("general", 4, Some(NOW - 2 * WEEK), 0)],
        ),
    ]);
    let view = nav_view(&n, None);
    assert_eq!(names(&view.active), ["zeta", "alpha"]);
    assert_eq!(names(&view.quiet), ["all", "beta", "gamma"]);
}

#[test]
fn empty_topics_are_left_out_unless_open_and_unread_adds_up() {
    let n = nav(vec![
        project(
            "demo",
            0,
            vec![
                topic("general", 0, None, 0),
                topic("events", 0, None, 0),
                topic("audio", 3, Some(NOW - 2 * WEEK), 2),
                topic("video", 0, None, 0),
            ],
        ),
        project("lab", 0, vec![topic("general", 1, Some(NOW - 3 * WEEK), 0)]),
    ]);
    let view = nav_view(&n, Some(("demo", "video")));
    assert_eq!(names(&view.active), ["demo"]);
    let demo = &view.active[0];
    let shown: Vec<&str> = demo.topics.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(shown, ["audio", "video"], "general and events are empty");
    assert_eq!(demo.unread, 2);
    assert_eq!(view.quiet_unread(), 0);

    // A topic of the same name in another project is not the open one.
    let view = nav_view(&n, Some(("lab", "audio")));
    assert!(view.quiet.is_empty());
    assert_eq!(view.active.len(), 2);
}

#[test]
fn an_unread_message_lifts_a_project_out_of_the_quiet_group() {
    let n = nav(vec![
        project("a", 0, vec![topic("general", 1, Some(NOW - 2 * WEEK), 0)]),
        project("b", 0, vec![topic("general", 1, Some(NOW - 2 * WEEK), 0)]),
    ]);
    assert_eq!(nav_view(&n, None).quiet.len(), 2);
    let mut n = n;
    n.projects[1].topics[0].unread = 4;
    let view = nav_view(&n, None);
    assert_eq!(names(&view.active), ["b"], "unread makes it active");
    assert_eq!(view.quiet_unread(), 0);
}
