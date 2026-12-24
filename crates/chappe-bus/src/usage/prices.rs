//! Prices: list prices per model (which are also the weights of usage) and the subscription
//! prices and labels of accounts. All of it is configuration with a "valid from" date
//! (`CHAPPE_USAGE_FILE`); only list prices are shipped, never a subscription price.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::money::parse_date;
use crate::storage::UsageRow;

/// What is shipped, in USD per million tokens: model, input, cache read, cache write kept for
/// 5 minutes, cache write kept for an hour, output. Anthropic first-party list prices as read on
/// 2026-12-24 (platform.claude.com pricing; Claude Haiku 5.5 at the rate for prompts up to
/// 100,000 tokens) and OpenAI standard, short-context prices read on 2026-12-23
/// (developers.openai.com/api/docs/pricing; input price where no cache write is listed; no
/// separate price for an hour).
const SHIPPED: &[(&str, f64, f64, f64, f64, f64)] = &[
    ("claude-fable-5-2", 8.0, 0.2, 10.0, 16.0, 40.0),
    ("claude-fable-5-1", 10.0, 0.25, 12.5, 20.0, 50.0),
    ("claude-fable-5", 10.0, 1.0, 12.5, 20.0, 50.0),
    ("claude-opus-5-6", 4.0, 0.2, 5.0, 8.0, 20.0),
    ("claude-opus-5-5", 4.0, 0.2, 5.0, 8.0, 20.0),
    ("claude-opus-5", 5.0, 0.5, 6.25, 10.0, 25.0),
    ("claude-opus-4-8", 5.0, 0.5, 6.25, 10.0, 25.0),
    ("claude-opus-4-7", 5.0, 0.5, 6.25, 10.0, 25.0),
    ("claude-opus-4-6", 5.0, 0.5, 6.25, 10.0, 25.0),
    ("claude-sonnet-5-6", 2.0, 0.1, 2.5, 4.0, 10.0),
    ("claude-sonnet-5-5", 2.0, 0.1, 2.5, 4.0, 10.0),
    ("claude-sonnet-5", 2.0, 0.2, 2.5, 4.0, 10.0),
    ("claude-sonnet-4-6", 3.0, 0.3, 3.75, 6.0, 15.0),
    ("claude-haiku-5-5", 0.1, 0.01, 0.125, 0.2, 0.5),
    ("claude-haiku-4-5", 1.0, 0.1, 1.25, 2.0, 5.0),
    ("gpt-6.3-astra", 8.0, 0.4, 10.0, 10.0, 40.0),
    ("gpt-6.2-astra", 8.0, 0.4, 10.0, 10.0, 40.0),
    ("gpt-6-astra", 10.0, 1.0, 12.5, 12.5, 50.0),
    ("gpt-6.2-sol", 2.0, 0.1, 2.5, 2.5, 10.0),
    ("gpt-6.1-sol", 2.0, 0.1, 2.5, 2.5, 10.0),
    ("gpt-6-sol", 2.0, 0.2, 2.5, 2.5, 10.0),
    ("gpt-6.1-terra", 1.0, 0.05, 1.25, 1.25, 5.0),
    ("gpt-6-luna", 0.1, 0.01, 0.125, 0.125, 0.5),
    ("gpt-5.6-sol", 5.0, 0.5, 6.25, 6.25, 30.0),
    ("gpt-5.6-terra", 2.0, 0.2, 2.5, 2.5, 12.0),
    ("gpt-5.6-luna", 0.2, 0.02, 0.25, 0.25, 1.2),
    ("gpt-5.5", 5.0, 0.5, 5.0, 5.0, 30.0),
    ("gpt-5.4", 2.5, 0.25, 2.5, 2.5, 15.0),
    ("gpt-5.4-mini", 0.75, 0.075, 0.75, 0.75, 4.5),
    ("gpt-5.4-nano", 0.2, 0.02, 0.2, 0.2, 1.25),
    ("gpt-5.3-codex", 1.75, 0.175, 1.75, 1.75, 14.0),
    ("gpt-5.2", 1.75, 0.175, 1.75, 1.75, 14.0),
    ("gpt-5.1", 1.25, 0.125, 1.25, 1.25, 10.0),
];

/// The weights of a model nobody gave a price: between the others, and marked as assumed.
const ASSUMED: PerMillion = PerMillion {
    input: 2.0,
    cache_read: 0.2,
    cache_write: 2.5,
    cache_write_1h: None,
    output: 10.0,
};

