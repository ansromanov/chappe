//! "Metrics": usage from the query layer of the usage statistics, then delivery. Charts are
//! inline SVG with a table behind them.

use std::fmt::Write;

use super::{Frame, shell, top};
use crate::dash::facts::{AccountView, LimitReading, UsageView};
use crate::dash::model::{Delivery, Reason, Thresholds, percent};
use crate::html::escape;
use crate::stats::{WakeCount, WebhookHealth};
use crate::usage::report::Row;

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
    let window = f.span(th.stats_window);
    let mut body = String::from("<section>");
    body.push_str(&top(
        f.t("Usage and talk", "Расход и общение"),
        &format!(
            "{} {window}, {}",
            f.t("over", "за"),
            f.t("all machines and subagents", "все машины и субагенты")
        ),
    ));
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
            .map(|r| {
                (
                    r.key.clone(),
                    r.cache_read,
                    r.input + r.cache_write + r.output,
                )
            })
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
            .map(|r| (r.key.clone(), r.bus, r.direct.unwrap_or(0)))
            .collect::<Vec<_>>(),
    ));
    body.push_str("</div>");
    body.push_str(&accounts(f, u, &window, now));
    body.push_str(&agents(f, u));
    body.push_str(&projects(f, u));
    body.push_str("</section><section>");
    body.push_str(&top(
        f.t("Delivery", "Доставка"),
        &format!("{} {window}", f.t("over", "за")),
    ));
    body.push_str(&delivery(f, d, th));
    body.push_str(&logs(f, other, now));
    body.push_str("</section>");
    shell(f, "/stats", f.t("Metrics", "Метрики"), &body)
}

