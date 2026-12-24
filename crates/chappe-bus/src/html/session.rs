//! A session on the owner's pages: its one-line label (see [`crate::session_label`], which
//! decides the words; this only escapes and lays them out), the line of the sender of a
//! message, and the session's own page, its card.

use super::*;
use crate::i18n::{ru, t};
use crate::registry::STEWARD;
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
    label_with(
        l,
        &format!(r#"<span class="handle">{}</span>"#, escape(&l.handle)),
    )
}

/// The same line with the handle as a link to the page of the session, for the feed.
fn linked_label_html(l: &Label) -> String {
    let link = format!(
        r#"<a class="handle" href="/s/{}">{}</a>"#,
        path_escape(&l.handle),
        escape(&l.handle)
    );
    label_with(l, &link)
}

fn label_with(l: &Label, handle: &str) -> String {
    format!(
        r#"<span class="slabel" title="{title}"><span class="sname{built}">{name}</span> · <span class="sagent">{agent}</span> · <span class="splace">{place}</span> {handle}</span>"#,
        title = escape(&l.title),
        built = if l.built { " built" } else { "" },
        name = escape(&l.name),
        agent = escape(&l.agent),
        place = escape(&l.place),
    )
}

/// A steward is one identity, whatever handle it has now: its name and role, and the
/// machine when it is registered. Its handle changes with every registration, so it is not shown.
fn steward_html(name: Option<&str>, agent: Option<&str>) -> String {
    let name = name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or(STEWARD);
    let agent = agent.map_or(String::new(), |a| {
        format!(r#" · <span class="sagent">{}</span>"#, escape(a))
    });
    format!(
        r#"<span class="slabel steward"><span class="sname">{} ({})</span>{agent}</span>"#,
        escape(name),
        t("steward", "бот")
    )
}

/// The label of a session of the registry, for the people list and the hosts page.
pub(super) fn session_html(s: &Session, now: i64) -> String {
    label_html(&label_of(s, None, now))
}

/// Who wrote a message: the owner and the forge by their names, a registered session by its
/// label, anyone else (a session no longer registered, a bot) by the name it sent with and
/// its handle.
pub(super) fn sender_html(m: &Message, senders: &Senders, now: i64) -> String {
    if m.sender == OWNER || is_service(&m.sender) {
        return sender_label(&m.sender);
    }
    match senders.get(&m.sender) {
        Some(s) if s.steward => steward_html(
            s.name.as_deref().or(m.sender_name.as_deref()),
            Some(&s.agent()),
        ),
        Some(s) => linked_label_html(&label_of(s, m.sender_name.as_deref(), now)),
        // A steward that has registered again since: its old handle is `steward-…`.
        None if m.sender.starts_with(&format!("{STEWARD}-")) => {
            steward_html(m.sender_name.as_deref(), None)
        }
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

/// Who a message is for, by name. A session is its label; `branch:<project>/<branch>` is
/// what the bus did with it when it was sent, as stored with the message (#228): the session
/// that worked on the branch then, or nobody, and then the developers, a session of the same
/// issue, the coordinator, the branch's last session, or the owner. Anything else (`@role`,
/// `project:<name>`) is shown as it was addressed, with the branch a notice queued for the
/// coordinator was meant for. A message stored before routes were kept is read the old way
/// ([`legacy_meant_for`]).
pub(super) fn target_html(m: &Message, senders: &Senders, now: i64) -> String {
    use crate::messaging::BranchRoute;
    let Some(target) = m.target.as_deref() else {
        return String::new();
    };
    let to = |inner: String| format!(r#" <span class="to">→ {inner}</span>"#);
    let session = |handle: &str| match senders.get(handle) {
        Some(s) => linked_label_html(&label_of(s, None, now)),
        None => escape(handle),
    };
    let meant = m
        .meant_for
        .as_deref()
        .and_then(|a| a.strip_prefix("branch:"));
    if target == "owner" {
        let place = match m.route {
            Some(BranchRoute::Owner) => meant,
            Some(_) => None,
            None => legacy_meant_for(&m.text),
        };
        return to(match place {
            Some(place) => {
                if ru() {
                    format!("владелец (на {} сейчас никто не работает)", escape(place))
                } else {
                    format!("the owner (nobody works on {} now)", escape(place))
                }
            }
            None => t("the owner", "владелец").to_string(),
        });
    }
    if target == "all" {
        return to(t("everyone", "все").to_string());
    }
    if let Some(addressed) = target.strip_prefix("branch:") {
        let place = escape(meant.unwrap_or(addressed));
        let receiver = m.to_handle.as_deref().map(session);
        return to(match (m.route, receiver) {
            (Some(BranchRoute::Session), Some(r)) => {
                format!("{} {place}: {r}", t("whoever works on", "кто работает на"))
            }
            (Some(BranchRoute::Session), None) => {
                format!("{} {place}", t("whoever works on", "кто работает на"))
            }
            (Some(BranchRoute::Developers), _) => {
                format!(
                    "{place}: {}",
                    t(
                        "nobody now — offered to developers",
                        "сейчас никого — предложено разработчикам"
                    )
                )
            }
            (Some(BranchRoute::Issue), Some(r)) => {
                format!(
                    "{place}: {}: {r}",
                    t(
                        "nobody now — sent to the same issue",
                        "сейчас никого — отправлено по той же задаче"
                    )
                )
            }
            (Some(BranchRoute::Coordinator), Some(r)) => {
                format!(
                    "{place}: {}: {r}",
                    t(
                        "nobody now — sent to the coordinator",
                        "сейчас никого — отправлено координатору"
                    )
                )
            }
            (Some(BranchRoute::Dormant), Some(r)) => {
                format!(
                    "{place}: {}: {r}",
                    t(
                        "nobody now — kept for its last session",
                        "сейчас никого — ждёт последнюю сессию ветки"
                    )
                )
            }
            (None, _) => match live_on(addressed, senders, now) {
                Some(s) => format!(
                    "{} {place}: {}",
                    t("whoever works on", "кто работает на"),
                    linked_label_html(&label_of(s, None, now))
                ),
                None if m.text.contains("Offered to the developers of") => {
                    format!(
                        "{place}: {}",
                        t(
                            "nobody now — offered to developers",
                            "сейчас никого — предложено разработчикам"
                        )
                    )
                }
                None => format!("{place}: {}", t("nobody now", "сейчас никого")),
            },
            _ => format!("{place}: {}", t("nobody now", "сейчас никого")),
        });
    }
    if let (Some(BranchRoute::Queued), Some(place)) = (m.route, meant) {
        let note = if ru() {
            format!("(на {} сейчас никто не работает)", escape(place))
        } else {
            format!("(nobody works on {} now)", escape(place))
        };
        return to(format!("{} {note}", escape(target)));
    }
    match senders.get(target) {
        Some(s) => to(linked_label_html(&label_of(s, None, now))),
        None => to(escape(target)),
    }
}

/// The branch a message to the owner was meant for, read from its text: only for a message
/// stored before routes were kept with it (#228). Retention deletes those within days.
fn legacy_meant_for(text: &str) -> Option<&str> {
    text.lines().find_map(|l| {
        l.strip_prefix("Meant for: branch:")?
            .strip_suffix(", where nobody works now")
    })
}

/// The session that works on `place` (`<project>/<branch>`) now, the latest signal first.
fn live_on<'a>(place: &str, senders: &'a Senders, now: i64) -> Option<&'a Session> {
    senders
        .values()
        .filter(|s| !s.steward && !s.ended(now))
        .filter(|s| {
            place
                .split_once('/')
                .is_some_and(|(p, b)| s.project == p && s.branch.as_deref() == Some(b))
        })
        .max_by_key(|s| s.last_seen)
}

/// What became of the wish to wake a session, in words for the owner.
fn wake_note(outcome: &str) -> Option<&'static str> {
    Some(match outcome {
        "not_needed" => t(
            "Sent. The session is working and reads it at its next step.",
            "Отправлено. Сессия работает и прочитает на следующем шаге.",
        ),
        "requested" => t(
            "Sent. The session is idle: its machine was asked to wake it.",
            "Отправлено. Сессия свободна: машину попросили её разбудить.",
        ),
        "waiter" => t(
            "Sent. The session is waiting and gets it now.",
            "Отправлено. Сессия ждёт и получит сейчас.",
        ),
        "pending" => t(
            "Sent. A wake is already on its way and will carry this message too.",
            "Отправлено. Пробуждение уже идёт и принесёт и это сообщение.",
        ),
        "limit" => t(
            "Sent, but the session was woken twice this hour already: it reads it when it next works.",
            "Отправлено, но сессию уже дважды будили за час: прочитает, когда снова заработает.",
        ),
        "no_host" => t(
            "Sent, but no host daemon answers on its machine: it reads it when it next works.",
            "Отправлено, но на машине не отвечает служба: прочитает, когда снова заработает.",
        ),
        _ => return None,
    })
}

/// What is known of a session, one row per fact; a fact that is not known says so. The
/// service records no parent of a subagent, so there is no such row.
fn card_html(s: &Session, l: &Label, claims: &[Claim], now: i64) -> String {
    let claim = claim_of(s.branch.as_deref(), s.worktree.as_deref(), claims);
    let pull_request = match claim {
        Some(c) if c.merged => t("merged", "влит"),
        _ => t("none known", "не известен"),
    };
    let issue = match issue_cell(s, claims) {
        cell if cell == "—" => t("none", "нет").to_string(),
        cell => cell,
    };
    let doing = s
        .activity
        .as_ref()
        .and_then(|a| a.summary(now))
        .unwrap_or_else(|| {
            t(
                "nothing reported in the last 10 min",
                "за 10 минут ничего не сообщено",
            )
            .to_string()
        });
    let roles = if s.roles.is_empty() {
        t("none", "нет").to_string()
    } else {
        s.roles.join(", ")
    };
    let started = format!(
        "{}, {} UTC",
        format_date(s.registered_at),
        format_hm(s.registered_at)
    );
    let rows: [(&str, String); 12] = [
        (t("Tool", "Инструмент"), escape(&l.tool)),
        (t("Machine", "Машина"), escape(&l.machine)),
        (t("Project", "Проект"), escape(&l.project)),
        (t("Branch", "Ветка"), escape(&l.branch)),
        (t("Pull request", "PR"), pull_request.to_string()),
        (t("Issue", "Задача"), issue),
        (
            t("Worktree", "Рабочая копия"),
            escape(s.worktree.as_deref().unwrap_or(t("no worktree", "нет"))),
        ),
        (t("State", "Состояние"), escape(&l.state)),
        (t("Last signal", "Последний сигнал"), escape(&l.signal)),
        (t("Doing", "Делает"), escape(&doing)),
        (t("Started", "Начата"), escape(&started)),
        (t("Roles", "Роли"), escape(&roles)),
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
        r##"<header class="topbar"><button id="menu" class="icon" aria-label="{menu}">☰</button><div class="title"><span class="crumb">{project}</span><h1>{name}</h1><span class="about" title="{title}">{agent} · {place} · {state} · <span class="handle">{handle}</span></span></div></header>
<div class="cols">
<section class="chat">{note}{card}
<div id="messages" class="feed">{feed}</div>
{composer}
</section>
</div>"##,
        menu = t("Menu", "Меню"),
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
            format!(
                r#"<p class="paused" role="status">{}</p>"#,
                t(
                    "This session cannot read messages: it has ended or it is a bot.",
                    "Эта сессия не читает сообщения: она завершена или это бот."
                )
            )
        } else {
            format!(
                r#"<form class="composer" method="post" action="/s/{h}/post"><textarea name="text" rows="1" maxlength="{MAX_TEXT_CHARS}" placeholder="{write} {handle}" required></textarea><button type="submit">{send}</button></form>"#,
                write = t("Write to", "Написать"),
                send = t("Send", "Отправить"),
                handle = escape(&session.handle)
            )
        },
    );
    shell(&format!("{} — chappe-bus", l.name), nav, None, "", &main)
}
