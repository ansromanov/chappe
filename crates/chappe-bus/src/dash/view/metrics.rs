//! "Metrics": usage from the query layer of the usage statistics, then delivery. Charts are
//! inline SVG with a table behind them.

mod charts;

use std::fmt::Write;

use self::charts::{chart, line};
use super::{Frame, shell, top};
use crate::dash::advice::account_advice;
use crate::dash::facts::{AccountView, AgentRow, LimitReading, MachineRow, Sums, UsageView};
use crate::dash::model::{Delivery, Reason, Thresholds, percent};
use crate::html::escape;
use crate::stats::{WakeCount, WebhookHealth};

/// What the logs of webhooks, wakes and refusals say of the window.
pub struct OtherLogs<'a> {
    pub refusals: &'a [(String, i64)],
    pub webhooks: &'a [WebhookHealth],
    pub wakes: &'a [WakeCount],
}

pub fn metrics_page(
    f: Frame,
    u: &UsageView,
    d: &Delivery,
    other: &OtherLogs<'_>,
    th: &Thresholds,
    now: i64,
) -> String {
    let window = period(f, th.stats_window);
    let mut body = String::from("<section>");
    body.push_str(&top(
        f.t("Usage and talk", "Расход и общение"),
        &format!(
            "{} {window}, {}",
            f.t("over", "за"),
            f.t("all machines and subagents", "все машины и субагенты")
        ),
    ));
    body.push_str(&periods(f, th));
    if !u.enabled {
        let _ = write!(
            body,
            r#"<p class="note">{}</p>"#,
            f.t(
                "Usage statistics are off (CHAPPE_USAGE).",
                "Статистика расхода выключена (CHAPPE_USAGE)."
            )
        );
    }
    body.push_str(&tiles(f, u));
    body.push_str(r#"<div class="two">"#);
    body.push_str(&chart(
        f,
        f.t("Tokens by day", "Токены по дням"),
        [f.t("from cache", "из кеша"), f.t("new", "новые")],
        &u.days
            .iter()
            .map(|d| (d.day, d.cached, d.fresh))
            .collect::<Vec<_>>(),
    ));
    body.push_str(&chart(
        f,
        f.t(
            "Messages: chappe and direct",
            "Сообщения: chappe и напрямую",
        ),
        [
            f.t("through chappe", "через chappe"),
            f.t("direct", "напрямую"),
        ],
        &u.days
            .iter()
            .map(|d| (d.day, d.bus, d.direct))
            .collect::<Vec<_>>(),
    ));
    body.push_str("</div>");
    body.push_str(&accounts(f, u, &window, now));
    body.push_str(&advice(f, u, th));
    body.push_str(&agents(f, u, th.table_rows));
    body.push_str(&projects(f, u, th.table_rows));
    body.push_str(&machines(f, &u.machines));
    body.push_str("</section><section>");
    body.push_str(&top(
        f.t("Delivery", "Доставка"),
        &format!("{} {window}", f.t("over", "за")),
    ));
    if th.retention > 0 && th.retention < th.stats_window {
        let _ = write!(
            body,
            r#"<p class="note">{} {}.</p>"#,
            f.t(
                "Delivery covers less than the period: messages are kept for",
                "Доставка охватывает меньше периода: сообщения хранятся"
            ),
            f.span(th.retention)
        );
    }
    body.push_str(&delivery(f, d, th));
    body.push_str(&logs(f, other, now));
    body.push_str("</section>");
    shell(f, "/stats", f.t("Metrics", "Метрики"), &body)
}

/// A period in words: up to a day in hours.
fn period(f: Frame, secs: i64) -> String {
    if secs <= 86_400 && secs % 3600 == 0 {
        format!("{} {}", secs / 3600, f.t("h", "ч"))
    } else {
        f.span(secs)
    }
}

fn periods(f: Frame, th: &Thresholds) -> String {
    let links: String = th
        .periods()
        .into_iter()
        .map(|(key, secs)| {
            let current = if secs == th.stats_window {
                r#" aria-current="true""#
            } else {
                ""
            };
            format!(
                r#"<a href="/stats?period={key}"{current}>{}</a>"#,
                period(f, secs)
            )
        })
        .collect();
    format!(
        r#"<nav class="filters" aria-label="{}">{links}</nav>"#,
        f.t("Period", "Период")
    )
}

fn machines(f: Frame, lines: &[MachineRow]) -> String {
    let rows: String = lines
        .iter()
        .map(|m| {
            format!(
                r#"<tr><td><b>{}</b></td><td>{}</td><td class="n">{}</td><td class="n">{}</td></tr>"#,
                escape(&m.machine),
                escape(&m.tool),
                m.sessions,
                big(f, m.tokens)
            )
        })
        .collect();
    table_card(
        f,
        f.t(
            "Sessions by machine and tool",
            "Сессии по машинам и инструментам",
        ),
        &[
            (f.t("Machine", "Машина"), false),
            (f.t("Tool", "Инструмент"), false),
            (f.t("Sessions", "Сессий"), true),
            (f.t("Tokens", "Токенов"), true),
        ],
        &rows,
    )
}

/// A large number with a short unit: `486M`, `1,9 млн`.
fn big(f: Frame, n: i64) -> String {
    let (value, en, ru) = match n {
        1_000_000_000.. => (n as f64 / 1e9, " bn", " млрд"),
        1_000_000.. => (n as f64 / 1e6, "M", " млн"),
        10_000.. => (n as f64 / 1e3, "k", " тыс."),
        _ => return n.to_string(),
    };
    let text = format!("{value:.1}");
    let text = text.strip_suffix(".0").unwrap_or(&text);
    match f.ru {
        true => format!("{}{ru}", text.replace('.', ",")),
        false => format!("{text}{en}"),
    }
}

/// Cents in the configured currency, `—` when there is no price.
fn money(f: Frame, currency: Option<&str>, cents: Option<i64>) -> String {
    let Some(c) = cents else {
        return "—".to_string();
    };
    let point = if f.ru { ',' } else { '.' };
    let amount = format!("{}{point}{:02}", c / 100, c % 100);
    match currency {
        Some(cur) => format!("{amount} {}", escape(cur)),
        None => amount,
    }
}

fn share(part: i64, whole: i64) -> String {
    percent(part, whole).map_or_else(|| "—".to_string(), |p| format!("{p} %"))
}

fn tile(label: &str, value: &str, note: &str) -> String {
    format!(
        r#"<div><span class="note">{label}</span><strong>{value}</strong><span class="note">{note}</span></div>"#
    )
}

fn tiles(f: Frame, u: &UsageView) -> String {
    let t = &u.total;
    let all = t.bus + t.direct.unwrap_or(0);
    format!(
        r#"<div class="nums">{}{}{}{}</div>"#,
        tile(
            f.t("Tokens, all", "Токены, всего"),
            &big(f, t.total),
            &format!(
                "{} {}",
                share(t.cache_read, t.total),
                f.t("from cache", "из кеша")
            )
        ),
        tile(
            f.t("Written by models", "Написано моделями"),
            &big(f, t.output),
            &format!(
                "{} {}",
                f.t("subagents used", "субагенты:"),
                share(t.subagent_tokens, t.total)
            )
        ),
        tile(
            f.t("Messages through chappe", "Сообщения через chappe"),
            &t.bus.to_string(),
            &format!("{} {}", share(t.bus, all), f.t("of all", "от всех"))
        ),
        tile(
            f.t("Messages sent directly", "Сообщения напрямую"),
            &t.direct.map_or_else(
                || f.t("no data", "нет данных").to_string(),
                |n| n.to_string()
            ),
            ""
        ),
    )
}

fn window_name(f: Frame, window: &str) -> String {
    match window {
        "five_hour" => f.t("5 hours", "5 часов").to_string(),
        "seven_day" => f.t("week", "неделя").to_string(),
        w => escape(w),
    }
}

/// A limit with the time it was measured; a stale one is said to be stale.
fn limit(f: Frame, l: &LimitReading, now: i64) -> String {
    let (class, state) = if l.stale {
        ("", format!(" · {}", f.t("stale", "устарело")))
    } else if l.used_percent >= 80 {
        ("warn", String::new())
    } else {
        ("good", String::new())
    };
    let reset = if l.resets_at > now {
        format!(
            "{} {}",
            f.t("resets in", "сброс через"),
            f.span(l.resets_at - now)
        )
    } else {
        f.t("the window has reset", "окно уже сброшено").to_string()
    };
    format!(
        r#"<div><span class="pill {class}">{}: {} % {}{state}</span><div class="sub">{reset}; {} {}</div></div>"#,
        window_name(f, &l.window),
        l.used_percent,
        f.t("used", "занято"),
        f.t("measured", "замер"),
        f.ago(l.observed_at, now),
    )
}

fn accounts(f: Frame, u: &UsageView, window: &str, now: i64) -> String {
    let currency = u.currency.as_deref();
    let mut rows = String::new();
    for a in &u.accounts {
        let AccountView {
            name,
            plan,
            monthly,
            limits,
            share: cents,
            unused,
            list_price,
        } = a;
        let limits: String = limits.iter().map(|l| limit(f, l, now)).collect();
        let _ = write!(
            rows,
            r#"<tr><td><b>{}</b></td><td>{}</td><td class="n">{}</td><td>{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td></tr>"#,
            escape(name),
            escape(plan),
            money(f, currency, *monthly),
            if limits.is_empty() {
                f.t("not known", "неизвестен").to_string()
            } else {
                limits
            },
            money(f, currency, *cents),
            money(f, currency, *unused),
            list_price.map_or_else(|| "—".to_string(), |p| format!("{p:.0} USD")),
        );
    }
    table_card(
        f,
        &format!(
            "{}, {window}",
            f.t("Accounts and subscriptions", "Аккаунты и подписки")
        ),
        &[
            (f.t("Account", "Аккаунт"), false),
            (f.t("Plan", "Тариф"), false),
            (f.t("Price a month", "Цена в месяц"), true),
            (f.t("Limits", "Лимиты"), false),
            (f.t("Share", "Доля"), true),
            (f.t("Paid, unused", "Оплачено впустую"), true),
            (f.t("At API prices", "По ценам API"), true),
        ],
        &rows,
    )
}

fn advice(f: Frame, u: &UsageView, th: &Thresholds) -> String {
    account_advice(&u.accounts, th.account_full, th.account_room)
        .iter()
        .map(|a| {
            let (from, to) = (escape(&a.from), escape(&a.to));
            let text = if f.ru {
                format!(
                    "Совет: перенести часть работы с {from} на {to}, у него свободно {} % недельного лимита.",
                    a.free
                )
            } else {
                format!(
                    "Advice: move part of the work from {from} to {to}, which has {} % of its weekly limit free.",
                    a.free
                )
            };
            format!(r#"<p class="note advice">{text}</p>"#)
        })
        .collect()
}

/// The cells of the numbers of a line.
fn cells(f: Frame, currency: Option<&str>, s: &Sums) -> String {
    format!(
        r#"<td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td>"#,
        money(f, currency, s.share),
        big(f, s.total),
        big(f, s.output),
        share(s.subagents, s.total),
        s.bus,
        s.direct.map_or_else(|| "—".to_string(), |n| n.to_string()),
    )
}

fn place(f: Frame, project: &str) -> String {
    if project.is_empty() {
        f.t("outside a repository", "вне репозитория").to_string()
    } else {
        escape(project)
    }
}

/// The first `top` lines, the rest behind "other N" with their sum, the test projects and the
/// total: what is shown adds up to all of it.
fn folded_rows(
    f: Frame,
    currency: Option<&str>,
    labels: usize,
    lines: &[(String, Sums)],
    tests: Option<&Sums>,
    top: usize,
) -> (String, String) {
    let blank = "<td></td>".repeat(labels - 1);
    let line = |label: &str, rest: &str, s: &Sums, class: &str| {
        format!(
            r#"<tr class="{class}"><td>{label}</td>{rest}{}</tr>"#,
            cells(f, currency, s)
        )
    };
    let mut rows: String = lines
        .iter()
        .take(top)
        .map(|(cols, s)| format!("<tr>{cols}{}</tr>", cells(f, currency, s)))
        .collect();
    let rest = &lines[top.min(lines.len())..];
    let mut hidden = String::new();
    if !rest.is_empty() {
        let sum = Sums::of_all(rest.iter().map(|r| &r.1));
        let label = format!("{} {}", f.t("other", "остальные"), rest.len());
        rows.push_str(&line(&label, &blank, &sum, "sum"));
        hidden = rest
            .iter()
            .map(|(cols, s)| format!("<tr>{cols}{}</tr>", cells(f, currency, s)))
            .collect();
    }
    if let Some(t) = tests {
        rows.push_str(&line(
            f.t("test projects", "тестовые проекты"),
            &blank,
            t,
            "sum",
        ));
    }
    let all = Sums::of_all(lines.iter().map(|r| &r.1).chain(tests));
    if !rows.is_empty() {
        rows.push_str(&line(f.t("total", "итого"), &blank, &all, "sum total"));
    }
    (rows, hidden)
}

fn spend_card(
    f: Frame,
    id: &str,
    title: &str,
    heads: &[(&str, bool)],
    (rows, hidden): (String, String),
) -> String {
    let mut card = table_card(f, title, heads, &rows);
    if !hidden.is_empty() {
        let inner = table_card(f, "", heads, &hidden);
        let more = format!(
            r#"<details class="data" id="{id}"><summary>{}</summary>{inner}</details>"#,
            f.t("Show the others", "Показать остальных")
        );
        card.insert_str(card.len() - "</div>".len(), &more);
    }
    card
}

const NUMBERS: [(&str, &str); 6] = [
    ("Share of subscription", "Доля подписки"),
    ("Tokens", "Токенов"),
    ("Written", "Написано"),
    ("Subagents", "Субагенты"),
    ("chappe", "chappe"),
    ("Direct", "Напрямую"),
];

fn heads<'a>(f: Frame, labels: &[&'a str]) -> Vec<(&'a str, bool)> {
    let mut out: Vec<(&str, bool)> = labels.iter().map(|l| (*l, false)).collect();
    out.extend(NUMBERS.iter().map(|(en, ru)| (f.t(en, ru), true)));
    out
}

