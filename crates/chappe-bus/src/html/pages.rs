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

fn secs(v: Option<i64>) -> String {
    v.map_or("–".to_string(), format_ago)
}

fn table(head: &[&str], rows: Vec<Vec<String>>) -> String {
    if rows.is_empty() {
        return r#"<p class="empty">Nothing yet.</p>"#.to_string();
    }
    let mut out = String::from(r#"<table class="stats"><thead><tr>"#);
    for h in head {
        let _ = write!(out, "<th>{}</th>", escape(h));
    }
    out.push_str("</tr></thead><tbody>");
    for row in rows {
        out.push_str("<tr>");
        for cell in row {
            let _ = write!(out, "<td>{}</td>", escape(&cell));
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table>");
    out
}

fn period_html(title: &str, p: &crate::stats::Period) -> String {
    let answered = if p.asks == 0 {
        "no asks".to_string()
    } else {
        format!(
            "{} of {} answered ({}%), {} expired",
            p.answered,
            p.asks,
            p.answered * 100 / p.asks,
            p.expired
        )
    };
    let latency = |l: &crate::stats::Latency| {
        format!(
            "{} · median {} · 95th {}",
            l.count,
            secs(l.median),
            secs(l.p95)
        )
    };
    format!(
        "<h2>{title}</h2><h3>Messages</h3>{messages}<h3>Time</h3><p>Deliveries: {deliveries}</p><p>Answers: {answers}</p><p>Asks: {answered}</p><h3>Rules hit</h3>{rules}<h3>Busiest topics</h3>{topics}",
        messages = table(
            &["Project", "Kind", "Messages"],
            p.messages
                .iter()
                .map(|m| vec![m.project.clone(), m.kind.clone(), m.count.to_string()])
                .collect()
        ),
        deliveries = escape(&latency(&p.deliveries)),
        answers = escape(&latency(&p.answers)),
        answered = escape(&answered),
        rules = table(
            &["Reason", "Refused"],
            p.rejections
                .iter()
                .map(|(r, n)| vec![r.clone(), n.to_string()])
                .collect()
        ),
        topics = table(
            &["Topic", "Messages"],
            p.topics
                .iter()
                .map(|t| vec![format!("{}/{}", t.project, t.topic), t.count.to_string()])
                .collect()
        ),
    )
}

/// The numbers of the service: today, the week, and what is kept for them. No handle is shown.
pub fn stats_page(nav: &Nav, s: &crate::stats::Stats, now: i64) -> String {
    let webhooks = table(
        &["Repository", "Forge", "Last delivery", "Ok", "Failed"],
        s.webhooks
            .iter()
            .map(|w| {
                vec![
                    w.repo.clone(),
                    w.forge.clone(),
                    format!("{} ago", format_ago(now - w.last_at)),
                    w.ok.to_string(),
                    w.failed.to_string(),
                ]
            })
            .collect(),
    );
    let wakes = table(
        &["Machine", "Outcome", "Wakes"],
        s.wakes
            .iter()
            .map(|w| vec![w.machine.clone(), w.outcome.clone(), w.count.to_string()])
            .collect(),
    );
    let pairs = table(
        &["From", "To", "Messages"],
        s.pairs
            .iter()
            .map(|p| vec![p.from.clone(), p.to.clone(), p.count.to_string()])
            .collect(),
    );
    let main = format!(
        r#"<header class="topbar"><button id="menu" class="icon" aria-label="Menu">☰</button><div class="title"><h1>Stats</h1><span class="about">read from the database; the last 24 hours and 7 days</span></div></header>
<div class="scroll">{today}{week}<h2>Webhooks</h2><p class="about">Last 7 days, per repository.</p>{webhooks}<h2>Wakes</h2><p class="about">Last 7 days, per machine.</p>{wakes}<h2>Who talks to whom</h2><p class="about">Last 7 days, by tool.</p>{pairs}</div>"#,
        today = period_html("Today", &s.today),
        week = period_html("Last 7 days", &s.week),
    );
    shell("Stats — chappe-bus", nav, None, "", &main)
}
