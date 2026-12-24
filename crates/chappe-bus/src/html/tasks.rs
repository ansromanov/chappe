//! The task board (ADR 0002): per project, the issues the forge's webhooks told about, each
//! with its state and owner as `tasks::board` decided, and links to the issue and the pull
//! requests that close it (`CHAPPE_FORGE_URL`). It only renders; every text is escaped.

use std::fmt::Write;

use super::{Nav, escape, format_ago, path_escape, shell};
use crate::i18n::t;
use crate::message::format_date;
use crate::stats::WebhookHealth;
use crate::tasks::TasksView;
use crate::tasks::board::{BoardState, OwnerKind, TaskRow};

fn state_badge(s: BoardState) -> String {
    let class = match s {
        BoardState::Stale => "h-broken",
        BoardState::Claimed => "h-ok",
        BoardState::InReview => "h-degraded",
        BoardState::Open | BoardState::Closed => "h-unknown",
    };
    format!(r#"<span class="health {class}">● {}</span>"#, s.label())
}

/// `#N` linked to the forge's page of `repo`, or plain without a forge address.
fn number_link(repo: &str, number: i64, text: &str) -> String {
    let repo = path_escape(repo).replace("%2F", "/");
    match crate::links::issue_url(&repo, number) {
        Some(url) => format!(r#"<a href="{url}">{text}</a>"#),
        None => text.to_string(),
    }
}

fn row_html(out: &mut String, task: &TaskRow, now: i64) {
    let issue = number_link(&task.repo, task.number, &format!("#{}", task.number));
    let pulls: Vec<String> = task
        .pulls
        .iter()
        .map(|n| number_link(&task.repo, *n, &format!("#{n}")))
        .collect();
    let owner = match &task.owner {
        Some(o) => {
            let name = escape(&o.name);
            match o.kind {
                OwnerKind::Session => {
                    format!(r#"<a href="/s/{}">{name}</a>"#, path_escape(&o.name))
                }
                OwnerKind::Claim => format!("{name} ({})", t("claim", "заявка")),
                OwnerKind::Assignee => format!("{name} ({})", t("assigned", "назначена")),
            }
        }
        None => t("nobody", "никто").to_string(),
    };
    let labels = if task.labels.is_empty() {
        String::new()
    } else {
        format!(
            r#" <span class="about">{}</span>"#,
            escape(&task.labels.join(", "))
        )
    };
    let _ = write!(
        out,
        r#"<tr class="{class}"><td>{repo} {issue}</td><td>{title}{labels}</td><td>{state}</td><td>{owner}</td><td>{pulls}</td><td>{ago}</td></tr>"#,
        class = task.state.as_str(),
        repo = escape(&task.repo),
        title = escape(&task.title),
        state = state_badge(task.state),
        pulls = if pulls.is_empty() {
            "—".to_string()
        } else {
            pulls.join(" ")
        },
        ago = format_ago(now - task.updated_at),
    );
}

/// What the board knows, and how to make it know more.
fn status_line(view: &TasksView, deliveries: &[WebhookHealth], now: i64) -> String {
    let setup = t(
        r#"In each repository's webhook (GitHub and Gitea) tick <b>Issues</b> and <b>Pull requests</b>; see <code>docs/forges.md</code>."#,
        r#"В вебхуке каждого репозитория (GitHub и Gitea) включи <b>Issues</b> и <b>Pull requests</b>; см. <code>docs/forges.md</code>."#,
    );
    if !view.receiving {
        return format!(
            r#"<p class="empty">{} <code>CHAPPE_WEBHOOK_SECRET</code> (<code>CHAPPE_WEBHOOK_SECRET_FILE</code>). {setup}</p>"#,
            t(
                "The webhook receivers are off: point each repository's webhook at chappe and set",
                "Приём вебхуков выключен: направь вебхук каждого репозитория в chappe и задай"
            )
        );
    }
    match view.seen_since {
        None => format!(
            r#"<p class="empty">{} {} {setup}</p>"#,
            t("No issue seen yet.", "Задач ещё не было."),
            last_delivery(deliveries, now)
        ),
        Some(since) => format!(
            r#"<p class="noise">{} {}: {}</p>"#,
            t("Seen since", "Видно с"),
            format_date(since),
            t(
                "the board knows an issue once an event of it arrives; older, quiet issues are not on it. The forge stays the record.",
                "доска знает задачу, когда по ней приходит событие; старые тихие задачи сюда не попадают. Главный источник — форж."
            )
        ),
    }
}

/// What the webhooks brought last, for a board that has no issue.
fn last_delivery(deliveries: &[WebhookHealth], now: i64) -> String {
    match deliveries.iter().max_by_key(|d| d.last_at) {
        Some(d) => format!(
            "{}: {} ({}), {}. {}",
            t("Last delivery", "Последняя доставка"),
            escape(&d.repo),
            escape(&d.forge),
            format_ago(now - d.last_at),
            t(
                "Deliveries arrive, but no issue has been kept from them.",
                "Доставки приходят, но задач из них нет."
            )
        ),
        None => t(
            "No delivery in the last 7 days.",
            "За 7 дней доставок не было.",
        )
        .to_string(),
    }
}

/// The board of every project, or of `project` alone.
pub fn tasks_page(
    nav: &Nav,
    view: &TasksView,
    project: Option<&str>,
    deliveries: &[WebhookHealth],
) -> String {
    let mut body = status_line(view, deliveries, view.now);
    if project.is_some() && view.projects.is_empty() && view.seen_since.is_some() {
        let _ = write!(
            body,
            r#"<p class="empty">{}</p>"#,
            t(
                "No issue of this project is on the board.",
                "Задач этого проекта на доске нет."
            )
        );
    }
    for p in &view.projects {
        let _ = write!(
            body,
            r#"<section class="project"><h3><a href="/tasks/{path}">{name}</a></h3><table><thead><tr><th>{issue}</th><th>{title}</th><th>{state}</th><th>{owner}</th><th>{pulls}</th><th>{last}</th></tr></thead><tbody>"#,
            issue = t("Issue", "Задача"),
            title = t("Title", "Название"),
            state = t("State", "Состояние"),
            owner = t("Owner", "Кто взял"),
            pulls = t("Pull requests", "PR"),
            last = t("Last event", "Последнее событие"),
            path = path_escape(&p.project),
            name = escape(&p.project),
        );
        for task in &p.tasks {
            row_html(&mut body, task, view.now);
        }
        body.push_str("</tbody></table></section>");
    }
    let (heading, title) = match project {
        Some(p) => (
            format!("{} · {}", t("Tasks", "Задачи"), escape(p)),
            format!("{} · {} — chappe-bus", t("Tasks", "Задачи"), escape(p)),
        ),
        None => (
            t("Tasks", "Задачи").to_string(),
            format!("{} — chappe-bus", t("Tasks", "Задачи")),
        ),
    };
    let main = format!(
        r#"<header class="topbar"><button id="menu" class="icon" aria-label="{menu}">☰</button><div class="title"><h1>{heading}</h1><span class="about">{about} <a href="/tasks.json">/tasks.json</a></span></div></header>
<div class="scroll">{body}</div>"#,
        menu = t("Menu", "Меню"),
        about = t(
            "the open issues of the forge, who took each and where each stands; read-only, from signed webhooks and claims; the same as JSON at",
            "открытые задачи форжа, кто взял и где каждая; только чтение, из подписанных вебхуков и заявок; то же в JSON:"
        )
    );
    shell(&title, nav, None, "", &main)
}

#[cfg(test)]
mod tests;
