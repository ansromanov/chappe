//! What the commands print: the reports of a sent message, a reply and a take.

use super::*;

pub(super) fn who(receivers: &[ReceiverRow]) -> String {
    match receivers {
        [] => "the owner".to_string(),
        [one] => one.handle.clone(),
        many => format!("{} sessions", many.len()),
    }
}

pub(super) fn sent_asks_report(rows: &[SentAskRow]) -> String {
    if rows.is_empty() {
        return "no recent asks\n".into();
    }
    let mut out = String::new();
    for row in rows {
        let to = row.to.as_deref().unwrap_or("receiver");
        let at = row.at.map_or(String::new(), |at| format!(" at unix {at}"));
        let deadline = row
            .reply_by
            .map_or(String::new(), |by| format!("; deadline unix {by}"));
        out.push_str(&format!(
            "#{} {} to {}{at}{deadline}\n",
            row.id, row.state, to
        ));
    }
    out
}

/// What to print for a message that was sent, or only looked at.
pub(super) fn sent_report(row: &SentRow, kind: &str) -> String {
    if !row.dry_run {
        let to = if matches!(kind, "owner" | "approve") || row.route.as_deref() == Some("owner") {
            "the owner".to_string()
        } else if row.route.as_deref() == Some("queued") {
            "the next session of that role".to_string()
        } else {
            who(&row.receivers)
        };
        let wake = match row.wake.as_deref() {
            Some("requested") => {
                "The session is idle: the host of its machine was asked to wake it.\n"
            }
            Some("waiter") => {
                "The session is idle and waits for messages: it gets this within seconds.\n"
            }
            Some("pending") => {
                "The session is idle: a wake is already on its way and will carry this too.\n"
            }
            Some("limit") => {
                "The session was woken twice in the last hour: this waits for its next checkpoint.\n"
            }
            Some("no_host") => {
                "No host daemon is running on its machine: the session sees this at its next checkpoint.\n"
            }
            _ => "",
        };
        let fallback = match row.route.as_deref() {
            Some("owner") => {
                "Nobody works on that branch now (no session, or it has ended): the owner gets it.\n"
            }
            Some("developers") => {
                "Nobody works on that branch now: offered to the project's developers; the first to run `chappe take` owns it.\n"
            }
            Some("queued") => {
                "Nobody holds that role now (or the session ended): queued for the next session that registers with it, up to a day.\n"
            }
            _ => "",
        };
        return format!(
            "sent #{} to {} in {}/{}\n{fallback}{wake}",
            row.id.unwrap_or(0),
            to,
            row.project,
            row.topic
        );
    }
    let mut out = String::from("Not sent yet. Who would get it (the board):\n");
    for r in &row.receivers {
        let issue = r.issue.as_deref().unwrap_or("-");
        let state = if r.active { "active" } else { "idle" };
        out.push_str(&format!(
            "  {}  {}  roles {}  issue {}  {}\n",
            r.handle,
            r.agent,
            r.roles.join(","),
            issue,
            state
        ));
    }
    out.push_str(&format!(
        "\nThe message, in {}/{}:\n{}\n\n",
        row.project, row.topic, row.text
    ));
    if !row.similar.is_empty() {
        out.push_str("This was asked before, and answered:\n");
        for s in &row.similar {
            out.push_str(&format!(
                "  #{} {}\n     -> {}\n",
                s.id, s.question, s.answer
            ));
        }
        out.push_str("If that answers it, do not ask again.\n\n");
    }
    out.push_str(
        "Look at the board and at the issue of that area first. If the answer is there, do not ask.\nIf it is not, send the same command again with --send.\n",
    );
    out
}

/// What to print for a line written in a thread.
pub(super) fn replied_report(r: &RepliedRow) -> String {
    let head = format!("replied in the thread of #{} (message #{})", r.thread, r.id);
    if r.receivers.is_empty() {
        return format!("{head}: no other session works there now; the owner sees it on the page");
    }
    format!(
        "{head}: {} will see it at their next inbox; nobody is woken",
        r.receivers.join(", ")
    )
}

/// What to print for a notice the session took.
pub(super) fn taken_report(t: &TakenRow) -> String {
    let short: String = t.head.chars().take(12).collect();
    format!(
        "took {} at {short} ({}, message #{}): it is yours now; the others no longer get it",
        t.pull, t.reason, t.id
    )
}
