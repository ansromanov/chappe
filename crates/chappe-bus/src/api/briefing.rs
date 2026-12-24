//! What a session is told when it registers.

use super::*;

/// Who else works in the project of `me` and on what, and the leases in force:
/// what a session should know before it touches anything. None when there is
/// nothing to say.
pub(super) fn briefing(state: &Shared, me: &Session, now: i64) -> Result<Option<String>, ApiError> {
    let filter = Filter {
        project: Some(&me.project),
        ..Filter::default()
    };
    let others: Vec<Session> = state
        .store
        .sessions(filter, now)?
        .into_iter()
        .filter(|s| s.handle != me.handle)
        .collect();
    let claims = state.store.claims().map_err(SessionError::Store)?;
    let leases = state.store.leases(now).map_err(SessionError::Store)?;
    let held = state.store.bus_leases_of(Some(&me.project), now)?;
    let restart = state.store.restart_note(&me.machine, &me.handle, now)?;
    if others.is_empty() && leases.is_empty() && held.is_empty() && restart.is_none() {
        return Ok(None);
    }
    let mut out = String::new();
    if !others.is_empty() {
        out.push_str(&format!("Working in project {} now:\n", me.project));
        for s in others.iter().take(8) {
            let name = s
                .name
                .as_deref()
                .map_or(String::new(), |n| format!(" \"{n}\""));
            let issue = s.issue.clone().or_else(|| {
                crate::forge::claim_of(s.branch.as_deref(), s.worktree.as_deref(), &claims)
                    .map(|c| format!("#{} {}", c.issue, c.title))
            });
            let issue = issue.map_or(String::new(), |i| format!(", task: {i}"));
            let branch = s
                .branch
                .as_deref()
                .filter(|b| !matches!(*b, "main" | "master"))
                .map_or(String::new(), |b| format!(", branch {b}"));
            out.push_str(&format!(
                "- {}{name} ({}){issue}{branch}, {}\n",
                s.handle,
                s.agent(),
                s.state(now).label()
            ));
        }
        if others.len() > 8 {
            out.push_str(&format!("- and {} more\n", others.len() - 8));
        }
    }
    for l in &leases {
        let kind = if l.kind == crate::forge::LeaseKind::Exclusive {
            "busy (exclusive lease)"
        } else {
            "in use"
        };
        out.push_str(&format!(
            "Resource \"{}\" {kind}: {}, until {} UTC ({}#{}).\n",
            l.title,
            l.agent,
            crate::message::format_hm(l.until),
            l.repo,
            l.issue
        ));
    }
    coord::brief(&mut out, me, &held, restart);
    out.push_str("Don't take on someone else's task or branch and don't change a busy resource; don't write to these sessions unless necessary.");
    Ok(Some(out))
}
