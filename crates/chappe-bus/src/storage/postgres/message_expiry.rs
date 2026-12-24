//! Messages that leave a queue unread: late, too old, or taken out.

use postgres::Client;

use super::message::lapse_handed;
use crate::storage::Result;

/// Drops what nobody read in time: an ask the sender stopped waiting for, and
/// anything older than a day.
pub(super) fn expire_queue(c: &mut Client, handle: &str, now: i64) -> Result<()> {
    lapse_handed(c, Some(handle), now)?;
    c.execute(
        "UPDATE deliveries SET state = 'expired'
         WHERE handle = $1 AND state = 'queued' AND message_id IN (
             SELECT id FROM messages WHERE (reply_by IS NOT NULL AND reply_by < $2) OR created_at < $3)",
        &[&handle, &now, &(now - crate::policy::globals::queue_ttl())],
    )?;
    Ok(())
}

pub(super) fn drop_queued(c: &mut Client, handle: &str, ids: &[i64]) -> Result<()> {
    for id in ids {
        c.execute(
            "UPDATE deliveries SET state = 'expired'
             WHERE message_id = $1 AND handle = $2 AND state = 'queued'",
            &[id, &handle],
        )?;
    }
    Ok(())
}

pub(super) fn sweep_queue(c: &mut Client, now: i64) -> Result<usize> {
    let back = lapse_handed(c, None, now)?;
    let expired = c.execute(
        "UPDATE deliveries SET state = 'expired'
         WHERE state = 'queued' AND message_id IN (
             SELECT id FROM messages WHERE (reply_by IS NOT NULL AND reply_by < $1) OR created_at < $2)",
        &[&now, &(now - crate::policy::globals::queue_ttl())],
    )?;
    Ok(back + expired as usize)
}
