//! The owner's page, as plain HTML strings: a sidebar of projects and their
//! topics, the feed of the open topic with a composer, and who works in the
//! project. The layout is that of Slack or Mattermost.
//!
//! Every piece of stored text goes through [`escape`] on its way out; there is
//! no other path from a message to the page. Links are the only markup.

use std::fmt::Write;

use crate::chat::{AskState, Message, Nav, TopicInfo};
use crate::i18n::{ru, t};
use crate::message::{
    CHAPPE, FORGE, GENERAL, MAX_TEXT_CHARS, MAX_TOPIC_CHARS, OWNER, day_of, format_date, format_hm,
    is_service, iso_utc,
};
use crate::nav_view::{ProjectView, SessionView, nav_view, session_visibility};
use std::collections::HashMap;

use crate::forge::{Claim, claim_of};
use crate::registry::Session;

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// A string as one segment of a URL path (`zvük` becomes `zv%C3%BCk`).
pub fn path_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.' || b == b'~' {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

const TRAILING_PUNCTUATION: &[char] = &['.', ',', ';', ':', '!', '?', ')', ']', '\'', '"', '»'];

/// Escapes plain text and turns `http://` and `https://` addresses into links.
pub fn linkify(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((pos, scheme)) = next_scheme(rest) {
        out.push_str(&escape(&rest[..pos]));
        let tail = &rest[pos..];
        let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
        let url = tail[..end].trim_end_matches(TRAILING_PUNCTUATION);
        if url.len() > scheme.len() {
            let shown = escape(url);
            let _ = write!(
                out,
                r#"<a href="{shown}" rel="noopener noreferrer nofollow" target="_blank">{shown}</a>"#
            );
            rest = &tail[url.len()..];
        } else {
            out.push_str(&escape(scheme));
            rest = &tail[scheme.len()..];
        }
    }
    out.push_str(&escape(rest));
    out
}

fn next_scheme(s: &str) -> Option<(usize, &'static str)> {
    ["https://", "http://"]
        .into_iter()
        .filter_map(|scheme| s.find(scheme).map(|pos| (pos, scheme)))
        .min_by_key(|(pos, _)| *pos)
}

/// "just now", "5 min ago", "3 h ago" for an age in seconds.
pub fn format_ago(secs: i64) -> String {
    match secs.max(0) {
        0..=59 => t("just now", "только что").to_string(),
        s @ 60..=3599 if ru() => format!("{} мин назад", s / 60),
        s @ 60..=3599 => format!("{} min ago", s / 60),
        s if ru() => format!("{} ч назад", s / 3600),
        s => format!("{} h ago", s / 3600),
    }
}

fn sender_label(sender: &str) -> String {
    if sender == OWNER {
        t("owner", "владелец").to_string()
    } else if sender == FORGE {
        "Forge".to_string()
    } else if sender == CHAPPE {
        "Chappe".to_string()
    } else {
        escape(sender)
    }
}

/// The letter in a sender's round avatar.
fn initial(sender: &str) -> String {
    let name = if sender == OWNER { "o" } else { sender };
    name.chars()
        .next()
        .map_or("?".into(), |c| c.to_uppercase().to_string())
}

/// One of twelve colours, the same for the same sender.
fn avatar_class(sender: &str) -> String {
    if sender == OWNER {
        return "av-owner".into();
    }
    if is_service(sender) {
        return "av-system".into();
    }
    let sum: u32 = sender.bytes().map(u32::from).sum();
    format!("av{}", sum % 12)
}

/// The topics of the projects, for the sidebar. `current` is the open topic. Active projects
/// come first, expanded; quiet ones are folded into one group (see [`crate::nav_view`]).
pub fn nav_fragment(nav: &Nav, current: Option<(&str, &str)>) -> String {
    let mut out = format!(
        r#"<a class="board-link" href="/notifications">🔔 {}{}</a>"#,
        t("Notifications", "Уведомления"),
        if nav.unseen > 0 {
            format!(
                r#" <span class="unread" title="{n} {new}">{n}</span>"#,
                n = nav.unseen,
                new = t("new", "новых")
            )
        } else {
            String::new()
        }
    );
    let _ = write!(
        out,
        r#"<a class="board-link" href="/stats">📊 {}</a><a class="board-link" href="/hosts">🖥 {}</a><a class="board-link" href="/tasks">☑ {}</a>"#,
        t("Metrics", "Метрики"),
        t("Hosts", "Машины"),
        t("Tasks", "Задачи")
    );
    let view = nav_view(nav, current);
    for project in &view.active {
        project_html(&mut out, project, current, true);
    }
    if !view.quiet.is_empty() {
        let _ = write!(
            out,
            r#"<details class="quiet-group" data-fold="quiet">{}"#,
            quiet_group_summary(view.quiet.len(), view.quiet_unread())
        );
        for project in &view.quiet {
            project_html(&mut out, project, current, false);
        }
        out.push_str("</details>");
    }
    out
}