#[derive(Clone, Debug, Default)]
pub struct Prices {
    pub currency: Option<String>,
    pub accounts: BTreeMap<String, Account>,
    /// The configured prices; the shipped ones count where there is none.
    models: Vec<ModelPrice>,
}

#[derive(Clone, Debug, Default)]
pub struct Account {
    pub label: String,
    /// `(from day, cents a month)`, in the order of the days.
    monthly: Vec<(i64, i64)>,
}

impl Account {
    /// The monthly price in cents on `day`.
    pub fn monthly_on(&self, day: i64) -> Option<i64> {
        let from = self.monthly.iter().rev().find(|(from, _)| *from <= day);
        from.map(|(_, cents)| *cents)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
pub struct PerMillion {
    pub input: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    /// A cache write kept for an hour; without it the price of `cache_write`.
    #[serde(default)]
    pub cache_write_1h: Option<f64>,
    pub output: f64,
}

impl PerMillion {
    pub fn one_hour(&self) -> f64 {
        self.cache_write_1h.unwrap_or(self.cache_write)
    }

    /// The price in USD of the tokens of a row.
    pub fn of(&self, r: &UsageRow) -> f64 {
        (self.input * r.input as f64
            + self.cache_read * r.cache_read as f64
            + self.cache_write * (r.cache_write - r.cache_write_1h) as f64
            + self.one_hour() * r.cache_write_1h as f64
            + self.output * r.output as f64)
            / 1_000_000.0
    }
}

#[derive(Clone, Debug)]
struct ModelPrice {
    model: String,
    from: i64,
    price: PerMillion,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    currency: Option<String>,
    #[serde(default)]
    accounts: BTreeMap<String, FileAccount>,
    #[serde(default)]
    models: Vec<FileModel>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileAccount {
    #[serde(default)]
    label: String,
    #[serde(default)]
    monthly: Vec<FileMonthly>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileMonthly {
    from: String,
    price: f64,
}

#[derive(Deserialize)]
struct FileModel {
    model: String,
    from: String,
    #[serde(flatten)]
    price: PerMillion,
}

/// Whether the price of `name` is the price of `model`: the same id, or the id with a date or
/// a variant after it (`-20…`, `[1m]`), never another model that starts the same way.
fn names(name: &str, model: &str) -> bool {
    model
        .strip_prefix(name)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with("-20") || rest.starts_with('['))
}

impl Prices {
    pub fn parse(text: &str) -> Result<Prices, String> {
        let file: File = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let day = |text: &str| parse_date(text).ok_or_else(|| format!("{text:?} is no date"));
        let mut accounts = BTreeMap::new();
        for (hash, a) in file.accounts {
            let mut monthly = Vec::new();
            for m in a.monthly {
                if !(0.0..1e9).contains(&m.price) {
                    return Err(format!("{}: not a price", m.price));
                }
                monthly.push((day(&m.from)?, (m.price * 100.0).round() as i64));
            }
            monthly.sort_unstable();
            accounts.insert(
                hash,
                Account {
                    label: a.label,
                    monthly,
                },
            );
        }
        let mut models = Vec::new();
        for m in file.models {
            models.push(ModelPrice {
                model: m.model,
                from: day(&m.from)?,
                price: m.price,
            });
        }
        models.sort_by_key(|m| m.from);
        Ok(Prices {
            currency: file.currency,
            accounts,
            models,
        })
    }

    /// The list price of `model` on `day`, when one is known.
    pub fn list(&self, model: &str, day: i64) -> Option<PerMillion> {
        let configured = self
            .models
            .iter()
            .rev()
            .find(|m| m.from <= day && names(&m.model, model));
        if let Some(m) = configured {
            return Some(m.price);
        }
        SHIPPED.iter().find(|s| names(s.0, model)).map(
            |&(_, input, cache_read, cache_write, hour, output)| PerMillion {
                input,
                cache_read,
                cache_write,
                cache_write_1h: Some(hour),
                output,
            },
        )
    }

    /// The weights of `model` on `day`, and whether they are assumed.
    pub fn weights(&self, model: &str, day: i64) -> (PerMillion, bool) {
        match self.list(model, day) {
            Some(p) => (p, false),
            None => (ASSUMED, true),
        }
    }

    pub fn label(&self, account: &str) -> Option<&str> {
        let label = &self.accounts.get(account)?.label;
        (!label.is_empty()).then_some(label.as_str())
    }
}
