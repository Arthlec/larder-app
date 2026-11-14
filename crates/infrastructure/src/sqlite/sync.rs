use larder_application::error::AppResult;
use larder_application::ports::{EntityKind, SyncRecord, SyncStore};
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

/// Applies one remote record. Returns whether local data changed.
fn apply_one<T: Stored>(conn: &Connection, record: &SyncRecord) -> AppResult<bool> {
    let id = record.id.to_string();
    let local: Option<i64> = conn
        .query_row(
            &format!("SELECT updated_at FROM {} WHERE id = ?1", T::TABLE),
            [&id],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage)?;
    // Last write wins. On a tie the local row stays: it is either the same
    // change echoed back, or indistinguishable in age.
    if local.is_some_and(|mine| mine >= record.updated_at) {
        return Ok(false);
    }
    if record.deleted {
        // Nothing to delete if the row never reached this device.
        if local.is_none() {
            return Ok(false);
        }
        conn.execute(
            &format!(
                "UPDATE {} SET deleted = 1, dirty = 0, updated_at = ?2 WHERE id = ?1",
                T::TABLE
            ),
            params![id, record.updated_at],
        )
        .map_err(storage)?;
    } else {
        let entity: T = serde_json::from_str(&record.payload).map_err(storage)?;
        entity
            .upsert(conn, record.updated_at, false)
            .map_err(storage)?;
    }
    Ok(true)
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

    fn mark_pushed(&self, records: &[SyncRecord]) -> AppResult<()> {
        let mut conn = self.db.conn();
        let tx = conn.transaction().map_err(storage)?;
        for record in records {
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
        tx.commit().map_err(storage)
    }

    fn apply_remote(&self, records: &[SyncRecord]) -> AppResult<usize> {
        let mut conn = self.db.conn();
        let tx = conn.transaction().map_err(storage)?;
        let mut changed = 0;
        for record in records {
            let applied = match record.kind {
                EntityKind::PantryItem => apply_one::<PantryItem>(&tx, record)?,
                EntityKind::ShoppingItem => apply_one::<ShoppingItem>(&tx, record)?,
                EntityKind::Recipe => apply_one::<Recipe>(&tx, record)?,
            };
            changed += usize::from(applied);
        }
        tx.commit().map_err(storage)?;
        Ok(changed)
    }

    fn cursor(&self) -> AppResult<i64> {
        Ok(self
            .db
            .kv_get("sync_cursor")?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0))
    }

    fn set_cursor(&self, cursor: i64) -> AppResult<()> {
        self.db.kv_set("sync_cursor", &cursor.to_string())
    }

    fn reset(&self) -> AppResult<()> {
        {
            let conn = self.db.conn();
            for t in [PantryItem::TABLE, ShoppingItem::TABLE, Recipe::TABLE] {
                conn.execute(&format!("UPDATE {t} SET dirty = 1"), [])
                    .map_err(storage)?;
            }
        }
        self.set_cursor(0)
    }
}