/// ` 3` in a red badge, or nothing.
fn unread_badge(unread: i64) -> String {
    if unread > 0 {
        format!(
            r#" <span class="unread" title="{unread} {word}">{unread}</span>"#,
            word = t("unread", "непрочитанных")
        )
    } else {
        String::new()
    }
}

/// The summary of the folded group, with what is unread in it so it is not missed.
fn quiet_group_summary(projects: usize, unread: i64) -> String {
    format!(
        "<summary>{} ({projects}){}</summary>",
        t("Quiet projects", "Тихие проекты"),
        unread_badge(unread)
    )
}

/// One project of the sidebar, expanded and with `+ New topic` when it is active.
fn project_html(
    out: &mut String,
    view: &ProjectView<'_>,
    current: Option<(&str, &str)>,
    active: bool,
) {
    let project = view.project;
    let p = path_escape(&project.name);
    let name = escape(&project.name);
    let _ = write!(
        out,
        r#"<details class="proj"{open} data-fold="p:{name}" data-name="{name}"><summary>{name}{badge}</summary><ul>"#,
        open = if active { " open" } else { "" },
        badge = unread_badge(view.unread),
    );
    if view.topics.is_empty() {
        let _ = write!(
            out,
            r#"<li class="none"><a href="/p/{p}/{GENERAL}">{}</a></li>"#,
            t("No messages yet", "Сообщений пока нет")
        );
    }
    for topic in &view.topics {
        let is_current = current == Some((project.name.as_str(), topic.name.as_str()));
        let count = match (topic.unread, topic.messages) {
            (n, _) if n > 0 => format!(
                r#"<span class="unread" title="{n} {}">{n}</span>"#,
                t("unread", "непрочитанных")
            ),
            (_, m) if m > 0 => format!(r#"<span class="count">{m}</span>"#),
            _ => String::new(),
        };
        let _ = write!(
            out,
            r##"<li data-name="{name}"><a href="/p/{p}/{t}" class="topic{cur}{new}" title="{about}"><span class="hash">#</span> {name}{count}</a></li>"##,
            t = path_escape(&topic.name),
            cur = if is_current { " current" } else { "" },
            new = if topic.unread > 0 { " has-unread" } else { "" },
            about = escape(topic.about.as_deref().unwrap_or("")),
            name = escape(&topic.name),
        );
    }
    out.push_str("</ul>");
    if active {
        let _ = write!(
            out,
            r#"<details class="new-topic"><summary>+ {new}</summary><form method="post" action="/p/{p}/topics"><input name="name" placeholder="{name}" maxlength="{MAX_TOPIC_CHARS}" required autocomplete="off"><button type="submit">{create}</button></form></details>"#,
            new = t("New topic", "Новая тема"),
            name = t("topic name", "название темы"),
            create = t("Create", "Создать"),
        );
    }
    out.push_str("</details>");
}

/// What kind of message an agent's message is. The owner's own messages are
/// just messages and carry no badge.
fn kind_badge(m: &Message) -> String {
    if m.sender == OWNER || is_service(&m.sender) {
        return String::new();
    }
    format!(
        r#" <span class="kind k-{}">{}</span>"#,
        m.kind.as_str(),
        m.kind.label()
    )
}

/// What became of an ask, under its text: waiting, delivered, answered, not
/// delivered, or out of time. Other messages have none.
fn ask_state_line(m: &Message, now: i64) -> String {
    let Some(info) = &m.ask else {
        return String::new();
    };
    let at = |label: &str, secs: i64| {
        format!(
            r#"{label} <time datetime="{}">{}</time>"#,
            iso_utc(secs),
            format_hm(secs)
        )
    };
    let (class, text) = match info.state(now) {
        AskState::Queued => (
            "wait",
            t("waiting for delivery", "ждёт доставки").to_string(),
        ),
        AskState::Handed => (
            "wait",
            t(
                "handed to the session, not yet seen",
                "передано сессии, ещё не прочитано",
            )
            .to_string(),
        ),
        AskState::Delivered(secs) => ("sent", at(t("delivered at", "доставлено в"), secs)),
        AskState::Answered(secs) => ("ok", at(t("answered at", "отвечено в"), secs)),
        AskState::NotDelivered => (
            "bad",
            t(
                "not delivered, deadline passed",
                "не доставлено, срок прошёл",
            )
            .to_string(),
        ),
        AskState::Expired => (
            "bad",
            t(
                "delivered, deadline passed with no answer",
                "доставлено, срок прошёл без ответа",
            )
            .to_string(),
        ),
    };
    format!(r#"<div class="ask-state s-{class}">{text}</div>"#)
}

/// The first line of a message, cut short, for quoting it under an answer.
fn quote(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    let mut out: String = line.chars().take(90).collect();
    if line.chars().count() > 90 {
        out.push('…');
    }
    out
}

/// One message of the feed. `follows` drops the header of a message that
/// continues the previous one; `parent` is the ask this message answers when
/// that ask is on the same page, and then the answer sits under it with a quote.
fn message_html(
    m: &Message,
    senders: &Senders,
    now: i64,
    follows: bool,
    parent: Option<&Message>,
) -> String {
    // The id is a link to the message itself: the address of the topic and
    // the anchor of the message. A message that follows another has no
    // header, so its id sits in the margin.
    let link = format!(
        r#"<a class="mid" href="/p/{p}/{t}#m{id}" title="{title}">#{id}</a>"#,
        title = t("Link to this message", "Ссылка на это сообщение"),
        p = path_escape(&m.project),
        t = path_escape(&m.topic),
        id = m.id,
    );
    let quoted = match (parent, m.answers) {
        (Some(q), _) => format!(
            r##"<a class="quote" href="#m{id}">↳ {re} #{id} {who}: {text}</a>"##,
            re = t("re", "ответ на"),
            id = q.id,
            who = escape(q.sender_name.as_deref().unwrap_or(&q.sender)),
            text = escape(&quote(&q.text)),
        ),
        (None, Some(id)) => format!(
            r#"<span class="quote">↳ {} #{id}</span>"#,
            t("re", "ответ на")
        ),
        (None, None) => m.reply_to.map_or(String::new(), |root| {
            format!(
                r#"<a class="quote" href="/t/{root}">↳ {} #{root}</a>"#,
                t("in thread", "в ветке")
            )
        }),
    };
    // A message of a session opens a thread; the owner's own words and the service's do not.
    let thread_link = if m.sender == OWNER || is_service(&m.sender) {
        String::new()
    } else {
        format!(
            r#"<a class="thread-link" href="/t/{}">{}</a>"#,
            m.reply_to.unwrap_or(m.id),
            t("Thread", "Ветка")
        )
    };
    format!(
        r#"<div class="msg{compact}{reply}" id="m{id}"><div class="avatar {av}">{ini}</div><div class="gutter">{link}</div><div class="body"><div class="head"><span class="who">{who}</span>{badge}{to} <time datetime="{iso}">{hm}</time> {link}</div>{quoted}<div class="text">{text}</div>{ask}{thread_link}</div></div>"#,
        compact = if follows { " compact" } else { "" },
        reply = if parent.is_some() { " reply" } else { "" },
        id = m.id,
        link = link,
        av = avatar_class(&m.sender),
        ini = escape(&initial(m.sender_name.as_deref().unwrap_or(&m.sender))),
        who = sender_html(m, senders, now),
        badge = kind_badge(m),
        to = target_html(m, senders, now),
        iso = iso_utc(m.created_at),
        hm = format_hm(m.created_at),
        quoted = quoted,
        text = message_text(m),
        ask = ask_state_line(m, now),
    )
}

/// The text of a message as HTML. The deadline of an ask is written into its text
/// in UTC, because agents read that text; on the page the deadline is a `<time>`, so
/// the browser shows it in the same time zone as the time of the message.
fn message_text(m: &Message) -> String {
    let html = linkify(&m.text);
    let Some(by) = m.ask.as_ref().and_then(|a| a.reply_by) else {
        return html;
    };
    let written = format!("Deadline: by {} UTC", format_hm(by));
    // The deadline line comes after the fields an agent wrote: take the last one.
    match html.rfind(&written) {
        Some(at) => format!(
            r#"{}Deadline: by <time datetime="{}">{} UTC</time>{}"#,
            &html[..at],
            iso_utc(by),
            format_hm(by),
            &html[at + written.len()..]
        ),
        None => html,
    }
}

/// The feed of a topic: messages with a divider between days; messages of the
/// same sender within five minutes follow each other without a new header. An
/// answer is shown right under the ask it answers, not where it came in time,
/// so that a question and its answer are read together.
pub fn messages_fragment(messages: &[Message], now: i64) -> String {
    messages_fragment_with(messages, &Senders::new(), now)
}

/// The feed, with the registered sessions among the senders labelled from the registry.
pub fn messages_fragment_with(messages: &[Message], senders: &Senders, now: i64) -> String {
    if messages.is_empty() {
        return format!(
            r#"<p class="empty">{}</p>"#,
            t(
                "Nothing here yet. Write the first message.",
                "Здесь пока пусто. Напиши первое сообщение."
            )
        );
    }
    let on_page = |id: i64| messages.iter().find(|m| m.id == id);
    let mut out = String::new();
    let mut prev: Option<&Message> = None;
    for m in messages {
        // Shown under its ask below.
        if m.answers.and_then(on_page).is_some() {
            continue;
        }
        let new_day = prev.is_none_or(|p| day_of(p.created_at) != day_of(m.created_at));
        if new_day {
            let _ = write!(
                out,
                r#"<div class="day">{}</div>"#,
                format_date(m.created_at)
            );
        }
        let follows = !new_day
            && prev.is_some_and(|p| {
                p.sender == m.sender
                    && p.kind == m.kind
                    && p.target == m.target
                    && m.created_at - p.created_at < 300
            });
        out.push_str(&message_html(m, senders, now, follows, None));
        for a in messages.iter().filter(|a| a.answers == Some(m.id)) {
            out.push_str(&message_html(a, senders, now, false, Some(m)));
        }
        prev = Some(m);
    }
    out
}

/// Sessions in a project (or in all of them), for the side panel of a topic. Sessions without
/// a signal for `quiet_after_secs` are folded behind "Show inactive".
pub fn people_fragment(sessions: &[Session], now: i64, quiet_after_secs: i64) -> String {
    if sessions.is_empty() {
        return format!(
            r#"<h2>{}</h2><p class="empty">{}</p>"#,
            t("In the project now", "Сейчас в проекте"),
            t("Nobody.", "Никого.")
        );
    }
    let (shown, folded): (Vec<&Session>, Vec<&Session>) = sessions.iter().partition(|s| {
        session_visibility(s.last_seen, now, quiet_after_secs) == SessionView::Shown
    });
    let mut out = format!("<h2>{}</h2>", t("In the project now", "Сейчас в проекте"));
    if shown.is_empty() {
        let _ = write!(out, r#"<p class="empty">{}</p>"#, t("Nobody.", "Никого."));
    } else {
        people_list(&mut out, &shown, now);
    }
    if !folded.is_empty() {
        let _ = write!(
            out,
            r#"<details class="inactive" data-fold="inactive"><summary>{} ({})</summary>"#,
            t("Show inactive", "Показать неактивных"),
            folded.len()
        );
        people_list(&mut out, &folded, now);
        out.push_str("</details>");
    }
    out
}

fn people_list(out: &mut String, sessions: &[&Session], now: i64) {
    out.push_str("<ul>");
    for s in sessions {
        let state = s.state(now);
        let who = format!(
            r#"<a href="/s/{}">{}</a>"#,
            path_escape(&s.handle),
            session_html(s, now)
        );
        let _ = write!(
            out,
            r#"<li class="{state}"><span class="dot"></span><div><div class="who">{who}</div><div class="meta">{agent} · {roles}</div>{doing}</div></li>"#,
            state = state.as_str(),
            doing = s.activity.as_ref().and_then(|a| a.summary(now)).map_or(
                String::new(),
                |d| format!(r#"<div class="meta doing">{}</div>"#, escape(&d))
            ),
            agent = escape(&s.agent()),
            roles = escape(&s.roles.join(", ")),
        );
    }
    out.push_str("</ul>");
}

/// A duration for the owner: `45 s`, `2 min 5 s`, `1 h 10 min`.
fn format_duration(secs: i64) -> String {
    let (h, min, sec) = (t("h", "ч"), t("min", "мин"), t("s", "с"));
    match secs.max(0) {
        s @ 0..=59 => format!("{s} {sec}"),
        s @ 60..=3599 => match s % 60 {
            0 => format!("{} {min}", s / 60),
            r => format!("{} {min} {r} {sec}", s / 60),
        },
        s => match s % 3600 / 60 {
            0 => format!("{} {h}", s / 3600),
            m => format!("{} {h} {m} {min}", s / 3600),
        },
    }
}

/// The issue of a session: what it said itself, else its claim in the forge, as a link.
fn issue_cell(s: &Session, claims: &[Claim]) -> String {
    if let Some(issue) = s.issue.as_deref() {
        return escape(issue);
    }
    match claim_of(s.branch.as_deref(), s.worktree.as_deref(), claims) {
        Some(c) => {
            let text = format!("#{} {}", c.issue, escape(&c.title));
            let repo = path_escape(&c.repo).replace("%2F", "/");
            let cell = match crate::links::issue_url(&repo, c.issue) {
                Some(url) => format!(r#"<a href="{url}">{text}</a>"#),
                None => text,
            };
            format!(
                "{cell}{}",
                if c.merged {
                    t(" · merged", " · влит")
                } else {
                    ""
                }
            )
        }
        None => "—".to_string(),
    }
}

/// The frame of every page: the sidebar and the main area.
fn shell(
    title: &str,
    nav: &Nav,
    current: Option<(&str, &str)>,
    main_attrs: &str,
    main: &str,
) -> String {
    format!(
        r#"<!doctype html>
<html lang="{lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<title>{title}</title>
<link rel="stylesheet" href="/app.css">
</head>
<body>
<div class="app">
<aside id="side" class="side">
<a class="brand" href="/">chappe-bus</a>
<a class="board-link" href="/">◎ {home}</a>
<a class="board-link" href="/live">💬 {live}</a>
<a class="board-link" href="/sessions">👥 {sessions}</a>
<div class="side-title">{projects}</div>
<input type="search" id="nav-filter" placeholder="{filter}" aria-label="{filter_label}" autocomplete="off" hidden>
<div id="nav">{nav}</div>
</aside>
<div class="main"{main_attrs}>
{main}
</div>
</div>
<div id="scrim"></div>
<script src="/app.js" defer></script>
</body>
</html>
"#,
        lang = t("en", "ru"),
        home = t("Now", "Сейчас"),
        live = t("Messages", "Сообщения"),
        sessions = t("Sessions", "Сессии"),
        projects = t("Projects", "Проекты"),
        filter = t("Filter", "Фильтр"),
        filter_label = t("Filter projects and topics", "Фильтр проектов и тем"),
        title = escape(title),
        nav = nav_fragment(nav, current),
    )
}

pub fn topic_page(
    nav: &Nav,
    project: &str,
    topic: &TopicInfo,
    messages: &[Message],
    sessions: &[Session],
    now: i64,
) -> String {
    let p = path_escape(project);
    let topic_path = path_escape(&topic.name);
    let main = format!(
        r##"<header class="topbar"><button id="menu" class="icon" aria-label="{menu}">☰</button><div class="title"><span class="crumb">{project_e}</span><h1># {topic_e}</h1><span class="about">{about}</span></div><button id="people-toggle" class="icon" aria-label="{who}">👥</button></header>
<div class="cols">
<section class="chat">
<div id="messages" class="feed">{feed}</div>
<form class="composer" method="post" action="/p/{p}/{topic_path}/post"><textarea name="text" rows="1" maxlength="{MAX_TEXT_CHARS}" placeholder="{message_in} # {topic_e}" required></textarea><button type="submit">{send}</button></form>
</section>
<aside id="people" class="people">{people}</aside>
</div>"##,
        menu = t("Menu", "Меню"),
        who = t("Who is in the project", "Кто в проекте"),
        message_in = t("Message in", "Сообщение в"),
        send = t("Send", "Отправить"),
        project_e = escape(project),
        topic_e = escape(&topic.name),
        about = escape(topic.about.as_deref().unwrap_or("")),
        feed = messages_fragment_with(messages, &senders(sessions), now),
        people = people_fragment(&people_of(sessions, project), now, nav.quiet_after_secs),
    );
    let attrs = format!(
        r#" data-project="{}" data-topic="{}""#,
        escape(project),
        escape(&topic.name)
    );
    shell(
        &format!("# {} · {project} — chappe-bus", topic.name),
        nav,
        Some((project, &topic.name)),
        &attrs,
        &main,
    )
}

mod hosts;
mod pages;
mod session;
mod tasks;
pub use hosts::*;
pub use pages::*;
pub use session::*;
pub use tasks::*;

#[cfg(test)]
#[path = "html_test.rs"]
mod tests;
