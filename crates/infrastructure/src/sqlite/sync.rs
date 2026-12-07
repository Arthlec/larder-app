use larder_application::error::AppResult;
use larder_application::ports::{Applied, EntityKind, SyncRecord, SyncStore};
use larder_domain::{Id, PantryItem, Recipe, ShoppingItem};
use rusqlite::{Connection, OptionalExtension, params};

use super::{Database, Stored, storage};

/// Local side of sync, over the bookkeeping columns of the synced tables.
pub struct SqliteSyncStore {
    db: Database,
}

impl SqliteSyncStore {
    pub(super) fn new(db: Database) -> Self {
        Self { db }
    }
}

fn table(kind: EntityKind) -> &'static str {
    match kind {
        EntityKind::PantryItem => PantryItem::TABLE,
        EntityKind::ShoppingItem => ShoppingItem::TABLE,
        EntityKind::Recipe => Recipe::TABLE,
    }
}

fn pending_of<T: Stored>(conn: &Connection, out: &mut Vec<SyncRecord>) -> AppResult<()> {
    let rows: Vec<(String, i64, bool)> = conn
        .prepare(&format!(
            "SELECT id, updated_at, deleted FROM {} WHERE dirty = 1 ORDER BY updated_at",
            T::TABLE
        ))
        .map_err(storage)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)?;
    for (id, updated_at, deleted) in rows {
        let id: Id = id.parse().map_err(storage)?;
        let payload = if deleted {
            String::new()
        } else {
            match T::load(conn, id).map_err(storage)? {
                Some(entity) => serde_json::to_string(&entity).map_err(storage)?,
                None => continue,
            }
        };
        out.push(SyncRecord {
            kind: T::KIND,
            id,
            updated_at,
            deleted,
            payload,
        });
    }
    Ok(())
}

fn local_stamp<T: Stored>(conn: &Connection, id: &str) -> AppResult<Option<i64>> {
    conn.query_row(
        &format!("SELECT updated_at FROM {} WHERE id = ?1", T::TABLE),
        [id],
        |r| r.get(0),
    )
    .optional()
    .map_err(storage)
}

enum Outcome {
    Changed,
    Unchanged,
    /// The payload is not something this version of the app can read.
    Skipped,
}

/// Makes the local row the remote version.
fn write<T: Stored>(conn: &Connection, record: &SyncRecord, known: bool) -> AppResult<Outcome> {
    if record.deleted {
        // Nothing to delete if the row never reached this device.
        if !known {
            return Ok(Outcome::Unchanged);
        }
        conn.execute(
            &format!(
                "UPDATE {} SET deleted = 1, dirty = 0, updated_at = ?2 WHERE id = ?1",
                T::TABLE
            ),
            params![record.id.to_string(), record.updated_at],
        )
        .map_err(storage)?;
        return Ok(Outcome::Changed);
    }
    // A newer version of the app may write what this one cannot read (a
    // new unit, a new category). Failing here would stop every sync of
    // this device at that record, for good: it is left aside instead.
    let Ok(entity) = serde_json::from_str::<T>(&record.payload) else {
        return Ok(Outcome::Skipped);
    };
    entity
        .upsert(conn, record.updated_at, false)
        .map_err(storage)?;
    Ok(Outcome::Changed)
}

/// Applies one pulled record, if it is newer than the local row.
fn apply_one<T: Stored>(conn: &Connection, record: &SyncRecord) -> AppResult<Outcome> {
    let local = local_stamp::<T>(conn, &record.id.to_string())?;
    // Last write wins. On a tie the local row stays: it is either the same
    // change echoed back, or indistinguishable in age.
    if local.is_some_and(|mine| mine >= record.updated_at) {
        return Ok(Outcome::Unchanged);
    }
    write::<T>(conn, record, local.is_some())
}

/// Takes the server's version of a record it did not keep as sent, unless
/// the row was edited since: that edit goes out with the next push.
fn take_back<T: Stored>(
    conn: &Connection,
    sent: &SyncRecord,
    theirs: &SyncRecord,
) -> AppResult<Outcome> {
    let local = local_stamp::<T>(conn, &sent.id.to_string())?;
    if local != Some(sent.updated_at) || theirs == sent {
        return Ok(Outcome::Unchanged);
    }
    write::<T>(conn, theirs, true)
}

