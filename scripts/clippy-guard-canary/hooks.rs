//! The clippy guard's canary for `chappe-hooks` (see `scripts/clippy-guard-canary.sh`): it
//! names every HTTP path that `clippy.toml` disallows, outside the `http.rs` adapter. It is
//! never part of the build; the script copies it into a throwaway copy of the workspace and
//! expects clippy to reject each path.
#![allow(dead_code, unused_variables)]

fn ureq_types<B>(_: &ureq::Agent, _: &ureq::RequestBuilder<B>, _: &ureq::Body, _: &ureq::Error) {}

fn ureq_calls() {
    let url = "http://canary.invalid/";
    let _ = ureq::get(url);
    let _ = ureq::post(url);
    let _ = ureq::put(url);
    let _ = ureq::patch(url);
    let _ = ureq::delete(url);
    let _ = ureq::head(url);
}
