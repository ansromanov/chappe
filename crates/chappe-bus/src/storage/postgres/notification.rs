//! The SQL of the notification area on PostgreSQL. [`on_both!`] exposes it as
//! [`NotificationStore`] for `Postgres` and `PostgresTx`.

use std::collections::HashSet;

use postgres::Client;

use super::{OnClient, on_both};
use crate::storage::{ClosedAsk, NotificationStore, OwnerQuestion, SilentHost, TopicMark};
use crate::store::Result;

fn open_owner_questions(c: &mut Client, since: i64) -> Result<Vec<OwnerQuestion>> {
    c.query(
        "SELECT m.id, m.project, m.topic, COALESCE(m.sender_name, m.sender), m.text, m.created_at
         FROM messages m
         WHERE m.kind = 'owner' AND m.created_at > $1
           AND m.id NOT IN (SELECT id FROM approvals)
           AND NOT EXISTS (SELECT 1 FROM messages o
                           WHERE o.project = m.project AND o.topic = m.topic
                             AND o.sender = 'owner' AND o.id > m.id)
         ORDER BY m.id",
        &[&since],
    )?
    .iter()
    .map(|r| {
        Ok(OwnerQuestion {
            id: r.try_get(0)?,
            project: r.try_get(1)?,
            topic: r.try_get(2)?,
            who: r.try_get(3)?,
            text: r.try_get(4)?,
            at: r.try_get(5)?,
        })
    })
    .collect()
}

fn topic_marks(c: &mut Client) -> Result<Vec<TopicMark>> {
    c.query(
        "SELECT t.project, t.name, COALESCE((SELECT MAX(id) FROM messages o
                    WHERE o.project = t.project AND o.topic = t.name AND o.sender = 'owner'), 0),
                (SELECT MAX(created_at) FROM messages x WHERE x.project = t.project AND x.topic = t.name)
         FROM topics t ORDER BY t.project COLLATE \"C\", t.name COLLATE \"C\"",
        &[],
    )?
    .iter()
    .map(|r| {
        Ok(TopicMark {
            project: r.try_get(0)?,
            topic: r.try_get(1)?,
            owner_last: r.try_get(2)?,
            last_at: r.try_get(3)?,
        })
    })
    .collect()
}

fn closed_asks(c: &mut Client, since: i64) -> Result<Vec<ClosedAsk>> {
    c.query(
        "SELECT m.id, COALESCE(m.sender_name, m.sender), COALESCE(m.to_handle, m.target, '?'), c.at
         FROM ask_closed c JOIN messages m ON m.id = c.message_id
         WHERE c.at > $1 ORDER BY m.id",
        &[&since],
    )?
    .iter()
    .map(|r| {
        Ok(ClosedAsk {
            id: r.try_get(0)?,
            from: r.try_get(1)?,
            to: r.try_get(2)?,
            at: r.try_get(3)?,
        })
    })
    .collect()
}

fn silent_hosts(c: &mut Client, quiet_before: i64, live_since: i64) -> Result<Vec<SilentHost>> {
    c.query(
        "SELECT h.machine, h.last_poll FROM hosts h
         WHERE h.last_poll < $1
           AND EXISTS (SELECT 1 FROM sessions s WHERE s.machine = h.machine AND s.left_at IS NULL
                       AND s.steward = 0 AND s.last_seen > $2)
         ORDER BY h.machine COLLATE \"C\"",
        &[&quiet_before, &live_since],
    )?
    .iter()
    .map(|r| {
        Ok(SilentHost {
            machine: r.try_get(0)?,
            last_poll: r.try_get(1)?,
        })
    })
    .collect()
}

fn seen_keys(c: &mut Client) -> Result<HashSet<String>> {
    c.query("SELECT key FROM owner_seen", &[])?
        .iter()
        .map(|r| Ok(r.try_get(0)?))
        .collect()
}

fn mark_seen(c: &mut Client, keys: &[String], at: i64) -> Result<()> {
    for key in keys {
        c.execute(
            "INSERT INTO owner_seen (key, at) VALUES ($1, $2)
             ON CONFLICT (key) DO UPDATE SET at = excluded.at",
            &[key, &at],
        )?;
    }
    Ok(())
}

fn forget_seen(c: &mut Client, before: i64) -> Result<()> {
    c.execute("DELETE FROM owner_seen WHERE at < $1", &[&before])?;
    Ok(())
}

on_both! {
    impl NotificationStore {
        fn open_owner_questions(&self, since: i64) -> Result<Vec<OwnerQuestion>> {
            self.on(move |c| open_owner_questions(c, since))
        }
        fn topic_marks(&self) -> Result<Vec<TopicMark>> {
            self.on(topic_marks)
        }
        fn closed_asks(&self, since: i64) -> Result<Vec<ClosedAsk>> {
            self.on(move |c| closed_asks(c, since))
        }
        fn silent_hosts(&self, quiet_before: i64, live_since: i64) -> Result<Vec<SilentHost>> {
            self.on(move |c| silent_hosts(c, quiet_before, live_since))
        }
        fn seen_keys(&self) -> Result<HashSet<String>> {
            self.on(seen_keys)
        }
        fn mark_seen(&self, keys: &[&str], at: i64) -> Result<()> {
            let keys: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
            self.in_tx(move |c| mark_seen(c, &keys, at))
        }
        fn forget_seen(&self, before: i64) -> Result<()> {
            self.on(move |c| forget_seen(c, before))
        }
    }
}
