use super::*;
use crate::chat::ProjectNav;
use crate::message::Kind;

const WEEK: i64 = 7 * 86_400;

fn msg(id: i64, sender: &str, text: &str, at: i64) -> Message {
    Message {
        id,
        project: "demo".into(),
        topic: "general".into(),
        sender: sender.into(),
        sender_name: None,
        kind: Kind::Announce,
        text: text.into(),
        created_at: at,
        target: None,
        ask: None,
        answers: None,
        reply_to: None,
        to_handle: None,
        route: None,
        meant_for: None,
    }
}

fn topic(name: &str, messages: i64) -> TopicInfo {
    TopicInfo {
        name: name.into(),
        about: None,
        messages,
        last_at: None,
        unread: 0,
    }
}

fn nav() -> Nav {
    Nav::from(vec![
        ProjectNav {
            name: "all".into(),
            topics: vec![topic("general", 0)],
            live_sessions: 0,
        },
        ProjectNav {
            name: "demo".into(),
            topics: vec![
                topic("general", 3),
                TopicInfo {
                    about: Some("driver".into()),
                    ..topic("audio", 0)
                },
            ],
            live_sessions: 0,
        },
    ])
}

fn session(handle: &str, project: &str, last_seen: i64) -> Session {
    Session {
        handle: handle.into(),
        machine: "host-a".into(),
        tool: "claude".into(),
        roles: vec!["audio".into(), "desktop".into()],
        project: project.into(),
        issue: Some("#471 svcd".into()),
        branch: None,
        worktree: Some("/home/x".into()),
        session_id: Some("secret-ish-id".into()),
        transcript: Some("/home/x/t.jsonl".into()),
        name: None,
        registered_at: last_seen,
        last_seen,
        left_at: None,
        process_gone_at: None,
        steward: false,
        activity: None,
        ephemeral: false,
        alive_at: None,
    }
}

