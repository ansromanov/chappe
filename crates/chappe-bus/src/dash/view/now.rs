//! "Now": what needs the owner, then the pulse of every project.

use std::fmt::Write;

use super::{Frame, action, button_link, shell, top};
use crate::dash::model::{Headline, Need, Pulse, PulseState};
use crate::html::{escape, path_escape};

pub fn now_page(f: Frame, needs: &[Need], active: &[Pulse], quiet: &[Pulse], now: i64) -> String {
    let mut body = String::from("<section>");
    let oldest = needs.iter().map(Need::since).min();
    let note = match oldest {
        Some(at) => format!(
            "{} · {} {}",
            f.count(
                needs.len(),
                ["item", "items"],
                ["пункт", "пункта", "пунктов"]
            ),
            f.t("the oldest has waited", "самый старый ждёт"),
            f.span(now - at)
        ),
        None => String::new(),
    };
    body.push_str(&top(f.t("Needs attention", "Требует внимания"), &note));
    body.push_str(r#"<div class="list" id="needs">"#);
    if needs.is_empty() {
        let _ = write!(
            body,
            r#"<div class="calm"><span class="pill good">{}</span></div>"#,
            f.t(
                "All quiet, nothing waits for you",
                "Всё спокойно, ничего не ждёт тебя"
            )
        );
    }
    for n in needs {
        body.push_str(&need(f, n, now));
    }
    body.push_str("</div>");
    if f.unseen > 0 {
        body.push_str(&action(
            "/read-all",
            f.t("Mark all as read", "Отметить всё прочитанным"),
            "/",
            &[],
        ));
    }
    body.push_str("</section><section>");
    body.push_str(&top(
        f.t("Project pulse", "Пульс проектов"),
        f.t(
            "the latest active first; a bar for each hour",
            "активные наверху; столбик на каждый час",
        ),
    ));
    body.push_str(r#"<div class="list" id="pulse" data-flip>"#);
    if active.is_empty() {
        let _ = write!(
            body,
            r#"<div class="calm note">{}</div>"#,
            f.t(
                "No project has been active lately.",
                "За последнее время ни один проект не работал."
            )
        );
    }
    for p in active {
        body.push_str(&card(f, p, now));
    }
    body.push_str("</div>");
    body.push_str(&folded(f, quiet, now));
    let _ = write!(
        body,
        r#"<p class="note legend"><i class="k-accent"></i>{} <i class="k-bad"></i>{} <i class="k-line"></i>{}</p></section>"#,
        f.t("work", "идёт работа"),
        f.t(
            "unanswered or not delivered",
            "вопрос без ответа или не дошло"
        ),
        f.t("quiet", "тихо"),
    );
    shell(f, "/", f.t("Now", "Сейчас"), &body)
}

/// The quiet projects as one line that opens.
fn folded(f: Frame, quiet: &[Pulse], now: i64) -> String {
    if quiet.is_empty() {
        return String::new();
    }
    let names: String = quiet
        .iter()
        .map(|p| {
            let last = p
                .last
                .map_or_else(String::new, |at| format!(" · {}", f.ago(at, now)));
            format!(
                r#"<li><a href="/p/{}/general">{}</a><span class="sub">{last}</span></li>"#,
                path_escape(&p.project),
                escape(&p.project)
            )
        })
        .collect();
    let more = match f.ru {
        true => format!("ещё {} тихих", quiet.len()),
        false => format!("{} more quiet", quiet.len()),
    };
    format!(
        r#"<details class="rest" id="quiet"><summary>{more}</summary><ul>{names}</ul></details>"#
    )
}

fn row(pill: &str, class: &str, text: &str, sub: &str, acts: &str) -> String {
    format!(
        r#"<div class="need"><span class="pill {class}">{pill}</span><p>{text}<br><span class="sub">{sub}</span></p><div class="acts">{acts}</div></div>"#
    )
}

fn need(f: Frame, n: &Need, now: i64) -> String {
    let waited = |at: i64| format!("{} {}", f.t("waiting", "ждёт"), f.span(now - at));
    let open = |id: i64, label: &str| button_link(&format!("/t/{id}"), label);
    match n {
        Need::Question {
            id,
            who,
            project,
            text,
            at,
        } => row(
            f.t("Question for you", "Вопрос тебе"),
            "",
            &format!("{}: {}", escape(who), escape(text)),
            &format!("{} · {}", escape(project), waited(*at)),
            &open(*id, f.t("Answer", "Ответить")),
        ),
        Need::Approval {
            id,
            who,
            project,
            what,
            at,
        } => row(
            f.t("Approve?", "Разрешить?"),
            "warn",
            &format!("{}: {}", escape(who), escape(what)),
            &format!("{} · {}", escape(project), waited(*at)),
            &open(*id, f.t("Decide", "Решить")),
        ),
        Need::Overdue {
            id,
            from,
            to,
            project,
            by,
        } => row(
            f.t("No answer", "Без ответа"),
            "warn",
            &format!("{} → {}", f.who(from), f.who(to)),
            &format!(
                "{} · {} {}",
                escape(project),
                f.t("the deadline passed", "срок прошёл"),
                f.ago(*by, now)
            ),
            &open(*id, f.t("Open", "Открыть")),
        ),
        Need::Undelivered {
            again,
            id,
            from,
            to,
            project,
            at,
        } => row(
            f.t("Not delivered", "Не доставлено"),
            "bad",
            &format!("{} → {}", f.who(from), f.who(to)),
            &format!("{} · {}", escape(project), waited(*at)),
            &format!(
                "{}{}",
                if *again {
                    action(
                        &format!("/m/{id}/redeliver"),
                        f.t("Deliver again", "Повторить"),
                        "/",
                        &[],
                    )
                } else {
                    String::new()
                },
                open(*id, f.t("Open", "Открыть"))
            ),
        ),
        Need::SilentHost {
            machine,
            since,
            version,
            action: todo,
        } => row(
            f.t("Silent machine", "Хост молчит"),
            "warn",
            &format!(
                "{}: {} {}{}",
                escape(machine),
                f.t("the service has not asked for", "служба не отвечает"),
                f.span(now - since),
                version
                    .as_deref()
                    .map_or(String::new(), |v| format!(", v{}", escape(v)))
            ),
            &todo.as_deref().map_or(String::new(), escape),
            &button_link("/hosts", f.t("Machines", "Машины")),
        ),
        Need::LongLease {
            scope,
            resource,
            holder,
            handle,
            since,
        } => row(
            f.t("Held long", "Долго занято"),
            "warn",
            &format!("{}: {}", escape(resource), escape(holder)),
            &format!("{} {}", f.t("held for", "занят"), f.span(now - since)),
            &action(
                "/leases/release",
                f.t("Release", "Освободить"),
                "/",
                &[("scope", scope), ("resource", resource), ("holder", handle)],
            ),
        ),
        Need::Quiet {
            host,
            ready,
            total,
            by_at,
        } => row(
            f.t("Quiet request", "Идёт опрос"),
            "warn",
            &format!(
                "{} {}: {} {ready} {} {total}",
                f.t("All done on", "«Все закончили?» на"),
                escape(host),
                f.t("ready", "готовы"),
                f.t("of", "из"),
            ),
            &format!(
                "{} {}",
                f.t("ends in", "закончится через"),
                f.span(by_at - now)
            ),
            &button_link("/sessions", f.t("Open", "Открыть")),
        ),
    }
}

fn state_pill(f: Frame, s: PulseState) -> (&'static str, &'static str) {
    match s {
        PulseState::Stuck => (f.t("stuck", "застрял"), "bad"),
        PulseState::Failing => (f.t("failing", "сбоит"), "warn"),
        PulseState::Working => (f.t("working", "в работе"), "good"),
        PulseState::Quiet => (f.t("quiet", "тихо"), ""),
    }
}

fn headline(f: Frame, h: &Headline, now: i64) -> String {
    match h {
        Headline::Waiting { who, since } => format!(
            "{} {} {}",
            escape(who),
            f.t("has waited for your answer", "ждёт твоего ответа"),
            f.span(now - since)
        ),
        Headline::HostSilent { machine, since } => format!(
            "{} {} {} {}",
            f.t("Machine", "Машина"),
            escape(machine),
            f.t("has been silent for", "молчит"),
            f.span(now - since)
        ),
        Headline::Undelivered(n) => format!(
            "{}: {}",
            f.t("Not delivered", "Не доставлено"),
            f.count(
                *n,
                ["message", "messages"],
                ["сообщение", "сообщения", "сообщений"]
            )
        ),
        Headline::Overdue(n) => format!(
            "{}: {}",
            f.t("Past the deadline", "Просрочено"),
            f.count(
                *n,
                ["question", "questions"],
                ["вопрос", "вопроса", "вопросов"]
            )
        ),
        Headline::RedPull(n) => format!("PR #{n}: {}", f.t("checks failed", "проверки упали")),
        Headline::Team { names, work, pull } => {
            let mut parts = Vec::new();
            if !names.is_empty() {
                parts.push(
                    names
                        .iter()
                        .map(|n| escape(n))
                        .collect::<Vec<_>>()
                        .join(", "),
                );
            }
            if !work.is_empty() {
                parts.push(
                    work.iter()
                        .map(|w| escape(w))
                        .collect::<Vec<_>>()
                        .join(", "),
                );
            }
            if let Some((number, state, at)) = pull {
                let word = match state.as_str() {
                    "merged" => f.t("merged", "влит"),
                    "red" => f.t("checks failed", "проверки упали"),
                    "closed" => f.t("closed", "закрыт"),
                    _ => f.t("open", "открыт"),
                };
                parts.push(format!("PR {number} {word} {}", f.ago(*at, now)));
            }
            parts.join(" · ")
        }
        Headline::Message { from, to, kind, at } => format!(
            "{} → {}: {}, {}",
            f.who(from),
            f.who(to),
            f.kind(kind).to_lowercase(),
            f.ago(*at, now)
        ),
        Headline::Signal(at) => format!(
            "{} {}",
            f.t("Last signal", "Последний сигнал"),
            f.ago(*at, now)
        ),
        Headline::Nothing => f.t("Nothing yet", "Пока ничего").to_string(),
    }
}

/// A bar for each hour; an hour with something lost is red.
fn beat(f: Frame, hours: &[(usize, bool)]) -> String {
    let max = hours.iter().map(|h| h.0).max().unwrap_or(0).max(1);
    let mut bars = String::new();
    for (i, (n, bad)) in hours.iter().enumerate() {
        let (class, height) = match (bad, n) {
            (true, _) => ("bad", 20 + n * 12 / max),
            (_, 0) => ("line", 2),
            _ => ("accent", 7 + n * 25 / max),
        };
        let height = height.min(34);
        let _ = write!(
            bars,
            r#"<rect class="f-{class}" x="{}" y="{}" width="7" height="{height}"/>"#,
            i * 10 + 1,
            34 - height
        );
    }
    format!(
        r#"<svg class="beat" viewBox="0 0 {} 34" preserveAspectRatio="none" role="img" aria-label="{}">{bars}</svg>"#,
        hours.len() * 10,
        f.t("Activity by hour", "Активность по часам")
    )
}

fn card(f: Frame, p: &Pulse, now: i64) -> String {
    let (word, class) = state_pill(f, p.state);
    let name = escape(&p.project);
    let answers = if p.asks == 0 {
        f.t("no questions", "нет вопросов").to_string()
    } else {
        format!("{} {} {}", p.answered, f.t("of", "из"), p.asks)
    };
    let last = p.last.map_or_else(|| "—".to_string(), |at| f.ago(at, now));
    let prs = format!(
        "{} {}, {} {}{}",
        p.open_pulls,
        f.t("open", "открыто"),
        p.merged_pulls,
        f.t("merged", "влито"),
        if p.red_pulls > 0 {
            format!(", {} {}", p.red_pulls, f.t("red", "красных"))
        } else {
            String::new()
        }
    );
    let pair = p.pair.as_ref().map_or_else(
        || f.t("nobody", "никого").to_string(),
        |(a, b, n)| {
            format!(
                "{} {} {}, {}",
                f.who(a),
                f.t("and", "и"),
                f.who(b),
                f.count(*n, ["message", "messages"], ["обмен", "обмена", "обменов"])
            )
        },
    );
    let mut pending = Vec::new();
    if p.questions > 0 {
        pending.push(f.count(
            p.questions,
            ["question for you", "questions for you"],
            ["вопрос тебе", "вопроса тебе", "вопросов тебе"],
        ));
    }
    if p.undelivered > 0 {
        pending.push(f.count(
            p.undelivered,
            ["message not delivered", "messages not delivered"],
            ["не дошло", "не дошло", "не дошло"],
        ));
    }
    if pending.is_empty() {
        pending.push(f.t("nothing", "ничего").to_string());
    }
    let done = format!(
        "{}: {} · PR {}: {}",
        f.t("questions answered", "вопросов отвечено"),
        p.answered,
        f.t("merged", "влито"),
        p.merged_pulls
    );
    format!(
        r#"<details class="prj" id="p-{name}"><summary><span class="nm"><b>{name}</b><span class="pill {class}">{word}</span></span><span class="wt">{line}</span>{beat}<span class="ct"><span><b>{m}</b> {msgs} · <b>{r}</b> {calls_word}</span><br><span>{answers_label}: {answers}</span><br><span>{last}</span></span></summary><dl><div><dt>PR</dt><dd>{prs}</dd></div><div><dt>{who_label}</dt><dd>{pair}</dd></div><div><dt>{pending_label}</dt><dd>{pending}</dd></div><div><dt>{done_label}</dt><dd>{done}</dd></div><div><dd><a href="/p/{path}/general">{topic}</a> · <a href="/sessions?project={path}">{sessions}</a></dd></div></dl></details>"#,
        line = headline(f, &p.headline, now),
        beat = beat(f, &p.hours),
        m = p.messages,
        r = p.replies,
        calls_word = f.t("model calls", "вызовов модели"),
        msgs = f.t("messages", "сообщ."),
        answers_label = f.t("answers", "ответы"),
        who_label = f.t("Who with whom", "Кто с кем"),
        pending_label = f.t("Pending", "Висит"),
        pending = pending.join(", "),
        done_label = f.t("Done", "Сделано"),
        path = path_escape(&p.project),
        topic = f.t("Topic", "Тема"),
        sessions = f.t("Sessions", "Сессии"),
    )
}