fn agents(f: Frame, u: &UsageView, top: usize) -> String {
    let lines: Vec<(String, Sums)> = u
        .agents
        .iter()
        .map(|a| {
            let AgentRow {
                name,
                account,
                project,
                sums,
            } = a;
            let name = name.as_deref().map_or_else(
                || f.t("not registered", "не зарегистрирована").to_string(),
                escape,
            );
            let cols = format!(
                "<td><b>{name}</b></td><td>{}</td><td>{}</td>",
                escape(account),
                place(f, project)
            );
            (cols, *sums)
        })
        .collect();
    let labels = [
        f.t("Agent", "Агент"),
        f.t("Account", "Аккаунт"),
        f.t("Project", "Проект"),
    ];
    let rows = folded_rows(f, u.currency.as_deref(), 3, &lines, u.tests.as_ref(), top);
    spend_card(
        f,
        "other-agents",
        f.t("Who spends what", "Кто сколько тратит"),
        &heads(f, &labels),
        rows,
    )
}

fn projects(f: Frame, u: &UsageView, top: usize) -> String {
    let lines: Vec<(String, Sums)> = u
        .projects
        .iter()
        .map(|(p, sums)| (format!("<td><b>{}</b></td>", place(f, p)), *sums))
        .collect();
    let labels = [f.t("Project", "Проект")];
    let rows = folded_rows(f, u.currency.as_deref(), 1, &lines, u.tests.as_ref(), top);
    spend_card(
        f,
        "other-projects",
        f.t("By project", "По проектам"),
        &heads(f, &labels),
        rows,
    )
}