/// A large number with a short unit: `486M`, `1,9 млн`.
fn big(f: Frame, n: i64) -> String {
    let (value, en, ru) = match n {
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

/// Two series stacked by day.
fn chart(f: Frame, title: &str, names: [&str; 2], days: &[(String, i64, i64)]) -> String {
    const W: i64 = 420;
    const H: i64 = 190;
    let max = days.iter().map(|d| d.1 + d.2).max().unwrap_or(0).max(1);
    let step = (W - 20) / (days.len().max(1) as i64);
    let mut bars = String::new();
    let mut rows = String::new();
    for (i, (key, a, b)) in days.iter().enumerate() {
        let x = 10 + i as i64 * step + step / 2;
        let height = |n: i64| n * (H - 50) / max;
        let (ha, hb) = (height(*a), height(*b));
        let base = H - 28;
        let label = day_label(f, key);
        let _ = write!(
            bars,
            r#"<rect class="f-accent" x="{bx}" y="{ay}" width="{w}" height="{ha}"/><rect class="f-warn" x="{bx}" y="{by}" width="{w}" height="{hb}"/><text x="{x}" y="{ty}" text-anchor="middle">{total}</text><text x="{x}" y="{ly}" text-anchor="middle">{label}</text>"#,
            bx = x - step / 3,
            w = (step * 2 / 3).max(2),
            ay = base - ha,
            by = base - ha - hb,
            ty = base - ha - hb - 5,
            total = big(f, a + b),
            ly = H - 8,
        );
        let _ = write!(
            rows,
            r#"<tr><td>{label}</td><td class="n">{}</td><td class="n">{}</td></tr>"#,
            big(f, *a),
            big(f, *b)
        );
    }
    format!(
        r#"<div class="chart"><h2>{title}</h2><svg viewBox="0 0 {W} {H}" role="img" aria-label="{title}">{bars}</svg><p class="note legend"><i class="k-accent"></i>{} <i class="k-warn"></i>{}</p><details class="data"><summary>{}</summary><div class="scroll"><table><tr><th>{}</th><th class="n">{}</th><th class="n">{}</th></tr>{rows}</table></div></details></div>"#,
        names[0],
        names[1],
        f.t("As a table", "Таблицей"),
        f.t("Day", "День"),
        names[0],
        names[1],
    )
}

/// `2026-12-23` (the key of a day row) as the short day of the page.
fn day_label(f: Frame, key: &str) -> String {
    let mut parts = key.split('-').skip(1).filter_map(|p| p.parse::<u32>().ok());
    match (parts.next(), parts.next()) {
        (Some(month), Some(date)) => {
            format!("{date} {}", f.month(month))
        }
        _ => escape(key),
    }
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

fn agents(f: Frame, u: &UsageView) -> String {
    let currency = u.currency.as_deref();
    let mut rows = String::new();
    for a in &u.agents {
        let r: &Row = &a.row;
        let _ = write!(
            rows,
            r#"<tr><td><b>{}</b></td><td>{}</td><td>{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td></tr>"#,
            escape(&a.name),
            escape(&a.account),
            escape(&a.project),
            money(f, currency, r.share_cents),
            big(f, r.total),
            big(f, r.output),
            share(r.subagent_tokens, r.total),
            r.bus,
            r.direct.map_or_else(|| "—".to_string(), |n| n.to_string()),
        );
    }
    table_card(
        f,
        f.t("Who spends what", "Кто сколько тратит"),
        &[
            (f.t("Agent", "Агент"), false),
            (f.t("Account", "Аккаунт"), false),
            (f.t("Project", "Проект"), false),
            (f.t("Share of subscription", "Доля подписки"), true),
            (f.t("Tokens", "Токенов"), true),
            (f.t("Written", "Написано"), true),
            (f.t("Subagents", "Субагенты"), true),
            ("chappe", true),
            (f.t("Direct", "Напрямую"), true),
        ],
        &rows,
    )
}

fn projects(f: Frame, u: &UsageView) -> String {
    let currency = u.currency.as_deref();
    let rows: String = u
        .projects
        .iter()
        .map(|r| {
            format!(
                r#"<tr><td><b>{}</b></td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td></tr>"#,
                escape(&r.key),
                money(f, currency, r.share_cents),
                big(f, r.total),
                r.bus
            )
        })
        .collect();
    table_card(
        f,
        f.t("By project", "По проектам"),
        &[
            (f.t("Project", "Проект"), false),
            (f.t("Share of subscription", "Доля подписки"), true),
            (f.t("Tokens", "Токенов"), true),
            ("chappe", true),
        ],
        &rows,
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

fn goal(f: Frame, value: Option<i64>, target: i64) -> (String, String) {
    match value {
        Some(v) => (
            format!("{v} %"),
            format!(
                r#"<span class="pill {}">{} {target} %</span>"#,
                if v >= target { "good" } else { "warn" },
                f.t("goal", "цель")
            ),
        ),
        None => ("—".to_string(), f.t("no data", "нет данных").to_string()),
    }
}

fn delivery(f: Frame, d: &Delivery, th: &Thresholds) -> String {
    let (in_time, in_time_note) = goal(f, d.in_time, th.delivery_goal);
    let (answered, answered_note) =
        goal(f, percent(d.answered as i64, d.asks as i64), th.answer_goal);
    let (woken, woken_note) = goal(f, percent(d.woken, d.wake_tries), th.wake_goal);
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
            &woken_note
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

/// The share delivered in time by day, with the goal as a dashed line.
fn line(f: Frame, th: &Thresholds, days: &[(i64, Option<i64>, usize)]) -> String {
    const W: i64 = 420;
    const H: i64 = 190;
    let y = |v: i64| H - 28 - v * (H - 50) / 100;
    let step = (W - 40) / (days.len().max(2) as i64 - 1).max(1);
    let points: Vec<String> = days
        .iter()
        .enumerate()
        .filter_map(|(i, d)| Some(format!("{},{}", 20 + i as i64 * step, y(d.1?))))
        .collect();
    let labels: String = days
        .iter()
        .enumerate()
        .map(|(i, d)| {
            format!(
                r#"<text x="{}" y="{}" text-anchor="middle">{}</text>"#,
                20 + i as i64 * step,
                H - 8,
                f.day(d.0)
            )
        })
        .collect();
    let rows: String = days
        .iter()
        .map(|d| {
            let share = d.1.map_or_else(|| "—".to_string(), |v| format!("{v} %"));
            format!(
                r#"<tr><td>{}</td><td class="n">{share}</td><td class="n">{}</td></tr>"#,
                f.day(d.0),
                d.2
            )
        })
        .collect();
    let title = format!(
        "{} {}, %",
        f.t("Delivered within", "Доставлено за"),
        f.span(th.delivery_target)
    );
    format!(
        r#"<div class="chart"><h2>{title}</h2><svg viewBox="0 0 {W} {H}" role="img" aria-label="{title}"><line class="goal" x1="10" x2="{x2}" y1="{gy}" y2="{gy}"/><text x="14" y="{ty}">{} {}</text><polyline class="trend" points="{}"/>{labels}</svg><details class="data"><summary>{}</summary><div class="scroll"><table><tr><th>{}</th><th class="n">%</th><th class="n">{}</th></tr>{rows}</table></div></details></div>"#,
        f.t("goal", "цель"),
        th.delivery_goal,
        points.join(" "),
        f.t("As a table", "Таблицей"),
        f.t("Day", "День"),
        f.t("Messages", "Сообщений"),
        x2 = W - 10,
        gy = y(th.delivery_goal),
        ty = y(th.delivery_goal) - 6,
    )
}

fn logs(f: Frame, other: &OtherLogs<'_>, now: i64) -> String {
    let refusals: String = other
        .refusals
        .iter()
        .map(|(reason, n)| {
            format!(
                r#"<tr><td>{}</td><td class="n">{n}</td></tr>"#,
                escape(reason)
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
                escape(&w.outcome),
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
