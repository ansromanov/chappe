//! The reference in `docs/metrics.md` and the dashboard in `docs/grafana/chappe.json` follow the
//! series the service declares: a new series without a line in the reference, or a panel that asks
//! for a series that does not exist, fails here.

use std::collections::BTreeSet;
use std::path::PathBuf;

use chappe_bus::metrics::SERIES;
use chappe_bus::store::Store;

fn doc(path: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs")
        .join(path);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// Every `chappe_...` word in `text`.
fn names(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while let Some(at) = text[i..].find("chappe_") {
        let start = i + at;
        let mut end = start;
        while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
            end += 1;
        }
        out.insert(text[start..end].to_string());
        i = end;
    }
    out
}

/// A name as a query may write it: a histogram's own series, or a counter's.
fn known(name: &str) -> bool {
    SERIES.iter().any(|s| {
        name == s.name
            || ["_bucket", "_sum", "_count"]
                .iter()
                .any(|suffix| name == format!("{}{suffix}", s.name))
    })
}

#[test]
fn every_series_is_in_the_reference_with_its_labels() {
    let reference = doc("metrics.md");
    for s in SERIES {
        let row = reference
            .lines()
            .find(|l| l.starts_with(&format!("| `{}`", s.name)))
            .unwrap_or_else(|| panic!("docs/metrics.md has no row for {}", s.name));
        for label in s.labels {
            assert!(
                row.contains(&format!("`{label}`")),
                "{}: the row lacks the label {label}",
                s.name
            );
        }
    }
}

#[test]
fn the_reference_names_no_series_that_does_not_exist() {
    for name in names(&doc("metrics.md")) {
        assert!(
            known(&name) || name == "chappe_tokens_total",
            "docs/metrics.md names {name}, which the service does not declare"
        );
    }
}

#[test]
fn the_dashboard_is_json_and_asks_only_for_declared_series() {
    let text = doc("grafana/chappe.json");
    let json: serde_json::Value =
        serde_json::from_str(&text).expect("docs/grafana/chappe.json is not JSON");
    assert!(json["panels"].as_array().is_some_and(|p| !p.is_empty()));
    for name in names(&text) {
        assert!(
            known(&name),
            "the dashboard asks for {name}, which the service does not declare"
        );
    }
}

#[test]
fn what_a_scrape_writes_is_declared() {
    let store = Store::open_in_memory().unwrap();
    store.ensure_projects(&["all".into()]).unwrap();
    let out = store.scrape(1_800_000_000).unwrap();
    for name in names(&out) {
        assert!(
            known(&name),
            "a scrape writes {name}, which is not in SERIES"
        );
    }
}
