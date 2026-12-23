//! `chappe lease`, `quiet` and `watch`: the service answers each with a line to print.

use super::args::{Command, Lease, Quiet};
use super::*;

#[derive(Deserialize)]
struct Said {
    ok: bool,
    text: String,
}

/// Prints what the service said; returns the exit status.
pub(crate) fn print(body: &str, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match serde_json::from_str::<Said>(body) {
        Ok(Said { ok: true, text }) => {
            let _ = writeln!(out, "{text}");
            0
        }
        Ok(Said { ok: false, text }) => {
            let _ = writeln!(err, "chappe: {text}");
            1
        }
        Err(_) => {
            let _ = writeln!(err, "chappe: the service sent an unexpected answer");
            1
        }
    }
}

pub(crate) fn send(client: &Client, command: Command, env: &Env) -> Result<Reply, String> {
    match command {
        Command::Lease(l) => lease(client, l, env),
        Command::Quiet(q) => quiet(client, q, env),
        Command::Watch { pull, handle } => {
            let handle = handle_of(handle, env)?;
            Ok(client.post_json(
                "/v1/watch",
                &serde_json::json!({"handle": handle, "pull": pull}),
            ))
        }
        _ => Err("not a coordination command".into()),
    }
}

fn lease(client: &Client, l: Lease, env: &Env) -> Result<Reply, String> {
    if l.action == "list" {
        let q = query(l.project.as_deref(), None, None);
        return Ok(client.get(&format!("/v1/leases{q}")));
    }
    let handle = handle_of(l.handle, env)?;
    if l.action == "release" {
        let body = serde_json::json!({"handle": handle, "resource": l.resource});
        return Ok(client.post_json("/v1/leases/release", &body));
    }
    let held_for = l.held_for.ok_or("lease needs --for (how long, like 30m)")?;
    let body = serde_json::json!({
        "handle": handle,
        "resource": l.resource,
        "mode": l.action,
        "for": held_for,
        "wait": l.wait,
    });
    Ok(client.post_json("/v1/leases", &body))
}

fn quiet(client: &Client, q: Quiet, env: &Env) -> Result<Reply, String> {
    let handle = handle_of(q.handle, env)?;
    if matches!(q.word.as_str(), "ready" | "busy") {
        if q.word == "busy" && q.busy_for.is_none() {
            return Err("quiet busy needs --for (how much longer, like 30m)".into());
        }
        let body = serde_json::json!({
            "handle": handle,
            "id": q.id,
            "busy_for": q.busy_for.filter(|_| q.word == "busy"),
        });
        return Ok(client.post_json("/v1/quiet/answer", &body));
    }
    let by = q.by.ok_or("quiet needs --by (the deadline, like 15m)")?;
    let why = q.why.ok_or("quiet needs --why")?;
    let body = serde_json::json!({"handle": handle, "host": q.word, "by": by, "why": why});
    Ok(client.post_json("/v1/quiet", &body))
}
