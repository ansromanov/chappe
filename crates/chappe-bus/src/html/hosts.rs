//! The Hosts page (ADR 0005): each machine with its host daemon, the setup the daemon
//! reported, and per harness its health, the reasons, and the connected sessions. Health is
//! green, amber or red by class; every text is escaped. No token is ever shown: the view has
//! none.

use std::fmt::Write;

use super::{Nav, escape, format_ago, shell};
use crate::hosts::HostsView;
use crate::hosts::health::{DaemonStatus, HarnessRow, Health, HostRow};
use crate::session_label::{Facts, label};

fn health_badge(h: Health) -> &'static str {
    match h {
        Health::Ok => r#"<span class="health h-ok">● ok</span>"#,
        Health::Unknown => r#"<span class="health h-unknown">● unknown</span>"#,
        Health::Degraded => r#"<span class="health h-degraded">● degraded</span>"#,
        Health::Broken => r#"<span class="health h-broken">● broken</span>"#,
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

fn reasons(out: &mut String, reasons: &[String]) {
    if reasons.is_empty() {
        return;
    }
    out.push_str(r#"<ul class="reasons">"#);
    for r in reasons {
        let _ = write!(out, "<li>{}</li>", escape(r));
    }
    out.push_str("</ul>");
}

fn daemon_line(h: &HostRow, now: i64) -> String {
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
        badge = health_badge(h.health),
        token = if h.token { "yes" } else { "no" },
        served = yes_no(h.served),
        binary = yes_no(h.binary_found),
        signal = escape(&ago(now, h.last_signal)),
        wake = escape(&wake),
    );
    reasons(out, &h.reasons);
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
        badge = health_badge(h.health),
        daemon = daemon_line(h, now),
    );
    reasons(out, &h.reasons);
    if !h.checks.is_empty() {
        out.push_str(r#"<table class="stats"><thead><tr><th>Check</th><th>Result</th><th>Detail</th></tr></thead><tbody>"#);
        for c in &h.checks {
            let result = match c.ok {
                Some(true) => r#"<span class="health h-ok">ok</span>"#,
                Some(false) => r#"<span class="health h-degraded">failed</span>"#,
                None => r#"<span class="health h-unknown">n/a</span>"#,
            };
            let _ = write!(
                out,
                "<tr><td>{}</td><td>{result}</td><td>{}</td></tr>",
                escape(&c.name),
                escape(&c.detail)
            );
        }
        out.push_str("</tbody></table>");
    }
    for harness in &h.harnesses {
        harness_html(out, &h.machine, harness, now);
    }
    out.push_str("</section>");
}

/// The machines known from the tokens, worst first, then by name.
pub fn hosts_page(nav: &Nav, view: &HostsView) -> String {
    let mut hosts: Vec<&HostRow> = view.hosts.iter().collect();
    hosts.sort_by(|a, b| b.health.cmp(&a.health).then(a.machine.cmp(&b.machine)));
    let mut body = String::new();
    if hosts.is_empty() {
        body.push_str(r#"<p class="empty">No machine has a token yet.</p>"#);
    }
    for h in hosts {
        host_html(&mut body, h, view.now);
    }
    let main = format!(
        r#"<header class="topbar"><button id="menu" class="icon" aria-label="Menu">☰</button><div class="title"><h1>Hosts</h1><span class="about">machines from the tokens, their host daemons and harnesses; the same as JSON at <a href="/hosts.json">/hosts.json</a></span></div></header>
<div class="scroll">{body}</div>"#
    );
    shell("Hosts — chappe-bus", nav, None, "", &main)
}