fn table_card(f: Frame, title: &str, heads: &[(&str, bool)], rows: &str) -> String {
    let head: String = heads
        .iter()
        .map(|(h, n)| format!(r#"<th{}>{h}</th>"#, if *n { r#" class="n""# } else { "" }))
        .collect();
    let body = if rows.is_empty() {
        format!(
            r#"<p class="note">{}</p>"#,
            f.t("No data yet.", "Пока нет данных.")
        )
    } else {
        format!(
            r#"<div class="scroll"><table class="cards"><thead><tr>{head}</tr></thead><tbody>{rows}</tbody></table></div>"#
        )
    };
    format!(r#"<div class="chart wide"><h2>{title}</h2>{body}</div>"#)
}

fn goal(f: Frame, value: Option<i64>, target: i64, far: i64) -> (String, String) {
    match value {
        Some(v) => (
            format!("{v} %"),
            format!(
                r#"<span class="pill {}">{} {target} %</span>"#,
                match v {
                    v if v >= target => "good",
                    v if v >= target - far => "warn",
                    _ => "bad",
                },
                f.t("goal", "цель")
            ),
        ),
        None => ("—".to_string(), f.t("no data", "нет данных").to_string()),
    }
}

fn delivery(f: Frame, d: &Delivery, th: &Thresholds) -> String {
    let (in_time, in_time_note) = goal(f, d.in_time, th.delivery_goal, th.far_from_goal);
    let (answered, answered_note) = goal(
        f,
        percent(d.answered as i64, d.asks as i64),
        th.answer_goal,
        th.far_from_goal,
    );
    let (woken, woken_note) = goal(
        f,
        percent(d.woken, d.wake_tries),
        th.wake_goal,
        th.far_from_goal,
    );
    let median = d.median.map_or_else(|| "—".to_string(), |s| f.span(s));
    let p90 = d.p90.map_or_else(String::new, |s| {
        format!("90 % {} {}", f.t("within", "за"), f.span(s))
    });
    let mut out = format!(
        r#"<div class="nums">{}{}{}{}</div>"#,
        tile(
            &format!(
                "{} {}",
                f.t("Delivered within", "Доставлено за"),
                f.span(th.delivery_target)
            ),
            &in_time,
            &in_time_note
        ),
        tile(
            f.t("Questions answered", "Вопросы с ответом"),
            &answered,
            &answered_note
        ),
        tile(
            f.t("Successful wakes", "Успешные пробуждения"),
            &woken,
            &format!(
                "{woken_note} <span class=\"note\"> · {}: {}</span>",
                f.t("cannot be woken", "разбудить нельзя"),
                d.unsupported
            )
        ),
        tile(
            f.t("Time to answer, median", "До ответа, медиана"),
            &median,
            &p90
        ),
    );
    out.push_str(r#"<div class="two">"#);
    out.push_str(&line(f, th, &d.days));
    let why: String = d
        .why
        .iter()
        .map(|(r, n)| {
            let (what, todo) = match r {
                Reason::HostSilent => (
                    f.t("The machine was silent", "Хост молчал"),
                    f.t("Start its service", "Запустить службу"),
                ),
                Reason::SessionEnded => (
                    f.t("The session ended", "Сессия закрыта"),
                    f.t("Nothing: a successor gets it", "Ничего, получит преемник"),
                ),
                Reason::Waiting => (
                    f.t("Not read yet", "Ещё не прочитано"),
                    f.t("Deliver again", "Повторить"),
                ),
            };
            format!(r#"<tr><td>{what}</td><td class="n">{n}</td><td>{todo}</td></tr>"#)
        })
        .collect();
    out.push_str(&table_card(
        f,
        f.t("Why not delivered", "Почему не дошло"),
        &[
            (f.t("Reason", "Причина"), false),
            (f.t("Times", "Раз"), true),
            (f.t("What to do", "Что сделать"), false),
        ],
        &why,
    ));
    let pairs: String = d
        .pairs
        .iter()
        .take(10)
        .map(|p| {
            format!(
                r#"<tr><td>{} {} {}</td><td class="n">{}</td><td class="n">{}</td></tr>"#,
                f.who(&p.a),
                f.t("and", "и"),
                f.who(&p.b),
                p.messages,
                share(p.answered as i64, p.asks as i64)
            )
        })
        .collect();
    out.push_str(&table_card(
        f,
        f.t("Who talks with whom", "Кто с кем говорит"),
        &[
            (f.t("Pair", "Пара"), false),
            (f.t("Messages", "Сообщений"), true),
            (f.t("Answered", "Ответы"), true),
        ],
        &pairs,
    ));
    out.push_str("</div>");
    out
}

fn logs(f: Frame, other: &OtherLogs<'_>, now: i64) -> String {
    let refusals: String = other
        .refusals
        .iter()
        .map(|(reason, n)| {
            format!(
                r#"<tr><td>{}</td><td class="n">{n}</td></tr>"#,
                rule(f, reason)
            )
        })
        .collect();
    let webhooks: String = other
        .webhooks
        .iter()
        .map(|w| {
            format!(
                r#"<tr><td>{}</td><td>{}</td><td class="n">{}</td><td class="n">{}</td><td>{}</td></tr>"#,
                escape(&w.repo),
                escape(&w.forge),
                w.ok,
                w.failed,
                f.ago(w.last_at, now)
            )
        })
        .collect();
    let wakes: String = other
        .wakes
        .iter()
        .map(|w| {
            format!(
                r#"<tr><td>{}</td><td>{}</td><td class="n">{}</td></tr>"#,
                escape(&w.machine),
                outcome(f, &w.outcome),
                w.count
            )
        })
        .collect();
    let mut out = String::from(r#"<div class="two">"#);
    out.push_str(&table_card(
        f,
        f.t("Refused by rule", "Отказы по правилам"),
        &[(f.t("Rule", "Правило"), false), (f.t("Times", "Раз"), true)],
        &refusals,
    ));
    out.push_str(&table_card(
        f,
        f.t("Wakes", "Пробуждения"),
        &[
            (f.t("Machine", "Машина"), false),
            (f.t("Outcome", "Итог"), false),
            (f.t("Times", "Раз"), true),
        ],
        &wakes,
    ));
    out.push_str("</div>");
    out.push_str(&table_card(
        f,
        f.t("Webhooks", "Вебхуки"),
        &[
            (f.t("Repository", "Репозиторий"), false),
            (f.t("Forge", "Форж"), false),
            (f.t("Accepted", "Принято"), true),
            (f.t("Failed", "Ошибки"), true),
            (f.t("Last", "Последний"), false),
        ],
        &webhooks,
    ));
    out
}

/// The short code of a refusal in words.
fn rule(f: Frame, reason: &str) -> String {
    match reason {
        "hour" => f.t(
            "too many messages in an hour",
            "слишком много сообщений за час",
        ),
        "asks" => f.t(
            "too many questions in an hour",
            "слишком много вопросов за час",
        ),
        "announce" => f.t("too many announcements", "слишком много объявлений"),
        "duplicate" => f.t("the same message again", "то же сообщение повторно"),
        "secret" => f.t("it looked like a secret", "похоже на секрет"),
        "approvals-hour" => f.t(
            "too many approval requests in an hour",
            "слишком много запросов разрешения за час",
        ),
        "approvals-pending" => f.t(
            "too many approval requests wait",
            "слишком много запросов разрешения ждут",
        ),
        "steward-hour" => f.t(
            "too many notices of a bot",
            "слишком много уведомлений бота",
        ),
        "steward-repeat" => f.t("a bot repeated itself", "бот повторился"),
        "paused" => f.t("sending is paused", "отправка приостановлена"),
        "pair" => f.t(
            "too many messages to one session",
            "слишком много одному адресату",
        ),
        other => return escape(other),
    }
    .to_string()
}

fn outcome(f: Frame, outcome: &str) -> String {
    match outcome {
        "woken" => f.t("woken", "разбужена"),
        "listener" => f.t("woken by its listener", "разбужена ожидающим процессом"),
        "failed" => f.t("failed", "не получилось"),
        "unsupported" => f.t("cannot be woken", "разбудить нельзя"),
        "deferred" => f.t("put off", "отложено"),
        other => return escape(other),
    }
    .to_string()
}
