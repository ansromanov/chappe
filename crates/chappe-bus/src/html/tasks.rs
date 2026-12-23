//! The task board (ADR 0002): per project, the issues the forge's webhooks told about, each
//! with its state and owner as `tasks::board` decided, and links to the issue and the pull
//! requests that close it (`CHAPPE_FORGE_URL`). It only renders; every text is escaped.

use std::fmt::Write;

use super::{Nav, escape, format_ago, path_escape, shell};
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

fn row_html(out: &mut String, t: &TaskRow, now: i64) {
    let issue = number_link(&t.repo, t.number, &format!("#{}", t.number));
    let pulls: Vec<String> = t
        .pulls
        .iter()
        .map(|n| number_link(&t.repo, *n, &format!("#{n}")))
        .collect();
    let owner = match &t.owner {
        Some(o) => {
            let name = escape(&o.name);
            match o.kind {
                OwnerKind::Session => {
                    format!(r#"<a href="/s/{}">{name}</a>"#, path_escape(&o.name))
                }
                OwnerKind::Claim => format!("{name} (claim)"),
                OwnerKind::Assignee => format!("{name} (assigned)"),
            }
        }
        None => "nobody".to_string(),
    };
    let labels = if t.labels.is_empty() {
        String::new()
    } else {
        format!(
            r#" <span class="about">{}</span>"#,
            escape(&t.labels.join(", "))
        )
    };
    let _ = write!(
        out,
        r#"<tr class="{class}"><td>{repo} {issue}</td><td>{title}{labels}</td><td>{state}</td><td>{owner}</td><td>{pulls}</td><td>{ago}</td></tr>"#,
        class = t.state.as_str(),
        repo = escape(&t.repo),
        title = escape(&t.title),
        state = state_badge(t.state),
        pulls = if pulls.is_empty() {
            "—".to_string()
        } else {
            pulls.join(" ")
        },
        ago = format_ago(now - t.updated_at),
    );
}

/// What the board knows, and how to make it know more.
fn status_line(view: &TasksView, deliveries: &[WebhookHealth], now: i64) -> String {
    let setup = r#"In each repository's webhook (GitHub and Gitea) tick <b>Issues</b> and <b>Pull requests</b>; see <code>docs/forges.md</code>."#;
    if !view.receiving {
        return format!(
            r#"<p class="empty">The webhook receivers are off: set <code>CHAPPE_WEBHOOK_SECRET</code> (or <code>CHAPPE_WEBHOOK_SECRET_FILE</code>) and point each repository's webhook at chappe. {setup}</p>"#
        );
    }
    match view.seen_since {
        None => format!(
            r#"<p class="empty">No issue seen yet. {} {setup}</p>"#,
            last_delivery(deliveries, now)
        ),
        Some(since) => format!(
            r#"<p class="noise">Seen since {}: the board knows an issue once an event of it arrives; older, quiet issues are not on it. The forge stays the record.</p>"#,
            format_date(since)
        ),
    }
}

/// What the webhooks brought last, for a board that has no issue.
fn last_delivery(deliveries: &[WebhookHealth], now: i64) -> String {
    match deliveries.iter().max_by_key(|d| d.last_at) {
        Some(d) => format!(
            "Last delivery: {} ({}), {}. Deliveries arrive, but no issue has been kept from them.",
            escape(&d.repo),
            escape(&d.forge),
            format_ago(now - d.last_at)
        ),
        None => "No delivery in the last 7 days.".to_string(),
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
        body.push_str(r#"<p class="empty">No issue of this project is on the board.</p>"#);
    }
    for p in &view.projects {
        let _ = write!(
            body,
            r#"<section class="project"><h3><a href="/tasks/{path}">{name}</a></h3><table><thead><tr><th>Issue</th><th>Title</th><th>State</th><th>Owner</th><th>Pull requests</th><th>Last event</th></tr></thead><tbody>"#,
            path = path_escape(&p.project),
            name = escape(&p.project),
        );
        for t in &p.tasks {
            row_html(&mut body, t, view.now);
        }
        body.push_str("</tbody></table></section>");
    }
    let (heading, title) = match project {
        Some(p) => (
            format!(r#"Tasks · {}"#, escape(p)),
            format!("Tasks · {} — chappe-bus", escape(p)),
        ),
        None => ("Tasks".to_string(), "Tasks — chappe-bus".to_string()),
    };
    let main = format!(
        r#"<header class="topbar"><button id="menu" class="icon" aria-label="Menu">☰</button><div class="title"><h1>{heading}</h1><span class="about">the open issues of the forge, who took each and where each stands; read-only, from signed webhooks and claims; the same as JSON at <a href="/tasks.json">/tasks.json</a></span></div></header>
<div class="scroll">{body}</div>"#
    );
    shell(&title, nav, None, "", &main)
}

#[cfg(test)]
mod tests;
