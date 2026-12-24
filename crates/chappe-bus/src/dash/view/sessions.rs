//! "Sessions": who works on each machine, and the resources held.

use std::collections::BTreeSet;
use std::fmt::Write;

use super::{Frame, action, button_link, session_url, shell, top};
use crate::dash::model::{Facts, Thresholds, repo_name};
use crate::forge::Lease;
use crate::hosts::health::{DaemonStatus, HostRow};
use crate::html::{escape, path_escape};
use crate::registry::{Session, State};

/// The filters, as they are kept in the address.
#[derive(Debug, Default)]
pub struct SessionFilter {
    pub project: Option<String>,
    pub machine: Option<String>,
}

impl SessionFilter {
    fn keeps(&self, s: &Session) -> bool {
        self.project.as_ref().is_none_or(|p| *p == s.project)
            && self.machine.as_ref().is_none_or(|m| *m == s.machine)
    }
}

pub fn sessions_page(
    f: Frame,
    facts: &Facts,
    th: &Thresholds,
    forge_leases: &[Lease],
    filter: &SessionFilter,
) -> String {
    let shown: Vec<&Session> = facts.sessions.iter().filter(|s| filter.keeps(s)).collect();
    let mut machines: BTreeSet<&str> = shown.iter().map(|s| s.machine.as_str()).collect();
    if filter.project.is_none() {
        machines.extend(
            facts
                .hosts
                .iter()
                .map(|h| h.machine.as_str())
                .filter(|m| filter.machine.as_deref().is_none_or(|want| want == *m)),
        );
    }
    let mut body = String::from("<section>");
    let subagents = shown.iter().map(|s| subagents_of(facts, s)).sum::<usize>();
    let subagents = match subagents {
        0 => String::new(),
        n => format!(" · {}", subagents_count(f, n)),
    };
    body.push_str(&top(
        f.t("Who works", "Кто работает"),
        &format!(
            "{} · {}{subagents}",
            f.count(
                shown.len(),
                ["session", "sessions"],
                ["сессия", "сессии", "сессий"]
            ),
            f.count(
                machines.len(),
                ["machine", "machines"],
                ["машина", "машины", "машин"]
            )
        ),
    ));
    body.push_str(&filters(f, facts, filter));
    if machines.is_empty() {
        let _ = write!(
            body,
            r#"<div class="list"><div class="calm note">{}</div></div>"#,
            f.t("Nobody is working right now.", "Сейчас никто не работает.")
        );
    }
    for machine in machines {
        let host = facts.hosts.iter().find(|h| h.machine == machine);
        body.push_str(&host_head(f, facts, machine, host, th));
        let rows: String = shown
            .iter()
            .filter(|s| s.machine == machine)
            .map(|s| session_row(f, facts, th, s))
            .collect();
        if rows.is_empty() {
            let _ = write!(
                body,
                r#"<div class="list"><div class="calm note">{}</div></div>"#,
                f.t("No sessions.", "Сессий нет.")
            );
        } else {
            let _ = write!(body, r#"<div class="list">{rows}</div>"#);
        }
    }
    body.push_str("</section><section>");
    body.push_str(&top(f.t("Held resources", "Занятые ресурсы"), ""));
    body.push_str(&resources(f, facts, forge_leases));
    body.push_str("</section>");
    shell(f, "/sessions", f.t("Sessions", "Сессии"), &body)
}

fn subagents_of(facts: &Facts, s: &Session) -> usize {
    facts.subagents.get(&s.handle).copied().unwrap_or(0)
}

fn subagents_count(f: Frame, n: usize) -> String {
    f.count(
        n,
        ["subagent", "subagents"],
        ["субагент", "субагента", "субагентов"],
    )
}

/// "wakes in 1 d: 3 of 4"; nothing when nobody tried to wake a session of the machine.
fn wakes_of(f: Frame, facts: &Facts, machine: &str, window: i64) -> Option<String> {
    let outcome = |name: &str| -> i64 {
        facts
            .recent_wakes
            .iter()
            .filter(|w| w.machine == machine && w.outcome == name)
            .map(|w| w.count)
            .sum()
    };
    let woken = outcome("woken") + outcome("listener");
    let tries = woken + outcome("failed");
    (tries > 0).then(|| {
        format!(
            "{} {}: {woken} {} {tries}",
            f.t("wakes in", "пробуждения за"),
            f.span(window),
            f.t("of", "из"),
        )
    })
}

fn filters(f: Frame, facts: &Facts, filter: &SessionFilter) -> String {
    let projects: BTreeSet<&str> = facts.sessions.iter().map(|s| s.project.as_str()).collect();
    let machines: BTreeSet<&str> = facts.sessions.iter().map(|s| s.machine.as_str()).collect();
    let mut out = format!(
        r#"<nav class="filters" aria-label="{}"><a href="/sessions"{}>{}</a>"#,
        f.t("Filters", "Фильтры"),
        if filter.project.is_none() && filter.machine.is_none() {
            r#" aria-current="true""#
        } else {
            ""
        },
        f.t("All", "Все")
    );
    for (key, values, chosen) in [
        ("project", projects, &filter.project),
        ("machine", machines, &filter.machine),
    ] {
        for v in values {
            let current = if chosen.as_deref() == Some(v) {
                r#" aria-current="true""#
            } else {
                ""
            };
            let _ = write!(
                out,
                r#"<a href="/sessions?{key}={}"{current}>{}</a>"#,
                path_escape(v),
                escape(v)
            );
        }
    }
    out.push_str("</nav>");
    out
}

fn host_head(
    f: Frame,
    facts: &Facts,
    machine: &str,
    host: Option<&HostRow>,
    th: &Thresholds,
) -> String {
    let now = facts.now;
    let mut pill = String::new();
    let mut note = String::new();
    if let Some(h) = host {
        let last = h.daemon.last_poll;
        let (class, text) = match h.daemon.status {
            DaemonStatus::None => ("", f.t("no service", "без службы").to_string()),
            _ => match last {
                Some(at) if now - at < th.host_silent => {
                    ("good", f.t("connected", "на связи").to_string())
                }
                Some(at) => (
                    "warn",
                    format!("{} {}", f.t("silent for", "молчит"), f.span(now - at)),
                ),
                None => (
                    "warn",
                    f.t("never connected", "ни разу не отвечал").to_string(),
                ),
            },
        };
        pill = format!(r#"<span class="pill {class}">{text}</span>"#);
        let mut parts = Vec::new();
        if let Some(v) = &h.daemon.version {
            parts.push(format!("v{}", escape(v)));
        }
        parts.extend(wakes_of(f, facts, machine, th.attention_window));
        if let Some(a) = h.actions.first() {
            parts.push(escape(&a.text));
        }
        note = parts.join(" · ");
    }
    format!(
        r#"<div class="host">{} {pill} <span class="sub">{note}</span></div>"#,
        escape(machine)
    )
}

fn pull_pill(f: Frame, facts: &Facts, s: &Session) -> Option<String> {
    let branch = s.branch.as_deref()?;
    let pull = facts
        .pulls
        .iter()
        .filter(|p| p.branch == branch && repo_name(&p.repo) == s.project)
        .max_by_key(|p| p.at)?;
    let (class, text) = match pull.state.as_str() {
        "red" => ("bad", f.t("checks failed", "упала сборка")),
        "merged" => ("good", f.t("merged", "влит")),
        "closed" => ("", f.t("closed", "закрыт")),
        _ => ("", f.t("open", "открыт")),
    };
    Some(format!(
        r#"<span class="pill {class}">PR {}, {text}</span>"#,
        pull.number
    ))
}

fn session_row(f: Frame, facts: &Facts, th: &Thresholds, s: &Session) -> String {
    let now = facts.now;
    let state = s.state(now);
    let (class, word) = match state {
        State::Active => ("good", f.t("working", "работает")),
        State::Idle => ("", f.t("free", "свободна")),
        _ => ("", f.t("asleep", "спит")),
    };
    let name = s.name.as_deref().unwrap_or(&s.handle);
    let task = s
        .issue
        .as_deref()
        .map(escape)
        .or_else(|| {
            s.activity
                .as_ref()
                .and_then(|a| a.summary(now))
                .map(|a| escape(&a))
        })
        .unwrap_or_else(|| "—".to_string());
    let queued = facts
        .queued
        .iter()
        .find(|q| q.0 == s.handle)
        .map_or(0, |q| q.1);
    let queue = match queued {
        0 => f.t("queue empty", "очередь пуста").to_string(),
        n => f.count(
            n as usize,
            ["unread", "unread"],
            ["непрочитанное", "непрочитанных", "непрочитанных"],
        ),
    };
    let held: Vec<String> = facts
        .leases
        .iter()
        .filter(|l| l.holder == s.handle && l.until > now)
        .map(|l| escape(&l.resource))
        .collect();
    let held = if held.is_empty() {
        String::new()
    } else {
        format!(" · {}: {}", f.t("holds", "занял"), held.join(", "))
    };
    let subagents = match subagents_of(facts, s) {
        0 => String::new(),
        n => format!(" · {}", subagents_count(f, n)),
    };
    let dead = state != State::Active
        && (s.process_gone_at.is_some() || now - s.last_seen >= th.quiet_after);
    let end = if dead {
        action(
            &format!("/sessions/{}/end", path_escape(&s.handle)),
            f.t("End", "Завершить"),
            "/sessions",
            &[],
        )
    } else {
        String::new()
    };
    let pull = pull_pill(f, facts, s).map_or_else(
        || format!(r#"<span class="sub">{queue}</span>"#),
        |p| format!(r#"{p}<div class="sub">{queue}</div>"#),
    );
    let branch = s
        .branch
        .as_deref()
        .filter(|b| {
            !b.trim_matches(|c| c == '-' || c == '—' || c == '–')
                .is_empty()
        })
        .map_or_else(String::new, |b| {
            format!(", {} <code>{}</code>", f.t("branch", "ветка"), escape(b))
        });
    format!(
        r#"<div class="ses"><div><b>{name}</b><div class="sub">{tool} · {roles}{subagents}</div></div><div class="task">{task}<div class="sub">{project}{branch}{held}</div></div><div class="pr">{pull}</div><div class="st"><span class="pill {class}">{word}</span><div class="sub">{ago}</div></div><div class="acts">{write}{end}</div></div>"#,
        name = escape(name),
        tool = escape(&s.tool),
        roles = escape(&s.roles.join(", ")),
        project = escape(&s.project),
        ago = f.ago(s.last_seen, now),
        write = button_link(&session_url(&s.handle), f.t("Write", "Написать")),
    )
}

/// How much of the lease is left, as a bar.
fn bar(part: i64, whole: i64) -> String {
    let pct = (part.max(0) * 100 / whole.max(1)).min(100);
    format!(
        r#"<svg class="bar" viewBox="0 0 100 6" preserveAspectRatio="none" aria-hidden="true"><rect class="f-line" width="100" height="6"/><rect class="f-accent" width="{pct}" height="6"/></svg>"#
    )
}

fn resources(f: Frame, facts: &Facts, forge: &[Lease]) -> String {
    let now = facts.now;
    let mut cards = String::new();
    for l in facts.leases.iter().filter(|l| l.until > now) {
        let queue: Vec<String> = facts
            .waits
            .iter()
            .filter(|w| w.scope == l.scope && w.resource == l.resource)
            .map(|w| escape(&facts.name_of(&w.holder)))
            .collect();
        let queue = if queue.is_empty() {
            f.t("no queue", "очереди нет").to_string()
        } else {
            format!("{}: {}", f.t("in the queue", "в очереди"), queue.join(", "))
        };
        let _ = write!(
            cards,
            r#"<div><b>{resource}</b>{bar}<div class="sub">{holder}, {mode}, {until} {left}. {queue}</div>{release}</div>"#,
            resource = escape(&l.resource),
            bar = bar(l.until - now, l.until - l.since),
            holder = escape(&facts.name_of(&l.holder)),
            mode = match l.mode {
                crate::storage::Mode::Exclusive => f.t("alone", "один"),
                crate::storage::Mode::Use => f.t("shared", "вместе с другими"),
            },
            until = f.t("time left", "осталось"),
            left = f.span(l.until - now),
            release = action(
                "/leases/release",
                f.t("Release", "Освободить"),
                "/sessions",
                &[
                    ("scope", &l.scope),
                    ("resource", &l.resource),
                    ("holder", &l.holder)
                ],
            ),
        );
    }
    for l in forge {
        let _ = write!(
            cards,
            r#"<div><b>{title}</b><div class="sub">{agent}, {until} {left}</div></div>"#,
            title = escape(if l.title.is_empty() {
                &l.repo
            } else {
                &l.title
            }),
            agent = escape(&l.agent),
            until = f.t("ends in", "ещё"),
            left = f.span(l.until - now),
        );
    }
    if cards.is_empty() {
        return format!(
            r#"<div class="list"><div class="calm note">{}</div></div>"#,
            f.t("Nothing is held.", "Ничего не занято.")
        );
    }
    format!(r#"<div class="held">{cards}</div>"#)
}