#[test]
fn escapes_the_five_characters() {
    assert_eq!(
        escape(r#"<a href="x" onclick='y'>&"#),
        "&lt;a href=&quot;x&quot; onclick=&#39;y&#39;&gt;&amp;"
    );
    assert_eq!(escape("plain tëxt"), "plain tëxt");
}

#[test]
fn path_segments_are_percent_encoded() {
    assert_eq!(path_escape("audio-driver"), "audio-driver");
    assert_eq!(path_escape("zvük"), "zv%C3%BCk");
    assert_eq!(path_escape("a/b?c#d e"), "a%2Fb%3Fc%23d%20e");
}

#[test]
fn markup_in_text_is_inert() {
    let out = linkify("<script>alert(1)</script><img src=x onerror=alert(1)>");
    assert!(!out.contains('<'));
    assert!(out.contains("&lt;script&gt;"));
}

#[test]
fn links_become_anchors() {
    let out = linkify("see https://forge.example.com/acme/core/issues/537.");
    assert_eq!(
        out,
        r#"see <a href="https://forge.example.com/acme/core/issues/537" rel="noopener noreferrer nofollow" target="_blank">https://forge.example.com/acme/core/issues/537</a>."#
    );
}

#[test]
fn link_with_quotes_cannot_break_out_of_the_attribute() {
    let out = linkify(r#"https://x.test/"onmouseover="alert(1)"#);
    assert!(!out.contains(r#"href="https://x.test/"onmouseover"#));
    assert!(out.contains("&quot;onmouseover=&quot;alert(1"));
    assert_eq!(out.matches("<a ").count(), 1);
}

#[test]
fn only_http_and_https_are_linked() {
    for text in [
        "javascript:alert(1)",
        "data:text/html,x",
        "ftp://x.test/",
        "//x.test",
    ] {
        assert!(!linkify(text).contains("<a "), "{text}");
    }
    assert!(
        linkify("HTTPS://x.test").find("<a ").is_none(),
        "scheme match is exact"
    );
}

#[test]
fn bare_scheme_and_several_links() {
    assert_eq!(linkify("https:// is not a link"), "https:// is not a link");
    let out = linkify("http://a.test and (https://b.test/x)");
    assert_eq!(out.matches("<a ").count(), 2);
    assert!(out.ends_with("</a>)"));
}

#[test]
fn ago_labels() {
    assert_eq!(format_ago(-5), "just now");
    assert_eq!(format_ago(59), "just now");
    assert_eq!(format_ago(60), "1 min ago");
    assert_eq!(format_ago(3599), "59 min ago");
    assert_eq!(format_ago(7200), "2 h ago");
}

#[test]
fn the_sidebar_lists_projects_with_general_and_marks_the_open_topic() {
    let out = nav_fragment(&nav(), Some(("demo", "audio")));
    assert_eq!(out.matches(r#"<details class="proj""#).count(), 2);
    assert_eq!(
        out.matches("# general").count(),
        0,
        "the hash is its own element"
    );
    assert_eq!(out.matches(r#"href="/p/all/general""#).count(), 1);
    assert_eq!(out.matches(r#"href="/p/demo/general""#).count(), 1);
    assert!(out.contains(r#"href="/p/demo/audio" class="topic current" title="driver""#));
    assert_eq!(out.matches("current").count(), 1);
    assert!(out.contains(r#"<span class="count">3</span>"#));
    assert_eq!(out.matches(r#"action="/p/demo/topics""#).count(), 1);
}

#[test]
fn the_sidebar_escapes_names_and_encodes_links() {
    let hostile = Nav::from(vec![ProjectNav {
        name: "a".into(),
        topics: vec![TopicInfo {
            about: Some(r#""><script>"#.into()),
            ..topic("zvük", 0)
        }],
        live_sessions: 0,
    }]);
    // An empty topic is listed only when it is open.
    let out = nav_fragment(&hostile, Some(("a", "zvük")));
    assert!(!out.contains("<script>"));
    assert!(out.contains(r#"href="/p/a/zv%C3%BCk""#));
}

#[test]
fn an_empty_topic_invites_the_first_message() {
    assert!(messages_fragment(&[], 0).contains("Nothing here yet"));
}

#[test]
fn the_feed_has_day_dividers_and_groups_close_messages_of_one_sender() {
    let day = 1_794_441_600; // 2026-11-12 00:00 UTC
    let out = messages_fragment(
        &[
            msg(1, "owner", "a", day + 100),
            msg(2, "owner", "b", day + 200),
            msg(3, "audio-1a2b", "c", day + 260),
            msg(4, "audio-1a2b", "d", day + 3000),
            msg(5, "audio-1a2b", "e", day + 86_400 + 5),
        ],
        0,
    );
    assert_eq!(out.matches(r#"class="day""#).count(), 2);
    assert!(out.contains(">12 November 2026<") && out.contains(">13 November 2026<"));
    assert!(
        out.contains(r#"<div class="msg compact" id="m2">"#),
        "same sender within 5 minutes"
    );
    assert!(
        out.contains(r#"<div class="msg" id="m3">"#),
        "another sender"
    );
    assert!(out.contains(r#"<div class="msg" id="m4">"#), "a long pause");
    assert!(
        out.contains(r#"<div class="msg" id="m5">"#),
        "a new day starts a new header"
    );
    assert!(out.contains(r#"<time datetime="2026-11-12T00:01:40Z">00:01</time>"#));
}

#[test]
fn messages_of_other_kinds_or_for_other_receivers_keep_their_own_header() {
    let mut note = msg(1, "browser-1", "a", 100);
    note.kind = Kind::Notice;
    note.target = Some("@audio".into());
    let mut ask = msg(2, "browser-1", "b", 110);
    ask.kind = Kind::Ask;
    ask.target = Some("@audio".into());
    let mut elsewhere = msg(3, "browser-1", "c", 120);
    elsewhere.kind = Kind::Ask;
    elsewhere.target = Some("@kernel".into());
    let mut again = msg(4, "browser-1", "d", 130);
    again.kind = Kind::Ask;
    again.target = Some("@kernel".into());
    let out = messages_fragment(&[note, ask, elsewhere, again], 0);
    assert_eq!(
        out.matches(r#"class="msg compact""#).count(),
        1,
        "only the last one follows its twin"
    );
    assert!(out.contains(r#"<div class="msg compact" id="m4">"#));
}

#[test]
fn an_answer_is_shown_under_its_ask_with_a_quote() {
    let mut ask = msg(57, "dev-5476", "Need: events\nsecond line", 1000);
    ask.kind = Kind::Ask;
    let other = msg(58, "dev-9367", "unrelated", 1100);
    let mut answer = msg(59, "dev-fada", "Yes", 1200);
    answer.kind = Kind::Answer;
    answer.answers = Some(57);
    let out = messages_fragment(&[ask, other, answer], 2000);
    let at = |id: &str| out.find(id).unwrap();
    assert!(at(r#"id="m57""#) < at(r#"id="m59""#), "{out}");
    assert!(at(r#"id="m59""#) < at(r#"id="m58""#), "{out}");
    assert!(
        out.contains(r##"href="#m57">↳ re #57 dev-5476: Need: events</a>"##),
        "{out}"
    );
    assert!(out.contains("msg reply"), "{out}");
}

#[test]
fn an_answer_whose_ask_is_off_the_page_stays_in_place() {
    let mut answer = msg(59, "dev-fada", "Yes", 1200);
    answer.answers = Some(7);
    let out = messages_fragment(&[answer], 2000);
    assert!(
        out.contains(r#"id="m59""#) && out.contains("↳ re #7"),
        "{out}"
    );
}

#[test]
fn messages_show_who_wrote_with_a_stable_avatar() {
    let out = messages_fragment(
        &[msg(1, "owner", "x", 0), msg(2, "audio-1a2b", "y", 1000)],
        0,
    );
    assert!(out.contains("owner") && out.contains(r#"class="avatar av-owner">O<"#));
    assert!(out.contains(r#"class="avatar av"#));
    assert_eq!(avatar_class("audio-1a2b"), avatar_class("audio-1a2b"));
    assert!(avatar_class("kernel-0000").starts_with("av"));
}

#[test]
fn every_message_shows_its_id_as_a_link_to_itself() {
    let a = msg(41, "audio-1a2b", "a", 1000);
    let b = msg(42, "audio-1a2b", "b", 1060);
    let out = messages_fragment(&[a, b], 0);
    let link = |id: i64| {
        format!(
            r##"<a class="mid" href="/p/demo/general#m{id}" title="Link to this message">#{id}</a>"##
        )
    };
    // The first message has a header with its id; the one that follows it has none, so its
    // id is in the margin. Both are links to the message in its own topic.
    assert!(
        out.contains(&format!("</time> {}</div>", link(41))),
        "{out}"
    );
    assert!(
        out.contains(&format!(r#"<div class="gutter">{}</div>"#, link(42))),
        "{out}"
    );
    assert_eq!(
        out.matches("class=\"mid\"").count(),
        4,
        "each message has it twice, the page shows one"
    );
    // The address is escaped like any other.
    let mut odd = msg(7, "x-1", "x", 0);
    odd.project = "a b".into();
    odd.topic = "t/1".into();
    assert!(messages_fragment(&[odd], 0).contains(r##"href="/p/a%20b/t%2F1#m7""##));
}

#[test]
fn the_deadline_of_an_ask_is_shown_in_the_time_zone_of_the_page() {
    use crate::chat::AskInfo;
    // Sent at 06:36 UTC with --by 30m: the text says 07:06 UTC, as agents read it.
    let sent = 1_795_070_160;
    let mut m = msg(
        1,
        "frontend-7069",
        "Need: is it live? Deadline: by 07:06 UTC\nWhy: x\nDeadline: by 07:06 UTC",
        sent,
    );
    m.kind = Kind::Ask;
    m.ask = Some(AskInfo {
        delivery: Some("queued".into()),
        delivered_at: None,
        answered_at: None,
        reply_by: Some(sent + 1800),
    });
    let out = messages_fragment(&[m.clone()], sent);
    // Like the time of the message, the deadline is a <time> the browser localizes.
    assert!(
        out.contains(r#"Deadline: by <time datetime="2026-11-19T07:06:00Z">07:06 UTC</time>"#),
        "{out}"
    );
    // Only the line the service wrote, not the same words inside a field.
    assert!(
        out.contains("Need: is it live? Deadline: by 07:06 UTC\nWhy: x"),
        "{out}"
    );
    assert_eq!(
        out.matches("<time datetime=\"2026-11-19T07:06:00Z\">")
            .count(),
        1
    );
    // The text agents get is unchanged.
    assert!(m.text.ends_with("Deadline: by 07:06 UTC"));
    // A message without a deadline is shown as it was written.
    let plain = msg(2, "a-1", "Deadline: by 07:06 UTC", sent);
    assert!(!messages_fragment(&[plain], sent).contains("<time datetime=\"2026-11-19T07:06"));
}

#[test]
fn an_ask_says_what_became_of_it() {
    use crate::chat::AskInfo;
    let ask = |delivery: Option<&str>, delivered_at, answered_at| {
        let mut m = msg(5, "audio-1a2b", "x", 100);
        m.kind = Kind::Ask;
        m.ask = Some(AskInfo {
            delivery: delivery.map(str::to_string),
            delivered_at,
            answered_at,
            reply_by: Some(2000),
        });
        m
    };
    let page = |m: Message, now| messages_fragment(&[m], now);
    let out = page(ask(Some("queued"), None, None), 1000);
    assert!(
        out.contains(r#"<div class="ask-state s-wait">waiting for delivery</div>"#),
        "{out}"
    );
    let out = page(ask(Some("delivered"), Some(1_794_643_106), None), 1000);
    assert!(
        out.contains(r#"s-sent">delivered at <time datetime="2026-11-14T07:58:26Z">"#),
        "{out}"
    );
    let out = page(
        ask(Some("delivered"), Some(1_794_643_106), Some(1_794_643_400)),
        1000,
    );
    assert!(
        out.contains(r#"s-ok">answered at <time datetime="2026-11-14T08:03:20Z">"#),
        "{out}"
    );
    let out = page(ask(Some("delivered"), Some(1_794_643_106), None), 3000);
    assert!(
        out.contains("s-bad\">delivered, deadline passed with no answer"),
        "{out}"
    );
    let out = page(ask(Some("queued"), None, None), 3000);
    assert!(
        out.contains("s-bad\">not delivered, deadline passed"),
        "{out}"
    );
    let out = page(ask(Some("expired"), None, None), 1000);
    assert!(out.contains("not delivered"), "{out}");
    // An answer after the time still counts as an answer; other messages have no line.
    let out = page(
        ask(Some("delivered"), Some(1_794_643_106), Some(1_794_643_400)),
        99_999_999_999,
    );
    assert!(out.contains("answered"), "{out}");
    assert!(!messages_fragment(&[msg(1, "audio-1a2b", "x", 0)], 0).contains("ask-state"));
}

#[test]
fn only_agent_messages_carry_a_kind_badge() {
    let mut ask = msg(2, "audio-1a2b", "y", 1000);
    ask.kind = Kind::Ask;
    let out = messages_fragment(&[msg(1, "owner", "x", 0), ask], 0);
    assert_eq!(out.matches(r#"class="kind "#).count(), 1);
    assert!(out.contains(r#"<span class="kind k-ask">request</span>"#));
}

#[test]
fn sender_text_and_kind_are_all_escaped() {
    let out = messages_fragment(&[msg(1, "<b>x</b>", "<i>y</i> http://a.test/\"q", 0)], 0);
    for raw in ["<b>", "<i>"] {
        assert!(!out.contains(raw), "{raw} leaked");
    }
    assert!(out.contains("&lt;b&gt;x") && out.contains("&lt;i&gt;y"));
    // The one link of the text; the others are the id of the message.
    assert_eq!(
        out.matches("<a ").count()
            - out.matches(r#"<a class="mid""#).count()
            - out.matches(r#"<a class="thread-link""#).count(),
        1
    );
}

#[test]
fn the_people_panel_shows_state_and_hides_what_it_does_not_need() {
    let out = people_fragment(
        &[
            session("audio-1111", "demo", 990),
            session("kernel-2222", "demo", 100),
        ],
        1000,
        WEEK,
    );
    assert!(out.contains(r#"<li class="active">"#) && out.contains(r#"<li class="idle">"#));
    assert!(out.contains("audio-1111") && out.contains("claude@host-a · audio, desktop"));
    for private in ["secret-ish-id", "t.jsonl", "/home/x"] {
        assert!(!out.contains(private), "{private} is not shown");
    }
    assert!(people_fragment(&[], 0, WEEK).contains("Nobody"));
}

#[test]
fn a_session_is_one_line_with_its_name_agent_and_place_everywhere() {
    let mut named = session("audio-1111", "demo", 990);
    named.name = Some("Graphics & sound".into());
    named.branch = Some("fix/<b>".into());
    let line = r#"<span class="slabel" title="Graphics &amp; sound · claude@host-a · demo/fix/&lt;b&gt; · audio-1111 · active, last signal 10 s ago"><span class="sname">Graphics &amp; sound</span> · <span class="sagent">claude@host-a</span> · <span class="splace">demo/fix/&lt;b&gt;</span> <span class="handle">audio-1111</span></span>"#;
    let people = people_fragment(&[named.clone()], 1000, WEEK);
    assert!(people.contains(line), "{people}");
    let board = board_fragment(&[named.clone()], &[], &HashMap::new(), 1000);
    // The board has columns for the agent and the branch: the name and the handle only.
    assert!(
        board.contains(r#"<span class="sname">Graphics &amp; sound</span> <span class="handle">audio-1111</span>"#),
        "{board}"
    );
    // A message of a registered session: the same line, from the registry, with the handle
    // as a link to the session.
    let feed = messages_fragment_with(&[msg(1, "audio-1111", "x", 0)], &senders(&[named]), 1000);
    let linked = line.replace(
        r#"<span class="handle">audio-1111</span>"#,
        r#"<a class="handle" href="/s/audio-1111">audio-1111</a>"#,
    );
    assert!(
        feed.contains(&format!(r#"<span class="who">{linked}</span>"#)),
        "{feed}"
    );
    assert!(!feed.contains("<b>"));
}

#[test]
fn a_session_without_a_name_gets_a_built_one_never_the_handle_alone() {
    let s = session("dev-1234", "demo", 990);
    let people = people_fragment(std::slice::from_ref(&s), 1000, WEEK);
    assert!(
        people.contains(r#"<span class="sname built">claude on host-a, demo/no branch</span>"#),
        "{people}"
    );
    let feed = messages_fragment_with(&[msg(1, "dev-1234", "x", 0)], &senders(&[s]), 1000);
    assert!(feed.contains("claude on host-a, demo/no branch"), "{feed}");
    assert!(!feed.contains(r#"<span class="who">dev-1234</span>"#));
}

#[test]
fn a_sender_that_is_not_a_registered_session_keeps_its_old_line() {
    let mut m = msg(1, "audio-1111", "x", 0);
    m.sender_name = Some("<i>Audio</i>".into());
    let feed = messages_fragment(&[m], 0);
    assert!(feed.contains(r#"&lt;i&gt;Audio&lt;/i&gt; <span class="handle">audio-1111</span>"#));
    assert!(!feed.contains("<i>"));
    assert!(feed.contains(r#"<div class="avatar "#) && feed.contains(">&lt;</div>"));
    assert!(
        messages_fragment(&[msg(1, "audio-1111", "x", 0)], 0)
            .contains(r#"<span class="who">audio-1111</span>"#)
    );
    // The owner and the forge are never looked up.
    let owner = session("owner", "demo", 0);
    let feed = messages_fragment_with(&[msg(1, "owner", "x", 0)], &senders(&[owner]), 0);
    assert!(feed.contains(r#"<span class="who">owner</span>"#), "{feed}");
}

#[test]
fn a_message_keeps_the_name_it_was_sent_with_when_the_session_has_none() {
    let s = session("dev-1234", "demo", 990);
    let mut m = msg(1, "dev-1234", "x", 0);
    m.sender_name = Some("Old title".into());
    let feed = messages_fragment_with(&[m], &senders(&[s]), 1000);
    assert!(
        feed.contains(r#"<span class="sname">Old title</span>"#),
        "{feed}"
    );
}

#[test]
fn the_leases_in_force_are_a_table_above_the_sessions() {
    let lease = |kind, agent: &str, issue| Lease {
        repo: "acme/demo".into(),
        issue,
        title: "Resource: <laptop>".into(),
        kind,
        agent: agent.into(),
        action: Some("reboot & update".into()),
        until: 1794562140,
    };
    let out = board_fragment(
        &[session("a-1", "demo", 0)],
        &[
            lease(LeaseKind::Exclusive, "claude@devbox", 480),
            lease(LeaseKind::Using, "codex@mac", 481),
        ],
        &HashMap::new(),
        5,
    );
    assert!(out.find("Resource leases").unwrap() < out.find("a-1").unwrap());
    assert!(out.contains(
        r#"<a href="https://forge.example.com/acme/demo/issues/480">Resource: &lt;laptop&gt;</a>"#
    ));
    assert!(out.contains("exclusive") && out.contains("shared"));
    assert!(out.contains("reboot &amp; update") && out.contains("09:29"));
    assert!(!out.contains("<laptop>"));
    // With nobody working, the leases are still there.
    let alone = board_fragment(
        &[],
        &[lease(LeaseKind::Exclusive, "x@y", 1)],
        &HashMap::new(),
        5,
    );
    assert!(alone.contains("Resource leases") && alone.contains("Nobody is working"));
    assert!(!board_fragment(&[], &[], &HashMap::new(), 5).contains("Resource leases"));
}

#[test]
fn the_lines_from_the_forge_look_like_the_service_not_like_an_agent() {
    let mut m = msg(1, "forge", "Lease taken: x", 0);
    m.kind = Kind::Notice;
    let out = messages_fragment(&[m], 0);
    assert!(out.contains(r#"<span class="who">Forge</span>"#), "{out}");
    assert!(out.contains("av-system") && !out.contains(r#"class="kind "#));
}

#[test]
fn the_board_names_the_issue_of_a_session_from_its_claim_in_the_forge() {
    let claim = |branch: &str, merged| Claim {
        repo: "acme/core".into(),
        issue: 618,
        title: "board <itself>".into(),
        agent: None,
        worktree: Some("/w/claims".into()),
        branch: Some(branch.into()),
        merged,
        at: 0,
    };
    let mut by_branch = session("dev-1", "core", 0);
    by_branch.issue = None;
    by_branch.worktree = Some("/elsewhere".into());
    by_branch.branch = Some("claude/claims".into());
    let board = |s: &Session, c: Claim| {
        board_fragment_with(
            std::slice::from_ref(s),
            &[],
            &[c],
            &HashMap::new(),
            &AnswerStats::default(),
            5,
        )
    };
    let out = board(&by_branch, claim("claude/claims", false));
    assert!(
        out.contains(r#"<td><a href="https://forge.example.com/acme/core/issues/618">#618 board &lt;itself&gt;</a></td>"#),
        "{out}"
    );
    assert!(board(&by_branch, claim("claude/claims", true)).contains("</a> · merged</td>"));
    // By the worktree, when the branch says nothing.
    let mut by_tree = by_branch.clone();
    by_tree.branch = Some("main".into());
    by_tree.worktree = Some("/w/claims".into());
    assert!(board(&by_tree, claim("other", false)).contains("#618"));
    // `main` is everybody's branch, and what the session said itself wins.
    let mut on_main = by_branch.clone();
    on_main.branch = Some("main".into());
    assert!(!board(&on_main, claim("main", false)).contains("#618"));
    let mut said = by_branch.clone();
    said.issue = Some("own task".into());
    let out = board(&said, claim("claude/claims", false));
    assert!(out.contains("own task") && !out.contains("#618"));
}

#[test]
fn empty_board_says_so() {
    assert!(board_fragment(&[], &[], &HashMap::new(), 0).contains("Nobody is working"));
}

#[test]
fn board_has_a_table_per_project_linking_to_its_general_topic() {
    let now = 10_000;
    let out = board_fragment(
        &[
            session("audio-1111", "demo", now - 10),
            session("kernel-2222", "demo", now - 700),
            session("ci-3333", "core", now),
        ],
        &[],
        &HashMap::new(),
        now,
    );
    assert_eq!(out.matches("<table>").count(), 2);
    assert!(out.find(">core<").unwrap() < out.find(">demo<").unwrap());
    assert!(out.contains(r#"<h3><a href="/p/demo/general">demo</a></h3>"#));
    assert!(out.contains(r#"<span class="handle">audio-1111</span></span></td><td>audio, desktop</td><td>claude@host-a</td><td>#471 svcd</td><td>—</td><td>active</td><td>just now</td>"#), "{out}");
    assert!(out.contains(r#"<tr class="active"><td><span class="slabel""#));
    assert!(
        out.contains(r#"<tr class="idle"><td><span class="slabel""#) && out.contains("11 min ago")
    );
}

#[test]
fn board_escapes_what_sessions_tell_and_hides_what_it_does_not_need() {
    let mut s = session("<b>x</b>", "<p>", 0);
    s.issue = Some("<img src=x onerror=1>".into());
    s.branch = Some("\"><script>".into());
    let out = board_fragment(&[s], &[], &HashMap::new(), 0);
    for raw in ["<b>", "<p>", "<img", "<script>"] {
        assert!(!out.contains(raw), "{raw} leaked");
    }
    for private in ["secret-ish-id", "t.jsonl", "/home/x"] {
        assert!(!out.contains(private), "{private} is not shown");
    }
}

#[test]
fn a_topic_page_has_the_sidebar_the_feed_the_composer_and_the_people() {
    let t = TopicInfo {
        about: Some("sound driver".into()),
        ..topic("audio", 1)
    };
    let out = topic_page(
        &nav(),
        "demo",
        &t,
        &[msg(1, "owner", "hello", 0)],
        &[session("audio-1", "demo", 0)],
        10,
    );
    assert!(out.contains(r#"<aside id="side""#) && out.contains(r#"<div id="nav">"#));
    assert!(out.contains(r#"<div id="messages" class="feed">"#) && out.contains("hello"));
    assert!(out.contains(r#"<form class="composer" method="post" action="/p/demo/audio/post">"#));
    assert!(out.contains(r#"<aside id="people""#) && out.contains("audio-1"));
    assert!(out.contains(r#"data-project="demo" data-topic="audio""#));
    assert!(out.contains("<h1># audio</h1>") && out.contains("sound driver"));
    assert!(!out.contains(r#"class="board-link current""#));
}

#[test]
fn a_hostile_topic_name_cannot_inject_into_the_page() {
    let t = topic("<script>x</script>", 0);
    let out = topic_page(&nav(), "a\"><script>", &t, &[], &[], 0);
    assert!(!out.contains("<script>x"), "{out}");
    assert!(!out.contains("a\"><script>"));
}

#[test]
fn the_board_shows_the_noise_numbers_of_each_project() {
    let counters = HashMap::from([(
        "demo".to_string(),
        Counters {
            sent: 5,
            asks: 3,
            answered: 2,
            rejected: 1,
            wakes: 2,
            merged: 20,
        },
    )]);
    let out = board_fragment(
        &[session("a-1", "demo", 0), session("b-2", "core", 0)],
        &[],
        &counters,
        5,
    );
    assert!(out.contains(
        "Last 24 hours: messages 5 · requests 3 (answered 2) · rejected 1 · wakes 2 · PRs merged 20 · messages per PR 0.3"
    ));
    assert!(
        out.contains("rejected 0 · wakes 0 · PRs merged 0</p>"),
        "no ratio without a merged pull request"
    );
}

#[test]
fn durations_are_written_for_the_owner() {
    assert_eq!(format_duration(0), "0 s");
    assert_eq!(format_duration(45), "45 s");
    assert_eq!(format_duration(60), "1 min");
    assert_eq!(format_duration(125), "2 min 5 s");
    assert_eq!(format_duration(3600), "1 h");
    assert_eq!(format_duration(4200), "1 h 10 min");
}

#[test]
fn the_board_shows_how_the_questions_of_the_day_were_answered() {
    let stats = AnswerStats {
        asks: 8,
        answered: 6,
        median_secs: Some(95),
        p90_secs: Some(610),
    };
    let out = board_fragment_with(
        &[session("a-1", "demo", 0)],
        &[],
        &[],
        &HashMap::new(),
        &stats,
        5,
    );
    assert!(
        out.contains("Requests in the last 24 hours: 8 · answered 75% (6 of 8) · time to answer: median 1 min 35 s, 90% within 10 min 10 s"),
        "{out}"
    );
    // Nothing asked, nothing answered: said plainly, no division by zero.
    assert!(answers_fragment(&AnswerStats::default()).contains("none"));
    let unanswered = AnswerStats {
        asks: 2,
        ..AnswerStats::default()
    };
    let text = answers_fragment(&unanswered);
    assert!(
        text.contains("answered 0%") && text.contains("no answers yet"),
        "{text}"
    );
    // The numbers are on the board even when nobody works at the moment.
    let empty = board_fragment_with(&[], &[], &[], &HashMap::new(), &stats, 5);
    assert!(empty.contains("answered 75%") && empty.contains("Nobody is working right now"));
}

#[test]
fn a_message_shows_who_it_is_for() {
    let mut to_role = msg(1, "audio-1a2b", "x", 0);
    to_role.target = Some("@browser".into());
    let mut to_all = msg(2, "kernel-1", "y", 1000);
    to_all.target = Some("all".into());
    let mut to_owner = msg(3, "kernel-1", "z", 2000);
    to_owner.target = Some("owner".into());
    let mut hostile = msg(4, "kernel-1", "w", 3000);
    hostile.target = Some("<script>".into());
    let out = messages_fragment(
        &[
            to_role,
            to_all,
            to_owner,
            hostile,
            msg(5, "owner", "v", 4000),
        ],
        0,
    );
    assert!(out.contains(r#"<span class="to">→ @browser</span>"#));
    assert!(out.contains("→ everyone") && out.contains("→ the owner"));
    assert!(!out.contains("<script>") && out.contains("→ &lt;script&gt;"));
    assert_eq!(
        out.matches(r#"class="to""#).count(),
        4,
        "the owner's own message has no target"
    );
}

#[test]
fn the_board_page_marks_itself_current_and_has_no_composer() {
    let out = board_page(
        &nav(),
        &[session("audio-1", "demo", 0)],
        &[],
        &[],
        &HashMap::new(),
        &AnswerStats::default(),
        5,
    );
    assert!(out.contains(r#"class="board-link current""#) && out.contains(" data-board"));
    assert!(!out.contains("composer") && out.contains("audio-1"));
}

#[test]
fn pages_say_they_are_english() {
    let out = error_page(&nav(), "Error", "x", "/");
    assert!(out.contains(r#"<html lang="en">"#), "{out}");
}

#[test]
fn error_page_escapes_reason() {
    let out = error_page(&nav(), "Error", "<b>", "/p/all/general");
    assert!(!out.contains("<b>") && out.contains("&lt;b&gt;"));
}

#[test]
fn the_board_says_what_a_session_does_and_escapes_it() {
    let mut s = session("dev-1", "demo", 1000);
    s.activity = Some(crate::activity::Activity {
        tool: Some("Bash".into()),
        command: Some("echo <b>x</b>".into()),
        files: vec!["a.rs".into(), "b.rs".into()],
        repo: Some("forge.example/acme/<b>".into()),
        root: None,
        at: 990,
    });
    let out = board_fragment_with(
        &[s.clone()],
        &[],
        &[],
        &HashMap::new(),
        &AnswerStats::default(),
        1000,
    );
    assert!(out.contains("<th>Doing</th>"), "{out}");
    assert!(out.contains("<td>Bash · &lt;b&gt;</td>"), "{out}");
    assert!(!out.contains("<b>") && !out.contains("echo"));
    // An old record is not what the session does now.
    let out = board_fragment_with(
        &[s],
        &[],
        &[],
        &HashMap::new(),
        &AnswerStats::default(),
        5000,
    );
    assert!(!out.contains("Bash:"), "{out}");
}

#[test]
fn the_page_fits_a_phone() {
    let page = topic_page(&nav(), "demo", &topic("audio", 0), &[], &[], 10);
    // The page covers the whole screen, notches included, and does not stop the user from zooming.
    assert!(page.contains(r#"content="width=device-width, initial-scale=1, viewport-fit=cover""#));
    assert!(!page.contains("user-scalable"));
    let css = include_str!("static/app.css");
    let from = css.find("@media (max-width: 800px)").unwrap();
    let narrow = &css[from..from + css[from..].find("\n}").unwrap()];
    // Touch targets of 44 px, a text size that stops iOS from zooming into the composer, and room
    // below the composer for the home bar.
    for rule in [
        "min-height: 44px",
        "font-size: 16px",
        "env(safe-area-inset-bottom)",
    ] {
        assert!(narrow.contains(rule), "{rule}");
    }
}

#[test]
fn the_sidebar_marks_topics_with_unread_messages_and_their_project() {
    let n = Nav::from(vec![ProjectNav {
        name: "demo".into(),
        topics: vec![
            TopicInfo {
                unread: 3,
                ..topic("audio", 5)
            },
            topic("general", 2),
        ],
        live_sessions: 0,
    }]);
    let out = nav_fragment(&n, None);
    assert!(out.contains(r#"class="topic has-unread""#));
    assert!(out.contains(r#"<span class="unread" title="3 unread">3</span>"#));
    // A topic with nothing unread keeps its plain count, and the project shows the sum.
    assert!(out.contains(r#"<span class="count">2</span>"#));
    assert!(out.contains(r#"demo <span class="unread" title="3 unread">3</span></summary>"#));
}

#[test]
fn a_session_that_is_working_shows_what_it_does_in_the_people_column() {
    let mut s = session("audio-1", "demo", 0);
    s.activity = Some(crate::activity::Activity {
        tool: Some("Edit".into()),
        command: None,
        files: vec!["a.rs".into()],
        repo: None,
        root: None,
        at: 5,
    });
    let out = people_fragment(&[s], 10, WEEK);
    assert!(
        out.contains(r#"<div class="meta doing">Edit</div>"#),
        "{out}"
    );
}

#[test]
fn the_people_column_links_to_the_conversation_with_a_session() {
    let out = people_fragment(&[session("audio-1", "demo", 0)], 10, WEEK);
    assert!(out.contains(r#"<a href="/s/audio-1""#), "{out}");
}

#[test]
fn the_page_of_a_session_has_the_conversation_a_composer_and_what_became_of_the_wake() {
    let s = session("audio-1", "demo", 0);
    let m = vec![msg(1, "owner", "hello", 0)];
    let out = dm_page(&nav(), &s, &m, &[], Some("requested"), 10);
    assert!(out.contains("<h1>claude on host-a, demo/no branch</h1>") && out.contains("hello"));
    assert!(out.contains(r#"<form class="composer" method="post" action="/s/audio-1/post">"#));
    assert!(out.contains("asked to wake it"), "{out}");
    let none = dm_page(&nav(), &s, &[], &[], None, 10);
    assert!(!none.contains(r#"role="status""#));
    assert!(none.contains("Nothing here yet"));
}

#[test]
fn the_page_of_a_session_is_its_card() {
    let mut s = session("dev-8db8", "demo", 1000 - 12);
    s.tool = "codex".into();
    s.branch = Some("feat/x".into());
    s.issue = None;
    s.registered_at = 0;
    s.activity = Some(crate::activity::Activity {
        tool: Some("Bash".into()),
        command: Some("cargo test <all>".into()),
        files: vec![],
        repo: None,
        root: None,
        at: 990,
    });
    let claims = [crate::forge::Claim {
        repo: "acme/demo".into(),
        issue: 7,
        title: "Parser <fails>".into(),
        agent: None,
        worktree: None,
        branch: Some("feat/x".into()),
        merged: true,
        at: 0,
    }];
    let out = dm_page(
        &nav(),
        &s,
        &[msg(1, "dev-8db8", "x", 5)],
        &claims,
        None,
        1000,
    );
    assert!(
        out.contains("<h1>codex on host-a, demo/feat/x</h1>"),
        "{out}"
    );
    for row in [
        "<dt>Tool</dt><dd>codex</dd>",
        "<dt>Machine</dt><dd>host-a</dd>",
        "<dt>Project</dt><dd>demo</dd>",
        "<dt>Branch</dt><dd>feat/x</dd>",
        "<dt>Pull request</dt><dd>merged</dd>",
        r#"<dt>Issue</dt><dd><a href="https://forge.example.com/acme/demo/issues/7">#7 Parser &lt;fails&gt;</a> · merged</dd>"#,
        "<dt>Worktree</dt><dd>/home/x</dd>",
        "<dt>State</dt><dd>active</dd>",
        "<dt>Last signal</dt><dd>12 s ago</dd>",
        "<dt>Doing</dt><dd>Bash</dd>",
        "<dt>Started</dt><dd>1 January 1970, 00:00 UTC</dd>",
        "<dt>Roles</dt><dd>audio, desktop</dd>",
    ] {
        assert!(out.contains(row), "{row}: {out}");
    }
    assert!(
        !out.contains("Parent"),
        "the service records no parent session"
    );
    // The feed labels the session's own messages with the same line.
    assert!(
        out.contains(r#"<span class="who"><span class="slabel""#),
        "{out}"
    );
    // A session that says nothing: every row says what is missing.
    let mut bare = session("dev-1", "demo", 1000);
    bare.issue = None;
    bare.worktree = None;
    let out = dm_page(&nav(), &bare, &[], &[], None, 1000);
    for row in [
        "<dt>Branch</dt><dd>no branch</dd>",
        "<dt>Pull request</dt><dd>none known</dd>",
        "<dt>Issue</dt><dd>none</dd>",
        "<dt>Worktree</dt><dd>no worktree</dd>",
        "<dt>Doing</dt><dd>nothing reported in the last 10 min</dd>",
    ] {
        assert!(out.contains(row), "{row}: {out}");
    }
}

#[test]
fn the_page_of_an_ended_session_or_a_bot_has_no_composer() {
    let mut s = session("audio-1", "demo", 0);
    // A day and more of silence ends a session.
    let out = dm_page(&nav(), &s, &[], &[], None, 3 * 86_400);
    assert!(!out.contains("<form class=\"composer\""), "{out}");
    assert!(out.contains("cannot read messages"));
    s.steward = true;
    assert!(!dm_page(&nav(), &s, &[], &[], None, 10).contains("<form class=\"composer\""));
}

#[test]
fn the_notifications_page_lists_items_and_marks_the_new_ones() {
    use crate::notifications::Notification;
    let n = |key: &str, seen: bool| Notification {
        key: key.into(),
        text: format!("text of {key} <b>"),
        link: "/m/1".into(),
        at: 0,
        seen,
    };
    let out = notifications_page(&nav(), &[n("a", false), n("b", true)], 120);
    assert!(
        out.contains(r#"<li class="new"><a href="/m/1">text of a &lt;b&gt;</a>"#),
        "{out}"
    );
    assert!(out.contains(r#"<li class="seen">"#));
    assert!(notifications_page(&nav(), &[], 0).contains("Nothing needs you now"));
}

#[test]
fn the_sidebar_shows_how_many_notifications_are_new() {
    let mut n = nav();
    assert!(!nav_fragment(&n, None).contains(r#"title="2 new""#));
    n.unseen = 2;
    let out = nav_fragment(&n, None);
    assert!(
        out.contains(r#"🔔 Notifications <span class="unread" title="2 new">2</span>"#),
        "{out}"
    );
}

#[test]
fn a_message_links_to_its_thread_and_a_reply_says_where_it_belongs() {
    let root = msg(7, "dev-1", "the driver is ready", 0);
    let reply = Message {
        reply_to: Some(7),
        ..msg(8, "owner", "ship it", 5)
    };
    let out = messages_fragment(&[root, reply], 10);
    assert!(
        out.contains(r#"<a class="thread-link" href="/t/7">Thread</a>"#),
        "{out}"
    );
    assert!(
        out.contains(r#"<a class="quote" href="/t/7">↳ in thread #7</a>"#),
        "{out}"
    );
}

#[test]
fn the_page_of_a_thread_shows_its_state_and_a_composer_only_while_it_is_open() {
    use crate::messaging::{Thread, ThreadState};
    let thread = |state| Thread {
        root: msg(7, "dev-1", "the driver is ready", 0),
        replies: vec![],
        state,
        queued: vec![],
    };
    let open = thread_page(
        &nav(),
        &thread(ThreadState::Open),
        None,
        &Senders::new(),
        10,
    );
    assert!(
        open.contains(r#"action="/t/7/reply""#) && open.contains(r#"name="state" value="closed""#)
    );
    assert!(open.contains(r#"name="state" value="archived""#));
    let closed = thread_page(
        &nav(),
        &thread(ThreadState::Closed),
        None,
        &Senders::new(),
        10,
    );
    assert!(!closed.contains(r#"action="/t/7/reply""#));
    assert!(closed.contains("closed") && closed.contains(r#"name="state" value="open""#));
}

#[test]
fn the_card_of_an_approval_has_two_buttons_while_it_waits_and_the_outcome_after() {
    use crate::messaging::{Approval, ApprovalState, Thread, ThreadState};
    let thread = Thread {
        root: msg(7, "dev-1", "Approval needed for: merge", 0),
        replies: vec![],
        state: ThreadState::Open,
        queued: vec![],
    };
    let mut a = Approval {
        id: 7,
        handle: "dev-1".into(),
        project: "demo".into(),
        action: "merge".into(),
        target: "o/r#7 <b>".into(),
        head: Some("abc".into()),
        state: ApprovalState::Pending,
        created_at: 0,
        expires_at: 3600,
    };
    let out = thread_page(&nav(), &thread, Some(&a), &Senders::new(), 60);
    assert!(out.contains(r#"action="/t/7/decide""#), "{out}");
    assert!(
        out.contains(r#"name="decision" value="approve""#)
            && out.contains(r#"name="decision" value="deny""#)
    );
    assert!(
        out.contains("merge o/r#7 &lt;b&gt; at abc") && out.contains("chappe executes nothing")
    );
    a.state = ApprovalState::Approved;
    let done = thread_page(&nav(), &thread, Some(&a), &Senders::new(), 60);
    assert!(
        !done.contains("/decide") && done.contains("approved."),
        "{done}"
    );
}

const NOW: i64 = 100 * 86_400;

fn quiet_project(name: &str) -> ProjectNav {
    ProjectNav {
        name: name.into(),
        topics: vec![topic("general", 0), topic("events", 0)],
        live_sessions: 0,
    }
}

fn nav_at_now(projects: Vec<ProjectNav>) -> Nav {
    Nav {
        projects,
        unseen: 0,
        now: NOW,
        quiet_after_secs: WEEK,
    }
}

#[test]
fn forty_projects_with_three_active_show_three_expanded_and_fold_the_rest() {
    let mut projects: Vec<ProjectNav> = (0..40)
        .map(|i| quiet_project(&format!("p{i:02}")))
        .collect();
    projects[30].live_sessions = 1;
    projects[17].topics[0] = TopicInfo {
        unread: 2,
        last_at: Some(NOW - 30 * 86_400),
        ..topic("general", 2)
    };
    projects[5].topics.push(TopicInfo {
        last_at: Some(NOW - 60),
        ..topic("audio", 1)
    });
    // An old message does not make a project active.
    projects[0].topics[0] = TopicInfo {
        last_at: Some(NOW - 30 * 86_400),
        ..topic("general", 4)
    };
    let out = nav_fragment(&nav_at_now(projects), None);
    assert_eq!(out.matches(r#"class="proj" open"#).count(), 3, "{out}");
    assert_eq!(out.matches(r#"<details class="proj""#).count(), 40);
    assert_eq!(out.matches(r#"class="quiet-group""#).count(), 1);
    assert!(
        out.contains("<summary>Quiet projects (37)</summary>"),
        "{out}"
    );
    // Active projects come first, in the order of the store; the quiet ones follow by name.
    let group = out.find("quiet-group").unwrap();
    let at = |name: &str| out.find(&format!(r#"data-name="{name}""#)).unwrap();
    assert!(at("p05") < at("p17") && at("p17") < at("p30") && at("p30") < group);
    assert!(group < at("p00") && at("p00") < at("p01") && at("p38") < at("p39"));
    // `+ New topic` only in the active ones.
    assert_eq!(out.matches("+ New topic").count(), 3);
    assert!(out.contains(r#"action="/p/p05/topics""#));
    assert!(!out.contains(r#"action="/p/p00/topics""#));
    // Empty topics are not listed, so neither is an empty `events`.
    assert_eq!(out.matches(r#"/events""#).count(), 0, "{out}");
    assert!(
        out.contains(r#"href="/p/p05/audio""#)
            && out.contains(r#"href="/p/p00/general" class="topic""#)
    );
    assert!(!out.contains(r#"href="/p/p05/general" class="topic""#));
    // A project with nothing listed can still be opened.
    assert!(out.contains(r#"<li class="none"><a href="/p/p01/general">No messages yet</a></li>"#));
}

#[test]
fn events_are_listed_once_there_are_some_and_the_open_topic_even_when_empty() {
    let mut p = quiet_project("demo");
    p.topics[1] = TopicInfo {
        last_at: Some(NOW - 60),
        ..topic("events", 2)
    };
    p.topics.push(topic("audio", 0));
    let out = nav_fragment(&nav_at_now(vec![p]), Some(("demo", "audio")));
    assert!(out.contains(r#"href="/p/demo/events""#));
    assert!(out.contains(r#"href="/p/demo/audio" class="topic current""#));
    assert!(!out.contains(r#"href="/p/demo/general" class="topic""#));
    assert!(
        !out.contains("quiet-group"),
        "no group without quiet projects"
    );
}

#[test]
fn the_quiet_group_shows_what_is_unread_in_it() {
    assert_eq!(
        quiet_group_summary(37, 0),
        "<summary>Quiet projects (37)</summary>"
    );
    assert_eq!(
        quiet_group_summary(2, 5),
        r#"<summary>Quiet projects (2) <span class="unread" title="5 unread">5</span></summary>"#
    );
}

#[test]
fn a_hostile_project_name_is_escaped_in_the_folded_sidebar() {
    let mut p = quiet_project(r#"a"><script>"#);
    p.topics[0] = TopicInfo {
        last_at: Some(NOW - 60),
        about: Some("<img src=x>".into()),
        ..topic(r#"t"><b>"#, 1)
    };
    let quiet = quiet_project(r#"q'><i>"#);
    for out in [
        nav_fragment(&nav_at_now(vec![p.clone(), quiet.clone()]), None),
        nav_fragment(&nav_at_now(vec![p, quiet]), Some(("x", "y"))),
    ] {
        for raw in ["<script>", "<b>", "<i>", "<img"] {
            assert!(!out.contains(raw), "{raw} in {out}");
        }
        assert!(
            out.contains(r#"data-name="a&quot;&gt;&lt;script&gt;""#),
            "{out}"
        );
        assert!(
            out.contains(r#"data-fold="p:q&#39;&gt;&lt;i&gt;""#),
            "{out}"
        );
    }
}

#[test]
fn the_sidebar_has_a_filter_that_only_scripts_reveal() {
    let out = board_page(
        &nav(),
        &[],
        &[],
        &[],
        &HashMap::new(),
        &AnswerStats::default(),
        5,
    );
    assert!(
        out.contains(r#"<input type="search" id="nav-filter" placeholder="Filter""#),
        "{out}"
    );
    // Outside the part the page replaces when the sidebar refreshes, so typing is not lost.
    assert!(out.find(r#"id="nav-filter""#).unwrap() < out.find(r#"<div id="nav">"#).unwrap());
    let js = include_str!("static/app.js");
    for needle in ["nav-filter", "localStorage", "data-fold", "catch"] {
        assert!(js.contains(needle), "{needle}");
    }
}

#[test]
fn the_people_panel_folds_sessions_without_a_signal_for_the_window() {
    let out = people_fragment(
        &[
            session("audio-1", "demo", NOW - 60),
            session("old-2", "demo", NOW - 8 * 86_400),
            session("old-3", "demo", NOW - WEEK),
        ],
        NOW,
        WEEK,
    );
    let (shown, folded) = out.split_once(r#"<details class="inactive""#).unwrap();
    assert!(shown.contains("audio-1") && !shown.contains("old-"));
    assert!(
        folded.contains("<summary>Show inactive (2)</summary>"),
        "{out}"
    );
    assert!(folded.contains("old-2") && folded.contains("old-3"));
    // Nothing to fold: no fold.
    let out = people_fragment(&[session("audio-1", "demo", NOW)], NOW, WEEK);
    assert!(!out.contains("Show inactive") && !out.contains("Nobody"));
    // Everybody folded: nobody is shown, the fold is still there.
    let out = people_fragment(&[session("old-2", "demo", 0)], NOW, WEEK);
    assert!(out.contains("Nobody.") && out.contains("Show inactive (1)"));
}

#[test]
fn stats_page_names_the_repository_and_writes_the_time_once() {
    let stats = crate::stats::Stats {
        webhooks: vec![
            crate::stats::WebhookHealth {
                repo: "acme/demo".into(),
                forge: "gitea".into(),
                last_at: 940,
                ok: 52,
                failed: 0,
            },
            crate::stats::WebhookHealth {
                repo: "?".into(),
                forge: "gitea".into(),
                last_at: 940,
                ok: 1,
                failed: 0,
            },
        ],
        ..Default::default()
    };
    let out = stats_page(&nav(), &stats, 1000);
    assert!(out.contains("acme/demo"), "{out}");
    assert!(out.contains("1 min ago"), "{out}");
    assert!(!out.contains("ago ago"), "{out}");
    assert!(out.contains("no repository in the payload"), "{out}");
}

/// A channel fixture: a steward that has had several handles, a session-to-session ask
/// and notices to a branch address.
fn channel() -> (Vec<Message>, Senders) {
    let mut steward = session("steward-86dd", "demo", 990);
    steward.steward = true;
    steward.roles = vec!["steward".into()];
    steward.name = Some("lineworker".into());
    let mut dev = session("dev-3403", "demo", 990);
    dev.name = Some("Fix the parser".into());
    dev.branch = Some("fix/parser".into());
    let mut asker = session("dev-1111", "demo", 990);
    asker.name = Some("Writer".into());
    let sessions = [steward, dev, asker];

    let mut old_steward = msg(1, "steward-f731", "red check", 100);
    old_steward.kind = Kind::Notice;
    old_steward.sender_name = Some("lineworker".into());
    old_steward.target = Some("owner".into());
    use crate::messaging::BranchRoute;
    // Where each went is stored with it (#228); the texts say nothing of it.
    let routed = |m: &mut Message, route: BranchRoute, place: &str, to: Option<&str>| {
        m.kind = Kind::Notice;
        m.route = Some(route);
        m.meant_for = Some(format!("branch:{place}"));
        m.to_handle = to.map(str::to_string);
    };
    let mut to_branch = msg(2, "steward-86dd", "red check", 200);
    to_branch.target = Some("branch:demo/fix/parser".into());
    routed(
        &mut to_branch,
        BranchRoute::Session,
        "demo/fix/parser",
        Some("dev-3403"),
    );
    let mut ask = msg(3, "dev-1111", "q", 300);
    ask.kind = Kind::Ask;
    ask.target = Some("dev-3403".into());
    let mut offered = msg(4, "steward-86dd", "red check", 400);
    offered.target = Some("branch:demo/gone".into());
    routed(&mut offered, BranchRoute::Developers, "demo/gone", None);
    let mut fallback = msg(5, "steward-86dd", "red check", 500);
    fallback.target = Some("owner".into());
    routed(&mut fallback, BranchRoute::Owner, "demo/gone", None);
    let mut same_issue = msg(6, "dev-1111", "api changed", 600);
    same_issue.target = Some("branch:demo/feat-9".into());
    routed(
        &mut same_issue,
        BranchRoute::Issue,
        "demo/feat-9",
        Some("dev-3403"),
    );
    let mut coordinator = msg(7, "dev-1111", "api changed", 700);
    coordinator.target = Some("branch:demo/feat-10".into());
    routed(
        &mut coordinator,
        BranchRoute::Coordinator,
        "demo/feat-10",
        Some("dev-3403"),
    );
    // Queued for the coordinator: nobody was live.
    let mut queued = msg(9, "dev-1111", "api changed", 900);
    queued.target = Some("@coordinator".into());
    routed(&mut queued, BranchRoute::Queued, "demo/feat-11", None);
    // Stored before routes were kept: read from the text, as before.
    let mut legacy = msg(
        10,
        "dev-1111",
        "red check\nMeant for: branch:demo/older, where nobody works now",
        1000,
    );
    legacy.kind = Kind::Notice;
    legacy.target = Some("owner".into());
    // Sent while dev-3403 worked on demo/old; it has moved to fix/parser since.
    let mut earlier = msg(8, "dev-1111", "api changed", 800);
    earlier.target = Some("branch:demo/old".into());
    routed(
        &mut earlier,
        BranchRoute::Session,
        "demo/old",
        Some("dev-3403"),
    );
    (
        vec![
            old_steward,
            to_branch,
            ask,
            offered,
            fallback,
            same_issue,
            coordinator,
            earlier,
            queued,
            legacy,
        ],
        senders(&sessions),
    )
}

#[test]
fn a_steward_is_one_identity_whatever_its_handle() {
    let (messages, senders) = channel();
    let feed = messages_fragment_with(&messages, &senders, 1000);
    let who = r#"<span class="who"><span class="slabel steward"><span class="sname">lineworker (steward)</span>"#;
    // The old handle (not registered any more) and the current one read the same.
    assert_eq!(feed.matches(who).count(), 4, "{feed}");
    assert!(!feed.contains(r#"<span class="who">steward-"#), "{feed}");
}

#[test]
fn a_session_receiver_is_its_label_with_the_handle_as_a_link() {
    let (messages, senders) = channel();
    let feed = messages_fragment_with(&messages, &senders, 1000);
    assert!(
        feed.contains(r#"<span class="to">→ <span class="slabel" title="Fix the parser · claude@host-a · demo/fix/parser · dev-3403 · active, last signal 10 s ago"><span class="sname">Fix the parser</span> · <span class="sagent">claude@host-a</span> · <span class="splace">demo/fix/parser</span> <a class="handle" href="/s/dev-3403">dev-3403</a></span></span>"#),
        "{feed}"
    );
    // The sender of a session is linked the same way.
    assert!(
        feed.contains(r#"<a class="handle" href="/s/dev-1111">dev-1111</a>"#),
        "{feed}"
    );
}

#[test]
fn a_branch_address_says_who_it_reached() {
    let (messages, senders) = channel();
    let feed = messages_fragment_with(&messages, &senders, 1000);
    // Message 2: a live session works on the branch.
    assert!(
        feed.contains(
            r#"→ whoever works on demo/fix/parser: <span class="slabel" title="Fix the parser"#
        ),
        "{feed}"
    );
    // Message 4: nobody, and the notice was offered to the developers.
    assert!(
        feed.contains(r#"<span class="to">→ demo/gone: nobody now — offered to developers</span>"#),
        "{feed}"
    );
    // Message 5: nobody, and it went to the owner.
    assert!(
        feed.contains(r#"<span class="to">→ the owner (nobody works on demo/gone now)</span>"#),
        "{feed}"
    );
    // Message 6: nobody, and it went to a session on the same issue.
    assert!(
        feed.contains(r#"<span class="to">→ demo/feat-9: nobody now — sent to the same issue: <span class="slabel" title="Fix the parser"#),
        "{feed}"
    );
    // Message 7: nobody, and it went to the coordinator.
    assert!(
        feed.contains(r#"<span class="to">→ demo/feat-10: nobody now — sent to the coordinator: <span class="slabel" title="Fix the parser"#),
        "{feed}"
    );
    // Message 9: queued for the coordinator, with the branch it was meant for.
    assert!(
        feed.contains(
            r#"<span class="to">→ @coordinator (nobody works on demo/feat-11 now)</span>"#
        ),
        "{feed}"
    );
    // Message 10: stored before routes were kept.
    assert!(
        feed.contains(r#"<span class="to">→ the owner (nobody works on demo/older now)</span>"#),
        "{feed}"
    );
    // Message 8: who got it then, not who works on the branch now.
    assert!(
        feed.contains(r#"→ whoever works on demo/old: <span class="slabel" title="Fix the parser"#),
        "{feed}"
    );
}

#[test]
fn a_follow_up_of_the_service_shows_under_its_notice_and_opens_no_thread_of_its_own() {
    use crate::messaging::{Thread, ThreadState};
    let root = msg(7, "steward-1", "acme/app#7 at 0123: a check is red", 0);
    let follow_up = Message {
        reply_to: Some(7),
        ..msg(8, "chappe", "dev-2 takes it", 5)
    };
    let feed = messages_fragment(&[root.clone(), follow_up.clone()], 10);
    assert!(feed.contains("dev-2 takes it"), "{feed}");
    assert!(
        feed.contains(r#"<span class="who">Chappe</span>"#),
        "{feed}"
    );
    assert!(feed.contains("av-system"), "{feed}");
    assert!(
        !feed.contains(r#"Chappe</span> <span class="kind"#),
        "{feed}"
    );
    assert_eq!(
        feed.matches(r#"<a class="thread-link""#).count(),
        1,
        "only the notice links to its thread: {feed}"
    );
    let thread = Thread {
        root,
        replies: vec![follow_up],
        state: ThreadState::Open,
        queued: vec![],
    };
    let page = thread_page(&nav(), &thread, None, &Senders::new(), 10);
    assert!(
        page.contains("dev-2 takes it") && page.contains("↳ in thread #7"),
        "{page}"
    );
}

/// The defects of issue #308.
mod defects {
    use super::*;
    use crate::activity::Activity;
    use crate::messaging::{Approval, ApprovalState, Thread, ThreadState};
    use crate::stats::{Latency, Period, Stats};

    fn working(command: &str) -> Session {
        let mut s = session("audio-1", "demo", 100);
        s.name = Some("Mixer".into());
        s.branch = Some("feat/mixer".into());
        s.activity = Some(Activity {
            tool: Some("Bash".into()),
            command: Some(command.into()),
            files: vec!["a.rs".into()],
            repo: Some("forge.example/acme/demo".into()),
            root: None,
            at: 100,
        });
        s
    }

    #[test]
    fn the_menu_marks_the_board_only_on_the_board() {
        let out = error_page(&nav(), "Error", "x", "/");
        assert!(!out.contains(r#"class="board-link current""#), "{out}");
        let out = notifications_page(&nav(), &[], 0);
        assert!(!out.contains(r#"class="board-link current""#), "{out}");
    }

    #[test]
    fn a_duration_is_not_written_as_a_moment() {
        let times = Latency {
            count: 3,
            median: Some(95),
            p95: Some(14_400),
        };
        let stats = Stats {
            today: Period {
                deliveries: times,
                ..Default::default()
            },
            ..Default::default()
        };
        let out = stats_page(&nav(), &stats, 1000);
        assert!(out.contains("median 1 min 35 s · 95th 4 h"), "{out}");
        assert!(!out.contains("4 h ago"), "{out}");
    }

    #[test]
    fn an_approval_expires_in_a_duration() {
        let thread = Thread {
            root: msg(1, "audio-1", "may I", 0),
            replies: vec![],
            state: ThreadState::Open,
            queued: Default::default(),
        };
        let approval = Approval {
            id: 1,
            handle: "audio-1".into(),
            project: "demo".into(),
            action: "merge".into(),
            target: "#1".into(),
            head: None,
            state: ApprovalState::Pending,
            created_at: 0,
            expires_at: 1800,
        };
        let out = thread_page(&nav(), &thread, Some(&approval), &Senders::new(), 0);
        assert!(out.contains("Expires in 30 min."), "{out}");
    }

    #[test]
    fn what_a_session_does_is_the_tool_and_the_repository_only() {
        let s = working("cat /made/up/private/file --token-file /made/up/t");
        let people = people_fragment(std::slice::from_ref(&s), 110, WEEK);
        assert!(
            people.contains(r#"<div class="meta doing">Bash · demo</div>"#),
            "{people}"
        );
        let board = board_fragment(std::slice::from_ref(&s), &[], &HashMap::new(), 110);
        let card = dm_page(&nav(), &s, &[], &[], None, 110);
        for out in [&people, &board, &card] {
            assert!(!out.contains("/made/up/private"), "{out}");
            assert!(!out.contains("forge.example"), "{out}");
        }
    }

    #[test]
    fn a_board_row_does_not_repeat_the_columns_in_the_name() {
        let out = board_fragment(&[working("ls")], &[], &HashMap::new(), 110);
        assert!(out.contains(r#"<span class="sname">Mixer</span>"#), "{out}");
        assert!(!out.contains(r#"class="sagent""#), "{out}");
        assert!(!out.contains(r#"class="splace""#), "{out}");
    }
}
