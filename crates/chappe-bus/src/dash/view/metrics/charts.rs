//! The two charts of the Metrics page, inline SVG with a table behind them.

use std::fmt::Write;

use super::big;
use crate::dash::model::Thresholds;
use crate::dash::view::Frame;

/// Every how many days of a chart one is named: a chart is wide enough for eight names.
fn label_every(days: usize) -> usize {
    days.div_ceil(8).max(1)
}

/// Two series stacked by day.
pub(super) fn chart(f: Frame, title: &str, names: [&str; 2], days: &[(i64, i64, i64)]) -> String {
    const W: i64 = 420;
    const H: i64 = 190;
    let max = days.iter().map(|d| d.1 + d.2).max().unwrap_or(0).max(1);
    let step = (W - 20) / (days.len().max(1) as i64);
    let mut bars = String::new();
    let mut rows = String::new();
    let every = label_every(days.len());
    for (i, (day, a, b)) in days.iter().enumerate() {
        let x = 10 + i as i64 * step + step / 2;
        let height = |n: i64| n * (H - 50) / max;
        let (ha, hb) = (height(*a), height(*b));
        let base = H - 28;
        let label = f.day(*day);
        let axis = if (days.len() - 1 - i).is_multiple_of(every) {
            label.as_str()
        } else {
            ""
        };
        let _ = write!(
            bars,
            r#"<rect class="f-accent" x="{bx}" y="{ay}" width="{w}" height="{ha}"/><rect class="f-warn" x="{bx}" y="{by}" width="{w}" height="{hb}"/><text x="{x}" y="{ty}" text-anchor="middle">{total}</text><text x="{x}" y="{ly}" text-anchor="middle">{axis}</text>"#,
            bx = x - step / 3,
            w = (step * 2 / 3).max(2),
            ay = base - ha,
            by = base - ha - hb,
            ty = base - ha - hb - 5,
            total = if every == 1 {
                big(f, a + b)
            } else {
                String::new()
            },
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

/// The share delivered in time by day, with the goal as a dashed line.
pub(super) fn line(f: Frame, th: &Thresholds, days: &[(i64, Option<i64>, usize)]) -> String {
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
        .filter(|(i, _)| (days.len() - 1 - i).is_multiple_of(label_every(days.len())))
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
