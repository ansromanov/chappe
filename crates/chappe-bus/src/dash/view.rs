//! The HTML of the pages: the frame, the texts in two languages and the small pieces. Every
//! stored text goes through [`escape`]; styles are classes only, the policy of the page allows
//! no inline style.

mod live;
mod metrics;
mod now;
mod sessions;

use std::fmt::Write;

pub use live::live_page;
pub use metrics::{OtherLogs, metrics_page};
pub use now::now_page;
pub use sessions::{SessionFilter, sessions_page};

use super::settings::Language;
use crate::html::{escape, path_escape};

/// What the frame of a page needs.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub ru: bool,
    /// Seconds between refreshes of the page.
    pub refresh: i64,
    /// Items on the notification list the owner has not seen.
    pub unseen: i64,
}

impl Frame {
    /// The setting, else the first language the browser asks for.
    pub fn russian(setting: Language, accept: Option<&str>) -> bool {
        match setting {
            Language::En => false,
            Language::Ru => true,
            Language::Auto => accept.is_some_and(|a| {
                a.split(',')
                    .next()
                    .is_some_and(|first| first.trim().to_ascii_lowercase().starts_with("ru"))
            }),
        }
    }

    pub fn t(self, en: &'static str, ru: &'static str) -> &'static str {
        if self.ru { ru } else { en }
    }

    /// "1 min", "2 ч": a length of time.
    pub fn span(self, secs: i64) -> String {
        let s = secs.max(0);
        let (n, en, ru) = match s {
            0..=59 => (s, "s", "с"),
            60..=3599 => (s / 60, "min", "мин"),
            3600..=86_399 => (s / 3600, "h", "ч"),
            _ => (s / 86_400, "d", "д"),
        };
        format!("{n} {}", if self.ru { ru } else { en })
    }

    /// "just now", "5 мин назад".
    pub fn ago(self, at: i64, now: i64) -> String {
        let secs = now - at;
        if secs < 60 {
            return self.t("just now", "только что").to_string();
        }
        match self.ru {
            true => format!("{} назад", self.span(secs)),
            false => format!("{} ago", self.span(secs)),
        }
    }

    /// "1 message", "2 сообщения", "5 сообщений".
    pub fn count(self, n: usize, en: [&str; 2], ru: [&str; 3]) -> String {
        let word = if self.ru {
            match (n % 10, n % 100) {
                (1, h) if h != 11 => ru[0],
                (2..=4, h) if !(12..=14).contains(&h) => ru[1],
                _ => ru[2],
            }
        } else {
            en[usize::from(n != 1)]
        };
        format!("{n} {word}")
    }

    /// The kind of a message in words.
    pub fn kind(self, kind: &str) -> &'static str {
        match kind {
            "ask" => self.t("Question", "Вопрос"),
            "answer" => self.t("Answer", "Ответ"),
            "notice" => self.t("Change", "Изменение"),
            "owner" => self.t("To you", "Тебе"),
            _ => self.t("Announcement", "Объявление"),
        }
    }

    pub fn who(self, name: &str) -> String {
        if name == crate::message::OWNER {
            self.t("you", "ты").to_string()
        } else {
            escape(name)
        }
    }

    /// The short name of month `1..=12`.
    pub fn month(self, month: u32) -> &'static str {
        const EN: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        const RU: [&str; 12] = [
            "янв", "фев", "мар", "апр", "мая", "июн", "июл", "авг", "сен", "окт", "ноя", "дек",
        ];
        let names = if self.ru { &RU } else { &EN };
        names[(month as usize).clamp(1, 12) - 1]
    }

    /// "23 дек" for a UTC day number.
    pub fn day(self, day: i64) -> String {
        let (_, month, date) = crate::usage::money::date(day);
        format!("{date} {}", self.month(month))
    }
}

const SECTIONS: [(&str, &str, &str); 4] = [
    ("/", "Now", "Сейчас"),
    ("/live", "Messages", "Сообщения"),
    ("/sessions", "Sessions", "Сессии"),
    ("/stats", "Metrics", "Метрики"),
];

/// The frame of a page: the brand, the four sections and the body in `#view`.
pub fn shell(f: Frame, path: &str, title: &str, body: &str) -> String {
    let mut nav = String::new();
    for (href, en, ru) in SECTIONS {
        let current = if href == path {
            r#" aria-current="page""#
        } else {
            ""
        };
        let _ = write!(nav, r#"<a href="{href}"{current}>{}</a>"#, f.t(en, ru));
    }
    let badge = if f.unseen > 0 {
        format!(r#" <span class="pill bad">{}</span>"#, f.unseen)
    } else {
        String::new()
    };
    format!(
        r##"<!doctype html>
<html lang="{lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<title>{title} — chappe</title>
<link rel="stylesheet" href="/dash.css">
</head>
<body data-refresh="{refresh}">
<div class="wrap">
<header>
<div class="brand"><svg viewBox="0 0 26 26" aria-hidden="true"><path d="M13 25V9M6 9h14M6 9L3 3M20 9l3 6"/></svg>chappe</div>
<nav aria-label="{sections}">{nav}</nav>
<div class="more"><a href="/notifications">{notes}{badge}</a><a href="/hosts">{hosts}</a><a href="/tasks">{tasks}</a></div>
</header>
<main id="view">{body}</main>
</div>
<script src="/dash.js" defer></script>
</body>
</html>
"##,
        lang = f.t("en", "ru"),
        title = escape(title),
        refresh = f.refresh,
        sections = f.t("Sections", "Разделы"),
        notes = f.t("Notifications", "Уведомления"),
        hosts = f.t("Hosts", "Машины"),
        tasks = f.t("Tasks", "Задачи"),
    )
}

/// A heading of a section with a note on its right.
pub fn top(title: &str, note: &str) -> String {
    format!(r#"<div class="top"><h2>{title}</h2><span class="note">{note}</span></div>"#)
}

/// A button that posts an owner action; `back` is the page to return to.
pub fn action(url: &str, label: &str, back: &str, fields: &[(&str, &str)]) -> String {
    let mut inputs = format!(
        r#"<input type="hidden" name="back" value="{}">"#,
        escape(back)
    );
    for (name, value) in fields {
        let _ = write!(
            inputs,
            r#"<input type="hidden" name="{name}" value="{}">"#,
            escape(value)
        );
    }
    format!(
        r#"<form method="post" action="{url}">{inputs}<button type="submit">{label}</button></form>"#
    )
}

/// A link that looks like a button.
pub fn button_link(href: &str, label: &str) -> String {
    format!(r#"<a class="button" href="{href}">{label}</a>"#)
}

pub fn session_url(handle: &str) -> String {
    format!("/s/{}", path_escape(handle))
}
