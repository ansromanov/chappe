//! The pages of the owner that are not the feed of a topic: a session, a thread, the
//! notifications and the refusal page.

use super::*;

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

/// The conversation of the owner with one session, and a composer for free text to it.
pub fn dm_page(
    nav: &Nav,
    session: &Session,
    messages: &[Message],
    woke: Option<&str>,
    now: i64,
) -> String {
    let h = path_escape(&session.handle);
    let note = woke.and_then(wake_note).map_or(String::new(), |t| {
        format!(r#"<p class="paused" role="status">{t}</p>"#)
    });
    let main = format!(
        r##"<header class="topbar"><button id="menu" class="icon" aria-label="Menu">☰</button><div class="title"><span class="crumb">{project}</span><h1>{handle}</h1><span class="about">{state} · {agent} · {roles}</span></div></header>
<div class="cols">
<section class="chat">{note}
<div id="messages" class="feed">{feed}</div>
{composer}
</section>
</div>"##,
        project = escape(&session.project),
        handle = escape(&session.handle),
        state = session.state(now).as_str(),
        agent = escape(&session.agent()),
        roles = escape(&session.roles.join(", ")),
        feed = messages_fragment(messages, now),
        composer = if session.steward || session.ended(now) {
            r#"<p class="paused" role="status">This session cannot read messages: it has ended or it is a bot.</p>"#.to_string()
        } else {
            format!(
                r#"<form class="composer" method="post" action="/s/{h}/post"><textarea name="text" rows="1" maxlength="{MAX_TEXT_CHARS}" placeholder="Write to {handle}" required></textarea><button type="submit">Send</button></form>"#,
                handle = escape(&session.handle)
            )
        },
    );
    shell(
        &format!("{} — chappe-bus", session.handle),
        nav,
        None,
        "",
        &main,
    )
}

/// A thread: the first message, the replies of the owner, a composer while it is open, and
/// the buttons that change its state.
pub fn thread_page(
    nav: &Nav,
    thread: &crate::messaging::Thread,
    approval: Option<&crate::messaging::Approval>,
    now: i64,
) -> String {
    use crate::messaging::ThreadState;
    let id = thread.root.id;
    let mut all = vec![thread.root.clone()];
    all.extend(thread.replies.iter().cloned());
    let state_button = |to: &str, label: &str| {
        format!(
            r#"<form method="post" action="/t/{id}/state"><input type="hidden" name="state" value="{to}"><button type="submit">{label}</button></form>"#
        )
    };
    let card = approval.map_or(String::new(), |a| approval_card(a, now));
    let (note, buttons, composer) = match thread.state {
        ThreadState::Open => (
            String::new(),
            state_button("closed", "Close") + &state_button("archived", "Archive"),
            format!(
                r#"<form class="composer" method="post" action="/t/{id}/reply"><textarea name="text" rows="1" maxlength="{MAX_TEXT_CHARS}" placeholder="Reply to {who}" required></textarea><button type="submit">Reply</button></form>"#,
                who = escape(&thread.root.sender)
            ),
        ),
        other => (
            format!(
                r#"<p class="paused" role="status">This thread is {}.</p>"#,
                other.as_str()
            ),
            state_button("open", "Open again"),
            String::new(),
        ),
    };
    let main = format!(
        r##"<header class="topbar"><button id="menu" class="icon" aria-label="Menu">☰</button><div class="title"><span class="crumb">{project}/{topic}</span><h1>Thread #{id}</h1><span class="about">{state}</span></div><div class="actions">{buttons}</div></header>
<div class="cols">
<section class="chat">{note}{card}
<div id="messages" class="feed">{feed}</div>
{composer}
</section>
</div>"##,
        project = escape(&thread.root.project),
        topic = escape(&thread.root.topic),
        state = thread.state.as_str(),
        feed = messages_fragment(&all, now),
    );
    shell(&format!("Thread #{id} — chappe-bus"), nav, None, "", &main)
}

/// The decision on an approval request: two buttons while it waits, the outcome after.
fn approval_card(a: &crate::messaging::Approval, now: i64) -> String {
    use crate::messaging::ApprovalState;
    let what = format!("{} wants to {}", escape(&a.handle), escape(&a.summary()));
    match a.state {
        ApprovalState::Pending => {
            let button = |value: &str, label: &str| {
                format!(
                    r#"<form method="post" action="/t/{id}/decide"><input type="hidden" name="decision" value="{value}"><button type="submit">{label}</button></form>"#,
                    id = a.id
                )
            };
            format!(
                r#"<div class="approval pending" role="group" aria-label="Approval request"><p>{what}. Expires in {left}. Approving is a signal to the agent for this action, target and commit, once; chappe executes nothing.</p><div class="buttons">{approve}{deny}</div></div>"#,
                left = format_ago((a.expires_at - now).max(0)),
                approve = button("approve", "Approve"),
                deny = button("deny", "Deny"),
            )
        }
        other => format!(
            r#"<div class="approval {state}"><p>{what}: {state}.</p></div>"#,
            state = other.as_str()
        ),
    }
}

/// The list of what needs the owner. `items` are as the store lists them, before they are marked seen.
pub fn notifications_page(
    nav: &Nav,
    items: &[crate::notifications::Notification],
    now: i64,
) -> String {
    let list = if items.is_empty() {
        r#"<p class="empty">Nothing needs you now.</p>"#.to_string()
    } else {
        let mut out = String::from(r#"<ul class="notes">"#);
        for n in items {
            let _ = write!(
                out,
                r#"<li class="{class}"><a href="{link}">{text}</a> <time>{ago}</time></li>"#,
                class = if n.seen { "seen" } else { "new" },
                link = escape(&n.link),
                text = escape(&n.text),
                ago = format_ago(now - n.at),
            );
        }
        out.push_str("</ul>");
        out
    };
    let main = format!(
        r#"<header class="topbar"><button id="menu" class="icon" aria-label="Menu">☰</button><div class="title"><h1>Notifications</h1><span class="about">only what needs you</span></div></header>
<div class="scroll">{list}</div>"#
    );
    shell("Notifications — chappe-bus", nav, None, "", &main)
}

pub fn error_page(nav: &Nav, title: &str, reason: &str, back: &str) -> String {
    let main = format!(
        r#"<header class="topbar"><button id="menu" class="icon" aria-label="Menu">☰</button><div class="title"><h1>{}</h1></div></header><div class="scroll"><p>{}</p><p><a href="{}">Back</a></p></div>"#,
        escape(title),
        escape(reason),
        escape(back),
    );
    shell(title, nav, None, "", &main)
}
