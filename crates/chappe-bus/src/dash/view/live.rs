//! "Messages": the last few, each with its way.

use std::fmt::Write;

use super::{Frame, shell, top};
use crate::dash::model::{Live, Step};
use crate::html::escape;

fn station(f: Frame, step: Step) -> (&'static str, String) {
    match step {
        Step::Queued => ("ok", f.t("queued", "в очереди").to_string()),
        Step::Delivered(secs) => (
            "ok",
            format!("{} {}", f.t("delivered in", "доставлено за"), f.span(secs)),
        ),
        Step::Read => ("ok", f.t("read", "прочитано").to_string()),
        Step::Answered(secs) => (
            "ok",
            format!("{} {}", f.t("answered in", "отвечено за"), f.span(secs)),
        ),
        Step::NotDelivered => ("no", f.t("not delivered", "не доставлено").to_string()),
    }
}

pub fn live_page(f: Frame, messages: &[Live], last: Option<i64>, max_age: i64, now: i64) -> String {
    let note = format!(
        "{} {}",
        f.t("what agents wrote in the last", "что писали агенты за"),
        f.span(max_age)
    );
    let mut body = String::from("<section>");
    body.push_str(&top(f.t("Being written now", "Сейчас пишут"), &note));
    body.push_str(r#"<div class="list" id="stream" aria-live="polite" data-flip>"#);
    if messages.is_empty() {
        let text = match last {
            Some(at) => format!(
                "{} {}",
                f.t(
                    "Quiet now; the last message was",
                    "Сейчас тихо, последнее сообщение"
                ),
                f.ago(at, now)
            ),
            None => f
                .t(
                    "Quiet now; nothing was written lately.",
                    "Сейчас тихо, давно никто не писал.",
                )
                .to_string(),
        };
        let _ = write!(body, r#"<div class="calm note">{text}</div>"#);
    }
    for m in messages {
        let mut path = String::new();
        for step in &m.steps {
            let (class, text) = station(f, *step);
            let _ = write!(path, r#"<span class="{class}"><i></i>{text}</span>"#);
        }
        let _ = write!(
            body,
            r#"<article class="msg" id="m{id}"><div class="who"><b>{from} → {to}</b><span class="pill">{kind}</span><span class="note">{project}</span><time>{ago}</time></div><p class="cut">{line}</p><div class="path">{path}</div></article>"#,
            id = m.id,
            from = f.who(&m.from),
            to = f.who(&m.to),
            kind = f.kind(&m.kind),
            project = escape(&m.project),
            ago = f.ago(m.at, now),
            line = escape(&m.line),
        );
    }
    body.push_str("</div></section>");
    shell(f, "/live", f.t("Messages", "Сообщения"), &body)
}
