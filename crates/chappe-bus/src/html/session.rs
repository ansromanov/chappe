//! A session on the owner's pages: its one-line label (see [`crate::session_label`], which
//! decides the words; this only escapes and lays them out), the line of the sender of a
//! message, and the session's own page, its card.

use super::*;
use crate::session_label::{Facts, Label, label};

/// The registered sessions by handle, read once per page to label the senders of messages.
pub type Senders = HashMap<String, Session>;

/// The sessions as [`Senders`].
pub fn senders(sessions: &[Session]) -> Senders {
    sessions
        .iter()
        .map(|s| (s.handle.clone(), s.clone()))
        .collect()
}

/// Sessions to show next to a project: its own, or all of them for `all`.
pub fn people_of(sessions: &[Session], project: &str) -> Vec<Session> {
    sessions
        .iter()
        .filter(|s| project == "all" || s.project == project)
        .cloned()
        .collect()
}

/// The label of a registered session at `now`; `sent_as` is the name a message was sent
/// with, used when the session has no name now.
fn label_of(s: &Session, sent_as: Option<&str>, now: i64) -> Label {
    label(&Facts {
        name: s.name.as_deref().or(sent_as),
        ..Facts::of(s, now)
    })
}

/// `name · tool@machine · project/branch` with the handle in small type, and the same
/// facts with the state and the last signal in a hover title.
pub(super) fn label_html(l: &Label) -> String {
    format!(
        r#"<span class="slabel" title="{title}"><span class="sname{built}">{name}</span> · <span class="sagent">{agent}</span> · <span class="splace">{place}</span> <span class="handle">{handle}</span></span>"#,
        title = escape(&l.title),
        built = if l.built { " built" } else { "" },
        name = escape(&l.name),
        agent = escape(&l.agent),
        place = escape(&l.place),
        handle = escape(&l.handle),
    )
}

/// The label of a session of the registry, for the people list, the board and the hosts page.
pub(super) fn session_html(s: &Session, now: i64) -> String {
    label_html(&label_of(s, None, now))
}

/// Who wrote a message: the owner and the forge by their names, a registered session by its
/// label, anyone else (a session no longer registered, a bot) by the name it sent with and
/// its handle.
pub(super) fn sender_html(m: &Message, senders: &Senders, now: i64) -> String {
    if m.sender == OWNER || m.sender == FORGE {
        return sender_label(&m.sender);
    }
    match senders.get(&m.sender) {
        Some(s) => label_html(&label_of(s, m.sender_name.as_deref(), now)),
        None => match m.sender_name.as_deref() {
            Some(name) => format!(
                r#"{} <span class="handle">{}</span>"#,
                escape(name),
                escape(&m.sender)
            ),
            None => escape(&m.sender),
        },
    }
}

/// What became of the wish to wake a session, in words for the owner.
fn wake_note(outcome: &str) -> Option<&'static str> {
    Some(match outcome {
        "not_needed" => "Sent. The session is working and reads it at its next step.",
        "requested" => "Sent. The session is idle: its machine was asked to wake it.",
        "waiter" => "Sent. The session is waiting and gets it now.",
        "pending" => "Sent. A wake is already on its way and will carry this message too.",
        "limit" => {
            "Sent, but the session was woken twice this hour already: it reads it when it next works."
        }
        "no_host" => {
            "Sent, but no host daemon answers on its machine: it reads it when it next works."
        }
        _ => return None,
    })
}

/// What is known of a session, one row per fact; a fact that is not known says so. The
/// service records no parent of a subagent, so there is no such row.
fn card_html(s: &Session, l: &Label, claims: &[Claim], now: i64) -> String {
    let claim = claim_of(s.branch.as_deref(), s.worktree.as_deref(), claims);
    let pull_request = match claim {
        Some(c) if c.merged => "merged",
        _ => "none known",
    };
    let issue = match issue_cell(s, claims) {
        cell if cell == "—" => "none".to_string(),
        cell => cell,
    };
    let doing = s
        .activity
        .as_ref()
        .and_then(|a| a.summary(now))
        .unwrap_or_else(|| "nothing reported in the last 10 min".to_string());
    let roles = if s.roles.is_empty() {
        "none".to_string()
    } else {
        s.roles.join(", ")
    };
    let started = format!(
        "{}, {} UTC",
        format_date(s.registered_at),
        format_hm(s.registered_at)
    );
    let rows: [(&str, String); 12] = [
        ("Tool", escape(&l.tool)),
        ("Machine", escape(&l.machine)),
        ("Project", escape(&l.project)),
        ("Branch", escape(&l.branch)),
        ("Pull request", pull_request.to_string()),
        ("Issue", issue),
        (
            "Worktree",
            escape(s.worktree.as_deref().unwrap_or("no worktree")),
        ),
        ("State", escape(&l.state)),
        ("Last signal", escape(&l.signal)),
        ("Doing", escape(&doing)),
        ("Started", escape(&started)),
        ("Roles", escape(&roles)),
    ];
    let mut out = String::from(r#"<dl class="card">"#);
    for (term, value) in rows {
        let _ = write!(out, "<dt>{term}</dt><dd>{value}</dd>");
    }
    out.push_str("</dl>");
    out
}

/// The page of one session: its card, its recent messages (in any topic, and the owner's to
/// it), and a composer for free text to it.
pub fn dm_page(
    nav: &Nav,
    session: &Session,
    messages: &[Message],
    claims: &[Claim],
    woke: Option<&str>,
    now: i64,
) -> String {
    let h = path_escape(&session.handle);
    let l = label_of(session, None, now);
    let note = woke.and_then(wake_note).map_or(String::new(), |t| {
        format!(r#"<p class="paused" role="status">{t}</p>"#)
    });
    let main = format!(
        r##"<header class="topbar"><button id="menu" class="icon" aria-label="Menu">☰</button><div class="title"><span class="crumb">{project}</span><h1>{name}</h1><span class="about" title="{title}">{agent} · {place} · {state} · <span class="handle">{handle}</span></span></div></header>
<div class="cols">
<section class="chat">{note}{card}
<div id="messages" class="feed">{feed}</div>
{composer}
</section>
</div>"##,
        project = escape(&session.project),
        name = escape(&l.name),
        title = escape(&l.title),
        agent = escape(&l.agent),
        place = escape(&l.place),
        state = escape(&l.state),
        handle = escape(&session.handle),
        card = card_html(session, &l, claims, now),
        feed = messages_fragment_with(messages, &senders(std::slice::from_ref(session)), now),
        composer = if session.steward || session.ended(now) {
            r#"<p class="paused" role="status">This session cannot read messages: it has ended or it is a bot.</p>"#.to_string()
        } else {
            format!(
                r#"<form class="composer" method="post" action="/s/{h}/post"><textarea name="text" rows="1" maxlength="{MAX_TEXT_CHARS}" placeholder="Write to {handle}" required></textarea><button type="submit">Send</button></form>"#,
                handle = escape(&session.handle)
            )
        },
    );
    shell(&format!("{} — chappe-bus", l.name), nav, None, "", &main)
}
