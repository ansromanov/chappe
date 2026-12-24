//! The Hosts page (ADR 0005): a summary of what needs action, then each machine with its
//! actions, its host daemon, the checks the daemon reported, and per harness its state, the
//! reasons, the notes and the connected sessions. It only renders the decisions of
//! `hosts::health` and `hosts::actions`. Health is green, amber or red by class; every text is
//! escaped. No token is ever shown: the view has none.

use std::fmt::Write;

use super::{Nav, escape, format_ago, shell};
use crate::hosts::actions::{HarnessState, Summary, check_result};
use crate::hosts::health::{DaemonStatus, HarnessRow, Health, HostRow};
use crate::hosts::{HostsView, UnusedHook};
use crate::i18n::{ru, t};
use crate::session_label::{Facts, label};

fn health_badge(h: Health) -> &'static str {
    match h {
        Health::Ok => t(
            r#"<span class="health h-ok">● ok</span>"#,
            r#"<span class="health h-ok">● в порядке</span>"#,
        ),
        Health::Unknown => t(
            r#"<span class="health h-unknown">● unknown</span>"#,
            r#"<span class="health h-unknown">● неизвестно</span>"#,
        ),
        Health::Degraded => t(
            r#"<span class="health h-degraded">● degraded</span>"#,
            r#"<span class="health h-degraded">● хуже обычного</span>"#,
        ),
        Health::Broken => t(
            r#"<span class="health h-broken">● broken</span>"#,
            r#"<span class="health h-broken">● сломано</span>"#,
        ),
    }
}

fn state_badge(s: HarnessState) -> &'static str {
    match s {
        HarnessState::Ok => t(
            r#"<span class="health h-ok">● ok</span>"#,
            r#"<span class="health h-ok">● в порядке</span>"#,
        ),
        HarnessState::NotUsed => t(
            r#"<span class="health h-unknown">○ not used</span>"#,
            r#"<span class="health h-unknown">○ не используется</span>"#,
        ),
        HarnessState::Broken => t(
            r#"<span class="health h-broken">● broken</span>"#,
            r#"<span class="health h-broken">● сломано</span>"#,
        ),
    }
}

fn ago(now: i64, at: Option<i64>) -> String {
    at.map_or_else(
        || crate::i18n::t("never", "никогда").to_string(),
        |at| format_ago(now - at),
    )
}

fn yes_no(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => t("yes", "да"),
        Some(false) => t("no", "нет"),
        None => "–",
    }
}

