use super::*;

#[test]
fn closes_reads_the_keywords_the_forges_read() {
    let cases: &[(&str, &[i64])] = &[
        ("Closes #12", &[12]),
        ("closes #12", &[12]),
        ("Fixes: #3", &[3]),
        ("fix #4, resolves #5 and closed #6", &[4, 5, 6]),
        ("Resolved #7.", &[7]),
        ("Fix the login page (fixes #21)", &[21]),
        ("FIXED #8\nResolve #9", &[8, 9]),
        // The same issue twice is one.
        ("Closes #1. Fixes #1", &[1]),
        // A bare reference or a list after one keyword closes nothing more (as on GitHub).
        ("See #10", &[]),
        ("Closes #11, #12", &[11]),
        // A keyword inside a word, another repository, or no number.
        ("encloses #13", &[]),
        ("prefixes #14", &[]),
        ("Closes acme/other#15", &[]),
        ("Closes #", &[]),
        ("Closes #0", &[]),
        ("Closes #abc", &[]),
        ("", &[]),
    ];
    for (text, want) in cases {
        assert_eq!(closes(text), *want, "{text:?}");
    }
}

#[test]
fn closes_is_bounded() {
    let text: String = (1..=100).map(|n| format!("Closes #{n} ")).collect();
    assert_eq!(closes(&text).len(), MAX_CLOSES);
}

#[test]
fn a_name_is_one_short_line() {
    assert_eq!(short("  a\nb\tc  ", 10), "a b c");
    assert_eq!(short("abcdef", 4), "abc…");
    assert_eq!(short("", 4), "");
}

#[test]
fn a_list_is_bounded_and_drops_empty_names() {
    let many: Vec<String> = (0..30).map(|n| format!("label-{n}")).collect();
    let out = names(many.iter().map(String::as_str));
    assert_eq!(out.len(), MAX_NAMES);
    assert_eq!(out[0], "label-0");
    assert_eq!(names(["", " ", "x"].into_iter()), vec!["x".to_string()]);
}

#[test]
fn a_kind_and_a_state_have_stable_names() {
    for k in [TaskKind::Issue, TaskKind::Pull] {
        assert_eq!(TaskKind::parse(k.as_str()), Some(k));
    }
    for s in [ForgeState::Open, ForgeState::Closed, ForgeState::Merged] {
        assert_eq!(ForgeState::parse(s.as_str()), Some(s));
    }
    assert_eq!(TaskKind::parse("mr"), None);
    assert_eq!(ForgeState::parse("draft"), None);
}