fn count(applied: &mut Applied, outcome: Outcome) {
    match outcome {
        Outcome::Changed => applied.changed += 1,
        Outcome::Skipped => applied.skipped += 1,
        Outcome::Unchanged => {}
    }
}

const CURSOR: &str = "sync_cursor";
const GENERATION: &str = "sync_generation";

fn kv_set(conn: &Connection, key: &str, value: &str) -> AppResult<()> {
    conn.execute(
        "INSERT INTO kv(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map(|_| ())
    .map_err(storage)
}

impl SyncStore for SqliteSyncStore {
    fn pending(&self) -> AppResult<Vec<SyncRecord>> {
        let conn = self.db.conn();
        let mut out = Vec::new();
        pending_of::<PantryItem>(&conn, &mut out)?;
        pending_of::<ShoppingItem>(&conn, &mut out)?;
        pending_of::<Recipe>(&conn, &mut out)?;
        Ok(out)
    }

    fn mark_pushed(&self, sent: &[SyncRecord], superseded: &[SyncRecord]) -> AppResult<Applied> {
        let mut conn = self.db.conn();
        let tx = conn.transaction().map_err(storage)?;
        let mut applied = Applied::default();
        for theirs in superseded {
            let Some(sent) = sent
                .iter()
                .find(|s| (s.kind, s.id) == (theirs.kind, theirs.id))
            else {
                continue;
            };
            let outcome = match theirs.kind {
                EntityKind::PantryItem => take_back::<PantryItem>(&tx, sent, theirs)?,
                EntityKind::ShoppingItem => take_back::<ShoppingItem>(&tx, sent, theirs)?,
                EntityKind::Recipe => take_back::<Recipe>(&tx, sent, theirs)?,
            };
            count(&mut applied, outcome);
        }
        for record in sent {
            // Only if unchanged since it was read: an edit made while the
            // push was in flight must stay pending.
            tx.execute(
                &format!(
                    "UPDATE {} SET dirty = 0 WHERE id = ?1 AND updated_at = ?2",
                    table(record.kind)
                ),
                params![record.id.to_string(), record.updated_at],
            )
            .map_err(storage)?;
        }
        tx.commit().map_err(storage)?;
        Ok(applied)
    }

    fn apply_remote(&self, records: &[SyncRecord], cursor: i64) -> AppResult<Applied> {
        let mut conn = self.db.conn();
        let tx = conn.transaction().map_err(storage)?;
        let mut applied = Applied::default();
        for record in records {
            let outcome = match record.kind {
                EntityKind::PantryItem => apply_one::<PantryItem>(&tx, record)?,
                EntityKind::ShoppingItem => apply_one::<ShoppingItem>(&tx, record)?,
                EntityKind::Recipe => apply_one::<Recipe>(&tx, record)?,
            };
            count(&mut applied, outcome);
        }
        // With the records: a crash in between would either apply them
        // twice (harmless) or, the other way round, skip them for good.
        kv_set(&tx, CURSOR, &cursor.to_string())?;
        tx.commit().map_err(storage)?;
        Ok(applied)
    }

    fn cursor(&self) -> AppResult<i64> {
        Ok(self
            .db
            .kv_get(CURSOR)?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0))
    }

    fn generation(&self) -> AppResult<Option<String>> {
        self.db.kv_get(GENERATION)
    }

    fn set_generation(&self, generation: &str) -> AppResult<()> {
        kv_set(&self.db.conn(), GENERATION, generation)
    }

    fn reset(&self) -> AppResult<()> {
        let mut conn = self.db.conn();
        // All or nothing: rows marked without the cursor rewound would be
        // sent but what the household has below the cursor never fetched.
        let tx = conn.transaction().map_err(storage)?;
        for t in [PantryItem::TABLE, ShoppingItem::TABLE, Recipe::TABLE] {
            tx.execute(&format!("UPDATE {t} SET dirty = 1"), [])
                .map_err(storage)?;
        }
        kv_set(&tx, CURSOR, "0")?;
        tx.execute("DELETE FROM kv WHERE key = ?1", [GENERATION])
            .map_err(storage)?;
        tx.commit().map_err(storage)
    }
}
