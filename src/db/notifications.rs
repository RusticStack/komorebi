//! New mail is tracked by IMAP UID within each inbox. A folder's STATUS
//! fingerprint is optional, and SQLite can reuse the highest deleted row id.

use super::{Db, ROLE_SQL};
use crate::notify::{Arrivals, Target};
use anyhow::Result;
use rusqlite::params;
use std::collections::HashMap;

// RulePass records SELECT's UIDNEXT before the first download, even without
// rules or CONDSTORE. It is the first UID that could be new. A fingerprint
// can also seed a cache that predates the rules watermark.
const FIRST_UID: &str = "COALESCE(
    CASE WHEN f.rules_uidvalidity = f.uidvalidity THEN NULLIF(f.rules_uidnext, 0) END,
    NULLIF(f.sync_uidnext, 0))";

/// Last UID observed per (account, folder, UIDVALIDITY), in memory only.
#[derive(Default)]
pub struct InboxNotifications {
    last: HashMap<(i64, i64, u32), u32>,
}

impl InboxNotifications {
    /// Forget a removed inbox even if the UI never observes the empty cache.
    pub fn forget_account(&mut self, account: i64) {
        self.last.retain(|&(id, _, _), _| id != account);
    }

    /// Seed new or reset inboxes silently, then report only unread arrivals.
    /// Read all inboxes from the same SQLite snapshot, keeping the outer
    /// SELECT open while reading headers from advancing folders.
    pub fn take_new(&mut self, db: &Db) -> Result<Vec<Arrivals>> {
        let mut inboxes = db.conn.prepare_cached(&format!(
            "SELECT f.account_id, f.id, f.uidvalidity, {FIRST_UID},
                    COALESCE((SELECT MAX(uid) FROM messages WHERE folder_id = f.id), 0),
                    CASE WHEN f.rules_uidvalidity = f.uidvalidity THEN f.rules_uidnext END
             FROM folders f JOIN accounts a ON a.id = f.account_id
             WHERE a.enabled = 1 AND ({ROLE_SQL}) = 'inbox'"
        ))?;
        let mut rows = inboxes.query([])?;
        let mut last = HashMap::new();
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            let Some(first) = row.get::<_, Option<u32>>(3)? else {
                // This inbox has not yet been selected. Other accounts can notify.
                continue;
            };
            let (account_id, folder_id, uidvalidity) = (row.get(0)?, row.get(1)?, row.get(2)?);
            let inbox = (account_id, folder_id, uidvalidity);
            let cached: u32 = row.get(4)?;
            // Headers arrive newest first. Wait for RulePass to finish the
            // batch before consuming its range, including failed moves.
            let high = row
                .get::<_, Option<u32>>(5)?
                .and_then(|next| next.checked_sub(1))
                .unwrap_or(cached);
            let after = self
                .last
                .get(&inbox)
                .copied()
                .unwrap_or_else(|| cached.max(first.saturating_sub(1)));
            last.insert(inbox, high.max(after));
            if high <= after {
                continue;
            }
            // Count the entire burst but read only one header per inbox.
            // A large or muted inbox cannot consume another inbox's budget.
            let mut messages = db.conn.prepare_cached(
                "SELECT m.id, m.uid, CASE WHEN m.from_name = '' THEN m.from_addr ELSE m.from_name END,
                        m.subject, arrivals.total
                 FROM (SELECT COUNT(*) AS total, MAX(uid) AS newest FROM messages
                       WHERE folder_id = ?1 AND uid > ?2 AND uid <= ?3 AND seen = 0) arrivals
                 JOIN messages m ON m.folder_id = ?1 AND m.uid = arrivals.newest",
            )?;
            let mut headers = messages.query(params![folder_id, after, high])?;
            if let Some(header) = headers.next()? {
                found.push(Arrivals {
                    count: usize::try_from(header.get::<_, i64>(4)?)?,
                    target: Target {
                        account_id,
                        message_id: header.get(0)?,
                        folder_id,
                        uidvalidity,
                        uid: header.get(1)?,
                    },
                    sender: header.get(2)?,
                    subject: header.get(3)?,
                });
            }
        }
        // UIDs from different inboxes cannot be compared. Prefer the
        // most recently inserted of their newest headers for a burst.
        found.sort_unstable_by_key(|e| e.target.message_id);
        self.last = last;
        Ok(found)
    }
}

impl Db {
    /// True while any enabled inbox still lacks its initial UID watermark.
    pub fn inbox_awaits_first_sync(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM folders f JOIN accounts a ON a.id = f.account_id
                 WHERE a.enabled = 1 AND ({FIRST_UID}) IS NULL AND ({ROLE_SQL}) = 'inbox')"
            ),
            [],
            |r| r.get(0),
        )?)
    }

    /// A delayed notification click may find a different message at the same row id.
    pub fn notification_target_matches(&self, t: Target) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM messages m JOIN folders f ON m.folder_id = f.id
             WHERE m.id = ?1 AND m.account_id = ?2 AND f.id = ?3 AND f.uidvalidity = ?4 AND m.uid = ?5)",
            params![t.message_id, t.account_id, t.folder_id, t.uidvalidity, t.uid],
            |r| r.get(0),
        )?)
    }
}
