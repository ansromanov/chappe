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
use crate::session_label::{Facts, label};

fn health_badge(h: Health) -> &'static str {
    match h {
        Health::Ok => r#"<span class="health h-ok">● ok</span>"#,
        Health::Unknown => r#"<span class="health h-unknown">● unknown</span>"#,
        Health::Degraded => r#"<span class="health h-degraded">● degraded</span>"#,
        Health::Broken => r#"<span class="health h-broken">● broken</span>"#,
    }
}

fn state_badge(s: HarnessState) -> &'static str {
    match s {
        HarnessState::Ok => r#"<span class="health h-ok">● ok</span>"#,
        HarnessState::NotUsed => r#"<span class="health h-unknown">○ not used</span>"#,
        HarnessState::Broken => r#"<span class="health h-broken">● broken</span>"#,
    }
}

fn ago(now: i64, at: Option<i64>) -> String {
    at.map_or("never".into(), |t| format_ago(now - t))
}

fn yes_no(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "yes",
        Some(false) => "no",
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
        return "Host daemon: never joined, no token and no signal yet".into();
    }
    let d = &h.daemon;
    let status = match d.status {
        DaemonStatus::Online => format!("online, asked for work {}", ago(now, d.last_poll)),
        DaemonStatus::Stale => format!("stale since {}", ago(now, d.last_poll)),
        DaemonStatus::Never => "never seen".into(),
        DaemonStatus::None => "no host daemon token".into(),
    };
    let build = match (&d.version, &d.os) {
        (Some(v), Some(os)) => format!(
            "; chappe-host {v} on {os}, reported {}",
            ago(now, d.reported_at)
        ),
        _ if matches!(d.status, DaemonStatus::Online | DaemonStatus::Stale) => {
            "; version: unknown (too old to report)".into()
        }
        _ => String::new(),
    };
    escape(&format!("Host daemon: {status}{build}"))
}

fn harness_html(out: &mut String, machine: &str, h: &HarnessRow, now: i64) {
    let wake = h.last_wake.as_ref().map_or("–".to_string(), |w| {
        format!("{} {}", w.result, format_ago(now - w.at))
    });
    let _ = write!(
        out,
        r#"<h3>{tool} {badge}</h3><p class="about">token: {token} · served by the daemon: {served} · command found: {binary} · last signal: {signal} · last wake: {wake}</p>"#,
        tool = escape(&h.tool),
        badge = state_badge(h.state),
        token = if h.token { "yes" } else { "no" },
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
    out.push_str(r#"<table class="stats"><thead><tr><th>Session</th><th>Project</th><th>Branch</th><th>State</th><th>Last signal</th></tr></thead><tbody>"#);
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
            state = escape(&s.state.replace('_', " ")),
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
            r#"<span class="health h-broken">○ never joined</span>"#
        } else {
            health_badge(h.health)
        },
        daemon = daemon_line(h, now),
    );
    if !h.checks.is_empty() {
        out.push_str(r#"<table class="stats"><thead><tr><th>Check</th><th>Result</th><th>Detail</th></tr></thead><tbody>"#);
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
                "see above"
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
    let _ = write!(
        out,
        r#"<section class="summary"><p>{ok} machine{plural} ok · {need} need action</p>"#,
        ok = s.machines_ok,
        need = s.machines_need_action,
    );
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
    out.push_str(r#"<section class="host"><h2>Webhooks <span class="health h-degraded">● nothing used</span></h2><ul class="actions">"#);
    for h in hooks {
        let _ = write!(
            out,
            "<li><b>{}</b> ({}): {} deliveries, none used → choose the events listed in the docs (pull request, workflow run, issue comment, release)</li>",
            escape(&h.repo),
            escape(&h.forge),
            h.ignored
        );
    }
    out.push_str("</ul></section>");
}

fn repositories_html(out: &mut String, errors: &[crate::repos::RepoError]) {
    if errors.is_empty() {
        return;
    }
    out.push_str(r#"<section class="host"><h2>Repositories <span class="health h-degraded">● file refused</span></h2><ul class="actions">"#);
    for e in errors {
        let _ = write!(
            out,
            "<li><b>{}</b> ({}): {}: {} → the last good version stays in force; test it with chappe config check</li>",
            escape(&e.repo),
            escape(&e.forge),
            escape(&e.file),
            escape(&e.error)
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
        body.push_str(r#"<p class="empty">No machine has a token yet.</p>"#);
    }
    for h in hosts {
        host_html(&mut body, h, view.now);
    }
    webhooks_html(&mut body, &view.webhooks);
    repositories_html(&mut body, &view.repositories);
    let main = format!(
        r#"<header class="topbar"><button id="menu" class="icon" aria-label="Menu">☰</button><div class="title"><h1>Hosts</h1><span class="about">machines with a token or a signal, and the expected ones that never joined, their host daemons and harnesses; the same as JSON at <a href="/hosts.json">/hosts.json</a></span></div></header>
<div class="scroll">{body}</div>"#
    );
    shell("Hosts — chappe-bus", nav, None, "", &main)
}

#[cfg(test)]
mod tests;
