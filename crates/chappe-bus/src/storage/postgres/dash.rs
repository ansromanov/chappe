//! The SQL of the dashboard area on PostgreSQL. [`on_both!`] exposes it as [`DashStore`] for
//! `Postgres` and `PostgresTx`.

use postgres::Client;

use super::{OnClient, on_both};
use crate::stats::WakeCount;
use crate::storage::dash::{DashMessage, DashPull, DashStore};
use crate::store::Result;

const MESSAGES: &str =
    "SELECT m.id, m.project, m.topic, m.kind, m.sender, m.sender_name, m.to_handle,
        m.target, m.text, m.created_at, m.reply_by, m.answers,
        COUNT(d.handle), COUNT(*) FILTER (WHERE d.state = 'delivered'),
        COUNT(*) FILTER (WHERE d.state = 'expired'),
        MIN(d.handed_at), MIN(d.delivered_at) FILTER (WHERE d.state = 'delivered'),
        (SELECT MIN(a.created_at) FROM messages a WHERE a.answers = m.id)
 FROM messages m LEFT JOIN deliveries d ON d.message_id = m.id
 WHERE m.created_at > $1 GROUP BY m.id ORDER BY m.id";

fn dash_messages(c: &mut Client, since: i64) -> Result<Vec<DashMessage>> {
    c.query(MESSAGES, &[&since])?
        .iter()
        .map(|r| {
            Ok(DashMessage {
                id: r.try_get(0)?,
                project: r.try_get(1)?,
                topic: r.try_get(2)?,
                kind: r.try_get(3)?,
                sender: r.try_get(4)?,
                sender_name: r.try_get(5)?,
                to_handle: r.try_get(6)?,
                target: r.try_get(7)?,
                text: r.try_get(8)?,
                created_at: r.try_get(9)?,
                reply_by: r.try_get(10)?,
                answers: r.try_get(11)?,
                deliveries: r.try_get(12)?,
                delivered: r.try_get(13)?,
                expired: r.try_get(14)?,
                handed_at: r.try_get(15)?,
                delivered_at: r.try_get(16)?,
                answered_at: r.try_get(17)?,
            })
        })
        .collect()
}

fn dash_queued(c: &mut Client) -> Result<Vec<(String, i64)>> {
    c.query(
        "SELECT handle, COUNT(*) FROM deliveries WHERE state IN ('queued', 'handed')
         GROUP BY handle ORDER BY handle COLLATE \"C\"",
        &[],
    )?
    .iter()
    .map(|r| Ok((r.try_get(0)?, r.try_get(1)?)))
    .collect()
}

fn dash_pulls(c: &mut Client, since: i64) -> Result<Vec<DashPull>> {
    c.query(
        "SELECT repo, number, branch, state, at FROM pull_seen WHERE at > $1
         ORDER BY repo COLLATE \"C\", number",
        &[&since],
    )?
    .iter()
    .map(|r| {
        Ok(DashPull {
            repo: r.try_get(0)?,
            number: r.try_get(1)?,
            branch: r.try_get(2)?,
            state: r.try_get(3)?,
            at: r.try_get(4)?,
        })
    })
    .collect()
}

fn dash_forge_events(c: &mut Client, since: i64) -> Result<Vec<(String, i64)>> {
    c.query(
        "SELECT repo, at FROM webhook_log
         WHERE at > $1 AND outcome = 'accepted' AND event IN ('pull', 'pushed', 'run', 'merged')
         ORDER BY at, repo COLLATE \"C\"",
        &[&since],
    )?
    .iter()
    .map(|r| Ok((r.try_get(0)?, r.try_get(1)?)))
    .collect()
}

fn dash_names(c: &mut Client) -> Result<Vec<(String, Option<String>, String)>> {
    c.query(
        "SELECT handle, name, project FROM sessions ORDER BY handle COLLATE \"C\"",
        &[],
    )?
    .iter()
    .map(|r| Ok((r.try_get(0)?, r.try_get(1)?, r.try_get(2)?)))
    .collect()
}

fn dash_wakes(c: &mut Client, since: i64) -> Result<Vec<WakeCount>> {
    c.query(
        "SELECT machine, outcome, COUNT(*) FROM wake_log
         WHERE at >= $1 AND at >= (SELECT MIN(at) FROM wake_log WHERE outcome = 'listener')
         GROUP BY machine, outcome ORDER BY machine COLLATE \"C\", outcome COLLATE \"C\"",
        &[&since],
    )?
    .iter()
    .map(|r| {
        Ok(WakeCount {
            machine: r.try_get(0)?,
            outcome: r.try_get(1)?,
            count: r.try_get(2)?,
        })
    })
    .collect()
}

fn requeue(c: &mut Client, id: i64, now: i64) -> Result<Vec<String>> {
    let oldest = now - crate::policy::globals::queue_ttl();
    let mut handles: Vec<String> = c
        .query(
            "UPDATE deliveries SET state = 'queued', handed_at = NULL, delivered_at = NULL,
                                   hands = 0
             WHERE message_id = $1 AND state <> 'delivered'
               AND EXISTS (SELECT 1 FROM messages WHERE id = $1 AND created_at >= $3
                           AND (reply_by IS NULL OR reply_by >= $2))
             RETURNING handle",
            &[&id, &now, &oldest],
        )?
        .iter()
        .map(|r| Ok(r.try_get(0)?))
        .collect::<Result<_>>()?;
    handles.sort();
    Ok(handles)
}

fn mark_all_read(c: &mut Client) -> Result<()> {
    c.execute(
        "INSERT INTO owner_reads (project, topic, last_id)
         SELECT project, topic, MAX(id) FROM messages GROUP BY project, topic
         ON CONFLICT (project, topic) DO UPDATE SET last_id = excluded.last_id",
        &[],
    )?;
    Ok(())
}

on_both! {
    impl DashStore {
        fn dash_messages(&self, since: i64) -> Result<Vec<DashMessage>> {
            self.on(move |c| dash_messages(c, since))
        }
        fn dash_queued(&self) -> Result<Vec<(String, i64)>> {
            self.on(dash_queued)
        }
        fn dash_pulls(&self, since: i64) -> Result<Vec<DashPull>> {
            self.on(move |c| dash_pulls(c, since))
        }
        fn dash_forge_events(&self, since: i64) -> Result<Vec<(String, i64)>> {
            self.on(move |c| dash_forge_events(c, since))
        }
        fn dash_names(&self) -> Result<Vec<(String, Option<String>, String)>> {
            self.on(dash_names)
        }
        fn dash_wakes(&self, since: i64) -> Result<Vec<WakeCount>> {
            self.on(move |c| dash_wakes(c, since))
        }
        fn requeue(&self, id: i64, now: i64) -> Result<Vec<String>> {
            self.on(move |c| requeue(c, id, now))
        }
        fn mark_all_read(&self) -> Result<()> {
            self.on(mark_all_read)
        }
    }
}
