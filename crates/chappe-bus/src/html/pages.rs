//! The pages of the owner that are not the feed of a topic: a thread, the notifications and
//! the refusal page. The page of a session is in `session.rs`.

use super::*;
use crate::i18n::t;

/// A thread: the first message, the replies of the owner, a composer while it is open, and
/// the buttons that change its state.
pub fn thread_page(
    nav: &Nav,
    thread: &crate::messaging::Thread,
    approval: Option<&crate::messaging::Approval>,
    senders: &Senders,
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
            state_button("closed", t("Close", "Закрыть"))
                + &state_button("archived", t("Archive", "В архив")),
            format!(
                r#"<form class="composer" method="post" action="/t/{id}/reply"><textarea name="text" rows="1" maxlength="{MAX_TEXT_CHARS}" placeholder="{to} {who}" required></textarea><button type="submit">{reply}</button></form>"#,
                to = t("Reply to", "Ответить"),
                reply = t("Reply", "Ответить"),
                who = escape(&thread.root.sender)
            ),
        ),
        other => (
            format!(
                r#"<p class="paused" role="status">{} {}.</p>"#,
                t("This thread is", "Ветка"),
                thread_word(other)
            ),
            state_button("open", t("Open again", "Открыть снова")),
            String::new(),
        ),
    };
    let main = format!(
        r##"<header class="topbar"><button id="menu" class="icon" aria-label="{menu}">☰</button><div class="title"><span class="crumb">{project}/{topic}</span><h1>{thread_word} #{id}</h1><span class="about">{state}</span></div><div class="actions">{buttons}</div></header>
<div class="cols">
<section class="chat">{note}{card}
<div id="messages" class="feed">{feed}</div>
{composer}
</section>
</div>"##,
        project = escape(&thread.root.project),
        topic = escape(&thread.root.topic),
        menu = t("Menu", "Меню"),
        thread_word = t("Thread", "Ветка"),
        state = thread_word(thread.state),
        feed = messages_fragment_with(&all, senders, now),
    );
    shell(
        &format!("{} #{id} — chappe-bus", t("Thread", "Ветка")),
        nav,
        None,
        "",
        &main,
    )
}

/// The decision on an approval request: two buttons while it waits, the outcome after.
fn approval_card(a: &crate::messaging::Approval, now: i64) -> String {
    use crate::messaging::ApprovalState;
    let what = format!(
        "{} {} {}",
        escape(&a.handle),
        t("wants to", "хочет:"),
        escape(&a.summary())
    );
    match a.state {
        ApprovalState::Pending => {
            let button = |value: &str, label: &str| {
                format!(
                    r#"<form method="post" action="/t/{id}/decide"><input type="hidden" name="decision" value="{value}"><button type="submit">{label}</button></form>"#,
                    id = a.id
                )
            };
            format!(
                r#"<div class="approval pending" role="group" aria-label="{label}"><p>{what}. {expires} {left}. {signal}</p><div class="buttons">{approve}{deny}</div></div>"#,
                label = t("Approval request", "Запрос разрешения"),
                expires = t("Expires in", "Истекает через"),
                signal = t(
                    "Approving is a signal to the agent for this action, target and commit, once; chappe executes nothing.",
                    "Разрешение — это сигнал агенту на это действие, цель и коммит, один раз; chappe ничего не выполняет."
                ),
                left = format_duration(a.expires_at - now),
                approve = button("approve", t("Approve", "Разрешить")),
                deny = button("deny", t("Deny", "Отклонить")),
            )
        }
        other => format!(
            r#"<div class="approval {state}"><p>{what}: {state}.</p></div>"#,
            state = approval_word(other)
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
        format!(
            r#"<p class="empty">{}</p>"#,
            t("Nothing needs you now.", "Сейчас от тебя ничего не нужно.")
        )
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
        r#"<header class="topbar"><button id="menu" class="icon" aria-label="{menu}">☰</button><div class="title"><h1>{title}</h1><span class="about">{about}</span></div></header>
<div class="scroll">{list}</div>"#,
        menu = t("Menu", "Меню"),
        title = t("Notifications", "Уведомления"),
        about = t("only what needs you", "Только то, что ждёт тебя")
    );
    shell(
        &format!("{} — chappe-bus", t("Notifications", "Уведомления")),
        nav,
        None,
        "",
        &main,
    )
}

pub fn error_page(nav: &Nav, title: &str, reason: &str, back: &str) -> String {
    let main = format!(
        r#"<header class="topbar"><button id="menu" class="icon" aria-label="{}">☰</button><div class="title"><h1>{}</h1></div></header><div class="scroll"><p>{}</p><p><a href="{}">{}</a></p></div>"#,
        t("Menu", "Меню"),
        escape(title),
        escape(reason),
        escape(back),
        t("Back", "Назад"),
    );
    shell(title, nav, None, "", &main)
}

fn thread_word(state: crate::messaging::ThreadState) -> &'static str {
    use crate::messaging::ThreadState;
    match state {
        ThreadState::Open => t("open", "открыта"),
        ThreadState::Closed => t("closed", "закрыта"),
        ThreadState::Archived => t("archived", "в архиве"),
    }
}

fn approval_word(state: crate::messaging::ApprovalState) -> &'static str {
    use crate::messaging::ApprovalState;
    match state {
        ApprovalState::Pending => t("pending", "ждёт"),
        ApprovalState::Approved => t("approved", "разрешено"),
        ApprovalState::Denied => t("denied", "отклонено"),
        ApprovalState::Expired => t("expired", "истекло"),
    }
}
