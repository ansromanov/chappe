use super::*;

#[test]
fn a_counter_is_written_with_its_help_type_and_sorted_labels() {
    let m = Metrics::new();
    m.inc(
        "chappe_http_requests_total",
        &[("status", "200"), ("route", "/healthz")],
    );
    m.inc(
        "chappe_http_requests_total",
        &[("route", "/healthz"), ("status", "200")],
    );
    m.inc(
        "chappe_http_requests_total",
        &[("route", "/nav"), ("status", "500")],
    );
    let out = m.render();
    assert!(out.contains("# HELP chappe_http_requests_total "), "{out}");
    assert!(
        out.contains("# TYPE chappe_http_requests_total counter\n"),
        "{out}"
    );
    // Labels come in the order of the series, whatever order the caller gave them.
    assert!(
        out.contains("chappe_http_requests_total{route=\"/healthz\",status=\"200\"} 2\n"),
        "{out}"
    );
    assert!(
        out.contains("chappe_http_requests_total{route=\"/nav\",status=\"500\"} 1\n"),
        "{out}"
    );
}

#[test]
fn label_values_are_escaped() {
    let m = Metrics::new();
    m.inc(
        "chappe_http_requests_total",
        &[("route", "a\"b\\c\nd"), ("status", "200")],
    );
    assert!(m.render().contains(r#"route="a\"b\\c\nd""#));
}

#[test]
fn a_histogram_has_cumulative_buckets_a_sum_and_a_count() {
    let m = Metrics::new();
    for secs in [0.001, 0.02, 0.02, 3.0] {
        m.observe(
            "chappe_http_request_duration_seconds",
            &[("route", "/nav")],
            secs,
        );
    }
    let out = m.render();
    let line = |le: &str| {
        format!("chappe_http_request_duration_seconds_bucket{{route=\"/nav\",le=\"{le}\"}}")
    };
    assert!(out.contains(&format!("{} 1\n", line("0.005"))), "{out}");
    assert!(out.contains(&format!("{} 3\n", line("0.025"))), "{out}");
    assert!(out.contains(&format!("{} 3\n", line("2.5"))), "{out}");
    assert!(out.contains(&format!("{} 4\n", line("+Inf"))), "{out}");
    assert!(out.contains("chappe_http_request_duration_seconds_count{route=\"/nav\"} 4\n"));
    assert!(
        out.contains("chappe_http_request_duration_seconds_sum{route=\"/nav\"} 3.041\n"),
        "{out}"
    );
}

#[test]
fn a_series_nobody_declared_or_a_label_it_does_not_have_is_ignored() {
    let m = Metrics::new();
    m.inc("chappe_nope_total", &[]);
    m.inc(
        "chappe_http_requests_total",
        &[("route", "/x"), ("status", "200"), ("handle", "dev-1a2b")],
    );
    m.inc("chappe_http_requests_total", &[("route", "/x")]);
    let out = m.render();
    assert!(!out.contains("nope") && !out.contains("dev-1a2b"), "{out}");
    assert!(
        !out.contains("route=\"/x\""),
        "a series with the wrong labels is not written: {out}"
    );
}

#[test]
fn build_info_names_the_version() {
    let out = Metrics::new().render();
    assert!(
        out.contains(&format!(
            "chappe_build_info{{version=\"{}\"}} 1\n",
            env!("CARGO_PKG_VERSION")
        )),
        "{out}"
    );
}

mod http {
    use crate::web::testutil::*;
    use axum::http::StatusCode;

    #[tokio::test]
    async fn requests_are_counted_by_route_pattern_and_status() {
        let (app, state) = app();
        call(&app, get_req("/healthz")).await;
        call(&app, get_req("/m/12")).await;
        call(&app, get_req("/m/13")).await;
        let (status, _, _) = call(&app, get_req("/nowhere/at/all")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let out = state.store.metrics().render();
        assert!(
            out.contains("chappe_http_requests_total{route=\"/healthz\",status=\"200\"} 1\n"),
            "{out}"
        );
        // Two ids, one series: the pattern is the label, never the path.
        assert!(
            out.contains("route=\"/m/{id}\",status=\"303\"} 2\n")
                || out.contains("route=\"/m/{id}\",status=\"404\"} 2\n"),
            "{out}"
        );
        assert!(!out.contains("/m/12") && !out.contains("nowhere"), "{out}");
        assert!(
            out.contains("chappe_http_requests_total{route=\"unmatched\",status=\"404\"} 1\n"),
            "{out}"
        );
        assert!(
            out.contains("chappe_http_request_duration_seconds_count{route=\"/healthz\"} 1\n"),
            "{out}"
        );
    }

    #[tokio::test]
    async fn the_scraper_gets_the_text_and_the_main_listener_has_no_metrics() {
        let (app, state) = app();
        call(&app, get_req("/healthz")).await;
        let (status, _, _) = call(&app, get_req("/metrics")).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "never on the port of the ingress"
        );
        let scraper = super::super::router(state);
        let (status, headers, body) = call(&scraper, get_req("/metrics")).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            headers[axum::http::header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("text/plain; version=0.0.4")
        );
        assert!(body.contains("chappe_http_requests_total"), "{body}");
        assert_eq!(
            call(&scraper, get_req("/")).await.0,
            StatusCode::NOT_FOUND,
            "nothing else is served there"
        );
    }
}
