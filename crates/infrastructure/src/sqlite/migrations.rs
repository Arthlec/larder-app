use rusqlite::Connection;

/// Schema versions, applied in order. Never edit a published entry: add a
/// new one. The current version is kept in SQLite's `user_version`.
const MIGRATIONS: &[&str] = &[
    // 1: initial schema
    "
    CREATE TABLE pantry_items (
        id          TEXT PRIMARY KEY,
        name        TEXT NOT NULL,
        category    TEXT NOT NULL,
        location    TEXT NOT NULL,
        quantity    REAL NOT NULL,
        unit        TEXT NOT NULL,
        expires_on  TEXT,
        added_on    TEXT NOT NULL,
        updated_at  INTEGER NOT NULL,
        deleted     INTEGER NOT NULL DEFAULT 0,
        dirty       INTEGER NOT NULL DEFAULT 1
    );
    CREATE INDEX pantry_items_expiry ON pantry_items(expires_on) WHERE deleted = 0;

    CREATE TABLE shopping_items (
        id          TEXT PRIMARY KEY,
        name        TEXT NOT NULL,
        category    TEXT NOT NULL,
        quantity    REAL NOT NULL,
        unit        TEXT NOT NULL,
        checked     INTEGER NOT NULL DEFAULT 0,
        updated_at  INTEGER NOT NULL,
        deleted     INTEGER NOT NULL DEFAULT 0,
        dirty       INTEGER NOT NULL DEFAULT 1
    );

    CREATE TABLE recipes (
        id           TEXT PRIMARY KEY,
        title        TEXT NOT NULL,
        source       TEXT NOT NULL,
        instructions TEXT NOT NULL DEFAULT '',
        image_url    TEXT,
        source_url   TEXT,
        external_id  TEXT,
        updated_at   INTEGER NOT NULL,
        deleted      INTEGER NOT NULL DEFAULT 0,
        dirty        INTEGER NOT NULL DEFAULT 1
    );

    CREATE TABLE recipe_ingredients (
        recipe_id TEXT NOT NULL REFERENCES recipes(id) ON DELETE CASCADE,
        position  INTEGER NOT NULL,
        name      TEXT NOT NULL,
        measure   TEXT NOT NULL DEFAULT '',
        PRIMARY KEY (recipe_id, position)
    );

    -- Device-local values: settings JSON, sync cursor.
    CREATE TABLE kv (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );

    -- Responses from recipe APIs, to save quota and speed up repeat searches.
    CREATE TABLE http_cache (
        key        TEXT PRIMARY KEY,
        body       TEXT NOT NULL,
        fetched_at INTEGER NOT NULL
    );
    ",
];

pub fn migrate(conn: &mut Connection) -> rusqlite::Result<()> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_is_idempotent() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        migrate(&mut conn).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.len() as i64);
    }
}