fn list<'a>(out: &mut String, class: &str, items: impl IntoIterator<Item = &'a String>) {
    let mut items = items.into_iter().peekable();
    if items.peek().is_none() {
        return;
    }
    let _ = write!(out, r#"<ul class="{class}">"#);
    for r in items {
        let _ = write!(out, "<li>{}</li>", escape(r));
    }
    out.push_str("</ul>");
}

fn daemon_line(h: &HostRow, now: i64) -> String {
    if h.never_joined {
        return t(
            "Host daemon: never joined, no token and no signal yet",
            "Служба: ни разу не подключалась, нет ни токена, ни сигнала",
        )
        .into();
    }
    let d = &h.daemon;
    let status = match d.status {
        DaemonStatus::Online => format!(
            "{} {}",
            t("online, asked for work", "на связи, спрашивала работу"),
            ago(now, d.last_poll)
        ),
        DaemonStatus::Stale => format!(
            "{} {}",
            t("stale since", "молчит, последний раз"),
            ago(now, d.last_poll)
        ),
        DaemonStatus::Never => t("never seen", "ни разу не отвечала").into(),
        DaemonStatus::None => t("no host daemon token", "нет токена службы").into(),
    };
    let build = match (&d.version, &d.os) {
        (Some(v), Some(os)) => format!(
            "; chappe-host {v} {} {os}, {} {}",
            t("on", "на"),
            t("reported", "отчёт"),
            ago(now, d.reported_at)
        ),
        _ if matches!(d.status, DaemonStatus::Online | DaemonStatus::Stale) => t(
            "; version: unknown (too old to report)",
            "; версия неизвестна (слишком старая)",
        )
        .into(),
        _ => String::new(),
    };
    escape(&format!("{}: {status}{build}", t("Host daemon", "Служба")))
}

fn harness_html(out: &mut String, machine: &str, h: &HarnessRow, now: i64) {
    let wake = h.last_wake.as_ref().map_or("–".to_string(), |w| {
        format!("{} {}", wake_word(w.result), format_ago(now - w.at))
    });
    let _ = write!(
        out,
        r#"<h3>{tool} {badge}</h3><p class="about">{token_w}: {token} · {served_w}: {served} · {binary_w}: {binary} · {signal_w}: {signal} · {wake_w}: {wake}</p>"#,
        token_w = t("token", "токен"),
        served_w = t("served by the daemon", "служба будит"),
        binary_w = t("command found", "команда найдена"),
        signal_w = t("last signal", "последний сигнал"),
        wake_w = t("last wake", "последнее пробуждение"),
        tool = escape(&h.tool),
        badge = state_badge(h.state),
        token = if h.token {
            t("yes", "да")
        } else {
            t("no", "нет")
        },
        served = yes_no(h.served),
        binary = yes_no(h.binary_found),
        signal = escape(&ago(now, h.last_signal)),
        wake = escape(&wake),
    );
    // A harness with a fault has its action in the summary; only what is unknown is said here.
    if h.health <= Health::Unknown {
        list(out, "reasons", &h.reasons);
    }
    list(out, "notes", &h.notes);
    if h.sessions.is_empty() {
        return;
    }
    let _ = write!(
        out,
        r#"<table class="stats"><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>"#,
        t("Session", "Сессия"),
        t("Project", "Проект"),
        t("Branch", "Ветка"),
        t("State", "Состояние"),
        t("Last signal", "Последний сигнал")
    );
    for s in &h.sessions {
        let label = label(&Facts {
            handle: &s.handle,
            name: s.name.as_deref(),
            tool: &h.tool,
            machine,
            project: &s.project,
            branch: s.branch.as_deref(),
            state: s.state,
            last_seen: s.last_signal,
            now,
            ended: false,
        });
        let _ = write!(
            out,
            r#"<tr><td><a href="/s/{link}">{label}</a></td><td>{project}</td><td>{branch}</td><td>{state}</td><td>{last}</td></tr>"#,
            link = super::path_escape(&s.handle),
            label = super::session::label_html(&label),
            project = escape(&s.project),
            branch = escape(s.branch.as_deref().unwrap_or("")),
            state = escape(crate::session_label::state_word(&s.state.replace('_', " "))),
            last = escape(&format_ago(now - s.last_signal)),
        );
    }
    out.push_str("</tbody></table>");
}

fn host_html(out: &mut String, h: &HostRow, now: i64) {
    let _ = write!(
        out,
        r#"<section class="host"><h2>{machine} {badge}</h2><p class="about">{daemon}</p>"#,
        machine = escape(&h.machine),
        badge = if h.never_joined {
            t(
                r#"<span class="health h-broken">○ never joined</span>"#,
                r#"<span class="health h-broken">○ не подключалась</span>"#,
            )
        } else {
            health_badge(h.health)
        },
        daemon = daemon_line(h, now),
    );
    if !h.checks.is_empty() {
        let _ = write!(
            out,
            r#"<table class="stats"><thead><tr><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>"#,
            t("Check", "Проверка"),
            t("Result", "Итог"),
            t("Detail", "Подробности")
        );
        for c in &h.checks {
            let class = match c.ok {
                Some(true) => "h-ok",
                Some(false) => "h-degraded",
                None => "h-unknown",
            };
            // The detail of a failed check may be in its action already.
            let own = format!("{} failed: {}", c.name, c.detail);
            let told = !c.detail.is_empty() && h.actions.iter().any(|a| a.text.starts_with(&own));
            let detail = if c.ok == Some(false) && told {
                t("see above", "см. выше")
            } else {
                &c.detail
            };
            let _ = write!(
                out,
                r#"<tr><td>{}</td><td><span class="health {class}">{}</span></td><td>{}</td></tr>"#,
                escape(&c.name),
                check_result(c.ok),
                escape(detail)
            );
        }
        out.push_str("</tbody></table>");
    }
    for harness in &h.harnesses {
        harness_html(out, &h.machine, harness, now);
    }
    out.push_str("</section>");
}

/// How many machines are ok and how many need action, always; then the actions, if any.
fn summary_html(out: &mut String, s: &Summary) {
    let plural = if s.machines_ok == 1 { "" } else { "s" };
    let line = if ru() {
        format!(
            "машин в порядке: {} · требуют действия: {}",
            s.machines_ok, s.machines_need_action
        )
    } else {
        format!(
            "{} machine{plural} ok · {} need action",
            s.machines_ok, s.machines_need_action
        )
    };
    let _ = write!(out, r#"<section class="summary"><p>{line}</p>"#);
    if !s.actions.is_empty() {
        out.push_str(r#"<ul class="actions">"#);
        for a in &s.actions {
            let _ = write!(
                out,
                "<li><b>{}</b> → {}</li>",
                escape(&a.machine),
                escape(&a.text)
            );
        }
        out.push_str("</ul>");
    }
    out.push_str("</section>");
}

/// Webhooks of which nothing is used: most likely the forge sends the wrong events.
fn webhooks_html(out: &mut String, hooks: &[UnusedHook]) {
    if hooks.is_empty() {
        return;
    }
    out.push_str(t(
        r#"<section class="host"><h2>Webhooks <span class="health h-degraded">● nothing used</span></h2><ul class="actions">"#,
        r#"<section class="host"><h2>Вебхуки <span class="health h-degraded">● ничего не пригодилось</span></h2><ul class="actions">"#,
    ));
    for h in hooks {
        let _ = write!(
            out,
            "<li><b>{}</b> ({}): {} {}</li>",
            escape(&h.repo),
            escape(&h.forge),
            h.ignored,
            t(
                "deliveries, none used → choose the events listed in the docs (pull request, workflow run, issue comment, release)",
                "доставок, ни одна не пригодилась → выбери события из документации (pull request, workflow run, issue comment, release)"
            )
        );
    }
    out.push_str("</ul></section>");
}

fn repositories_html(out: &mut String, errors: &[crate::repos::RepoError]) {
    if errors.is_empty() {
        return;
    }
    out.push_str(t(
        r#"<section class="host"><h2>Repositories <span class="health h-degraded">● file refused</span></h2><ul class="actions">"#,
        r#"<section class="host"><h2>Репозитории <span class="health h-degraded">● файл отклонён</span></h2><ul class="actions">"#,
    ));
    for e in errors {
        let _ = write!(
            out,
            "<li><b>{}</b> ({}): {}: {} → {}</li>",
            escape(&e.repo),
            escape(&e.forge),
            escape(&e.file),
            escape(&e.error),
            t(
                "the last good version stays in force; test it with chappe config check",
                "действует последняя верная версия; проверить: chappe config check"
            )
        );
    }
    out.push_str("</ul></section>");
}

/// The summary, then the machines known from the tokens or expected, worst first, then by name.
pub fn hosts_page(nav: &Nav, view: &HostsView) -> String {
    let mut hosts: Vec<&HostRow> = view.hosts.iter().collect();
    hosts.sort_by(|a, b| b.health.cmp(&a.health).then(a.machine.cmp(&b.machine)));
    let mut body = String::new();
    summary_html(&mut body, &view.summary);
    if hosts.is_empty() {
        let _ = write!(
            body,
            r#"<p class="empty">{}</p>"#,
            t(
                "No machine has a token yet.",
                "Ни у одной машины ещё нет токена."
            )
        );
    }
    for h in hosts {
        host_html(&mut body, h, view.now);
    }
    webhooks_html(&mut body, &view.webhooks);
    repositories_html(&mut body, &view.repositories);
    let main = format!(
        r#"<header class="topbar"><button id="menu" class="icon" aria-label="{menu}">☰</button><div class="title"><h1>{title}</h1><span class="about">{about} <a href="/hosts.json">/hosts.json</a></span></div></header>
<div class="scroll">{body}</div>"#,
        menu = t("Menu", "Меню"),
        title = t("Hosts", "Машины"),
        about = t(
            "machines with a token or a signal, and the expected ones that never joined, their host daemons and harnesses; the same as JSON at",
            "машины с токеном или сигналом и ожидаемые, которые не подключались, их службы и инструменты; то же в JSON:"
        ),
    );
    shell(
        &format!("{} — chappe-bus", t("Hosts", "Машины")),
        nav,
        None,
        "",
        &main,
    )
}

fn wake_word(result: &str) -> &str {
    match result {
        "woken" => t("woken", "разбужена"),
        "failed" => t("failed", "не получилось"),
        "expired" => t("expired", "отменено"),
        "pending" => t("pending", "в очереди"),
        "claimed" => t("claimed", "в работе"),
        other => other,
    }
}

#[cfg(test)]
mod tests;
