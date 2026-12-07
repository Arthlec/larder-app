use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use chrono::NaiveDate;
use larder_application::ports::{
    EntityKind, Repository, SettingsRepository, SyncRecord, SyncStore,
};
use larder_application::settings::{RecipeProvider, Settings};
use larder_domain::{
    Diet, DietProfile, Exclusion, FoodCategory, PantryItem, Recipe, RecipeIngredient, RecipeSource,
    ShoppingItem, StorageLocation, Unit,
};

use super::{Database, DatabaseKey, Opened};

/// A database whose clock the test controls.
fn db() -> (Database, Arc<AtomicI64>) {
    let now = Arc::new(AtomicI64::new(1_000));
    let clock = now.clone();
    let db = Database::in_memory()
        .unwrap()
        .with_clock(move || clock.load(Ordering::SeqCst));
    (db, now)
}

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, d).unwrap()
}

fn milk() -> PantryItem {
    PantryItem::new(
        "Milk",
        FoodCategory::Dairy,
        StorageLocation::Fridge,
        1.5,
        Unit::Litre,
        Some(day(20)),
        day(14),
    )
    .unwrap()
}

fn omelette() -> Recipe {
    Recipe::own(
        "Omelette",
        vec![
            RecipeIngredient::new("eggs", "3"),
            RecipeIngredient::new("butter", "1 knob"),
        ],
        "Whisk, fry.",
    )
    .unwrap()
}

#[test]
fn pantry_item_round_trips_with_every_field() {
    let (db, _) = db();
    let repo = db.pantry();
    let mut item = milk();
    item.location = StorageLocation::Custom("Cellar".into());
    repo.save(&item).unwrap();
    assert_eq!(repo.get(item.id).unwrap(), Some(item.clone()));
    assert_eq!(repo.list().unwrap(), [item]);
}

#[test]
fn pantry_item_without_expiry_round_trips() {
    let (db, _) = db();
    let mut item = milk();
    item.expires_on = None;
    db.pantry().save(&item).unwrap();
    assert_eq!(db.pantry().get(item.id).unwrap().unwrap().expires_on, None);
}

#[test]
fn save_twice_updates_instead_of_duplicating() {
    let (db, _) = db();
    let repo = db.pantry();
    let mut item = milk();
    repo.save(&item).unwrap();
    item.quantity = 0.5;
    repo.save(&item).unwrap();
    let all = repo.list().unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].quantity, 0.5);
}

#[test]
fn deleted_item_disappears_and_delete_is_idempotent() {
    let (db, _) = db();
    let repo = db.pantry();
    let item = milk();
    repo.save(&item).unwrap();
    repo.delete(item.id).unwrap();
    repo.delete(item.id).unwrap();
    repo.delete(larder_domain::new_id()).unwrap();
    assert_eq!(repo.get(item.id).unwrap(), None);
    assert!(repo.list().unwrap().is_empty());
}

#[test]
fn saving_a_deleted_item_again_revives_it() {
    let (db, _) = db();
    let repo = db.pantry();
    let item = milk();
    repo.save(&item).unwrap();
    repo.delete(item.id).unwrap();
    repo.save(&item).unwrap();
    assert_eq!(repo.list().unwrap().len(), 1);
}

#[test]
fn shopping_item_round_trips() {
    let (db, _) = db();
    let mut item = ShoppingItem::new("Eggs", FoodCategory::Egg, 6.0, Unit::Piece).unwrap();
    item.checked = true;
    db.shopping().save(&item).unwrap();
    assert_eq!(db.shopping().list().unwrap(), [item]);
}

#[test]
fn recipe_round_trips_with_ingredients_in_order() {
    let (db, _) = db();
    let mut recipe = omelette();
    recipe.source = RecipeSource::Favourite;
    recipe.image_url = Some("https://example.org/o.jpg".into());
    recipe.source_url = Some("https://example.org/o".into());
    recipe.external_id = Some("themealdb:1".into());
    db.recipes().save(&recipe).unwrap();
    assert_eq!(db.recipes().get(recipe.id).unwrap(), Some(recipe.clone()));
    assert_eq!(db.recipes().list().unwrap(), [recipe]);
}

#[test]
fn updating_recipe_replaces_its_ingredients() {
    let (db, _) = db();
    let mut recipe = omelette();
    db.recipes().save(&recipe).unwrap();
    recipe.ingredients = vec![RecipeIngredient::new("tofu", "200 g")];
    db.recipes().save(&recipe).unwrap();
    let loaded = db.recipes().get(recipe.id).unwrap().unwrap();
    assert_eq!(loaded.ingredients, recipe.ingredients);
}

#[test]
fn settings_default_then_round_trip() {
    let (db, _) = db();
    let repo = db.settings();
    assert_eq!(repo.load().unwrap(), Settings::default());
    let settings = Settings {
        profile: Some(DietProfile::with_exclusions(Diet::Vegan, [Exclusion::Nuts])),
        reminder_lead_days: 5,
        provider: RecipeProvider::Spoonacular,
        spoonacular_key: Some("k".into()),
        last_reminder_on: Some(day(14)),
        ..Settings::default()
    };
    repo.save(&settings).unwrap();
    assert_eq!(repo.load().unwrap(), settings);
}

fn temp_db_path() -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("larder-test-{}", larder_domain::new_id()));
    let path = dir.join("nested").join("larder.db");
    (dir, path)
}

#[test]
fn data_survives_reopening_the_file() {
    let (dir, path) = temp_db_path();
    let key = DatabaseKey::generate().unwrap();
    let item = milk();
    {
        let db = Database::open(&path, &key).unwrap();
        db.pantry().save(&item).unwrap();
    }
    let db = Database::open(&path, &key).unwrap();
    assert_eq!(db.pantry().list().unwrap(), [item]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_file_is_encrypted() {
    let (dir, path) = temp_db_path();
    let key = DatabaseKey::generate().unwrap();
    {
        let db = Database::open(&path, &key).unwrap();
        db.pantry().save(&milk()).unwrap();
        let version: String = db
            .conn()
            .query_row("PRAGMA cipher_version", [], |r| r.get(0))
            .unwrap();
        assert!(!version.is_empty(), "built with SQLCipher");
    }
    let raw = std::fs::read(&path).unwrap();
    assert!(!raw.starts_with(b"SQLite format 3\0"));
    assert!(!raw.windows(4).any(|w| w == b"Milk"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_wrong_key_cannot_open_it() {
    let (dir, path) = temp_db_path();
    Database::open(&path, &DatabaseKey::generate().unwrap())
        .unwrap()
        .pantry()
        .save(&milk())
        .unwrap();
    assert!(Database::open(&path, &DatabaseKey::generate().unwrap()).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_unreadable_file_is_set_aside_and_replaced() {
    let (dir, path) = temp_db_path();
    let old_key = DatabaseKey::generate().unwrap();
    Database::open(&path, &old_key)
        .unwrap()
        .pantry()
        .save(&milk())
        .unwrap();
    let new_key = DatabaseKey::generate().unwrap();
    let (db, opened) = Database::open_or_set_aside(&path, &new_key).unwrap();
    let Opened::SetAside(aside) = opened else {
        panic!("the unreadable file was not set aside");
    };
    assert!(db.pantry().list().unwrap().is_empty());
    // The old file is kept, still readable with its own key.
    drop(db);
    assert_eq!(
        Database::open(&aside, &old_key)
            .unwrap()
            .pantry()
            .list()
            .unwrap()
            .len(),
        1
    );
    // The next start opens the new file normally.
    assert_eq!(
        Database::open_or_set_aside(&path, &new_key).unwrap().1,
        Opened::Normally
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_set_aside_earlier_is_never_replaced() {
    let (dir, path) = temp_db_path();
    let mut set_aside = Vec::new();
    for _ in 0..2 {
        // Each start has another key than the file was written with.
        let (db, opened) =
            Database::open_or_set_aside(&path, &DatabaseKey::generate().unwrap()).unwrap();
        drop(db);
        let (db, opened_again) =
            Database::open_or_set_aside(&path, &DatabaseKey::generate().unwrap()).unwrap();
        drop(db);
        assert_eq!(opened, Opened::Normally);
        let Opened::SetAside(aside) = opened_again else {
            panic!("the unreadable file was not set aside");
        };
        set_aside.push(aside);
        std::fs::remove_file(&path).unwrap();
    }
    assert_ne!(set_aside[0], set_aside[1]);
    assert!(set_aside.iter().all(|aside| aside.exists()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_old_unencrypted_file_counts_as_unreadable() {
    let (dir, path) = temp_db_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    {
        let plain = rusqlite::Connection::open(&path).unwrap();
        plain
            .execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1);")
            .unwrap();
    }
    let (_, opened) =
        Database::open_or_set_aside(&path, &DatabaseKey::generate().unwrap()).unwrap();
    assert!(matches!(opened, Opened::SetAside(_)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn key_hex_round_trips_and_is_not_printed() {
    let key = DatabaseKey::generate().unwrap();
    assert_eq!(DatabaseKey::from_hex(&key.to_hex()).unwrap(), key);
    assert!(DatabaseKey::from_hex("abc").is_err());
    assert_eq!(format!("{key:?}"), "DatabaseKey(..)");
}

#[test]
fn http_cache_expires() {
    let (db, now) = db();
    db.cache_put("k", "body", 500).unwrap();
    assert_eq!(db.cache_get("k", 500).unwrap().as_deref(), Some("body"));
    now.store(1_600, Ordering::SeqCst);
    assert_eq!(db.cache_get("k", 500).unwrap(), None);
    assert_eq!(db.cache_get("other", 500).unwrap(), None);
}

#[test]
fn storing_a_response_drops_the_expired_ones() {
    let (db, now) = db();
    db.cache_put("old", "body", 500).unwrap();
    now.store(1_600, Ordering::SeqCst);
    db.cache_put("new", "body", 500).unwrap();
    let kept: Vec<String> = db
        .conn()
        .prepare("SELECT key FROM http_cache")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(kept, ["new"]);
}

// --- sync store -----------------------------------------------------------

#[test]
fn local_changes_are_pending_with_payload_and_timestamp() {
    let (db, _) = db();
    let item = milk();
    db.pantry().save(&item).unwrap();
    db.recipes().save(&omelette()).unwrap();
    let pending = db.sync_store().pending().unwrap();
    assert_eq!(pending.len(), 2);
    let record = &pending[0];
    assert_eq!(record.kind, EntityKind::PantryItem);
    assert_eq!(record.id, item.id);
    assert_eq!(record.updated_at, 1_000);
    assert!(!record.deleted);
    assert_eq!(
        serde_json::from_str::<PantryItem>(&record.payload).unwrap(),
        item
    );
    assert_eq!(pending[1].kind, EntityKind::Recipe);
}

#[test]
fn deletion_is_pending_as_a_tombstone() {
    let (db, now) = db();
    let item = milk();
    db.pantry().save(&item).unwrap();
    now.store(2_000, Ordering::SeqCst);
    db.pantry().delete(item.id).unwrap();
    let pending = db.sync_store().pending().unwrap();
    assert_eq!(pending.len(), 1);
    assert!(pending[0].deleted);
    assert_eq!(pending[0].updated_at, 2_000);
    assert_eq!(pending[0].payload, "");
}

#[test]
fn mark_pushed_clears_pending() {
    let (db, _) = db();
    db.pantry().save(&milk()).unwrap();
    let store = db.sync_store();
    let pending = store.pending().unwrap();
    store.mark_pushed(&pending).unwrap();
    assert!(store.pending().unwrap().is_empty());
}

#[test]
fn edit_during_push_stays_pending() {
    let (db, now) = db();
    let mut item = milk();
    db.pantry().save(&item).unwrap();
    let store = db.sync_store();
    let in_flight = store.pending().unwrap();
    now.store(2_000, Ordering::SeqCst);
    item.quantity = 0.2;
    db.pantry().save(&item).unwrap();
    store.mark_pushed(&in_flight).unwrap();
    let pending = store.pending().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].updated_at, 2_000);
}

fn remote(item: &PantryItem, updated_at: i64, deleted: bool) -> SyncRecord {
    SyncRecord {
        kind: EntityKind::PantryItem,
        id: item.id,
        updated_at,
        deleted,
        payload: if deleted {
            String::new()
        } else {
            serde_json::to_string(item).unwrap()
        },
    }
}

#[test]
fn remote_insert_is_applied_and_not_pending() {
    let (db, _) = db();
    let item = milk();
    let store = db.sync_store();
    assert_eq!(store.apply_remote(&[remote(&item, 500, false)]).unwrap(), 1);
    assert_eq!(db.pantry().list().unwrap(), [item]);
    assert!(store.pending().unwrap().is_empty());
}

#[test]
fn newer_remote_change_overwrites_local() {
    let (db, _) = db();
    let mut item = milk();
    db.pantry().save(&item).unwrap();
    item.quantity = 9.0;
    assert_eq!(
        db.sync_store()
            .apply_remote(&[remote(&item, 5_000, false)])
            .unwrap(),
        1
    );
    assert_eq!(db.pantry().get(item.id).unwrap().unwrap().quantity, 9.0);
    assert!(db.sync_store().pending().unwrap().is_empty());
}

#[test]
fn older_remote_change_loses_and_local_stays_pending() {
    let (db, _) = db();
    let mut item = milk();
    db.pantry().save(&item).unwrap();
    item.quantity = 9.0;
    assert_eq!(
        db.sync_store()
            .apply_remote(&[remote(&item, 10, false)])
            .unwrap(),
        0
    );
    assert_eq!(db.pantry().get(item.id).unwrap().unwrap().quantity, 1.5);
    assert_eq!(db.sync_store().pending().unwrap().len(), 1);
}

#[test]
fn own_change_echoed_back_is_ignored() {
    let (db, _) = db();
    let item = milk();
    db.pantry().save(&item).unwrap();
    let store = db.sync_store();
    let pushed = store.pending().unwrap();
    store.mark_pushed(&pushed).unwrap();
    assert_eq!(store.apply_remote(&pushed).unwrap(), 0);
}

#[test]
fn remote_delete_removes_local_item() {
    let (db, _) = db();
    let item = milk();
    db.pantry().save(&item).unwrap();
    let store = db.sync_store();
    assert_eq!(
        store.apply_remote(&[remote(&item, 5_000, true)]).unwrap(),
        1
    );
    assert!(db.pantry().list().unwrap().is_empty());
    assert!(store.pending().unwrap().is_empty());
}

#[test]
fn remote_delete_of_unknown_item_is_a_no_op() {
    let (db, _) = db();
    assert_eq!(
        db.sync_store()
            .apply_remote(&[remote(&milk(), 5_000, true)])
            .unwrap(),
        0
    );
}

#[test]
fn local_edit_newer_than_remote_delete_survives() {
    let (db, now) = db();
    let item = milk();
    now.store(9_000, Ordering::SeqCst);
    db.pantry().save(&item).unwrap();
    db.sync_store()
        .apply_remote(&[remote(&item, 5_000, true)])
        .unwrap();
    assert_eq!(db.pantry().list().unwrap().len(), 1);
}

#[test]
fn remote_recipe_and_shopping_records_are_applied() {
    let (db, _) = db();
    let recipe = omelette();
    let line = ShoppingItem::new("Eggs", FoodCategory::Egg, 6.0, Unit::Piece).unwrap();
    let records = [
        SyncRecord {
            kind: EntityKind::Recipe,
            id: recipe.id,
            updated_at: 1,
            deleted: false,
            payload: serde_json::to_string(&recipe).unwrap(),
        },
        SyncRecord {
            kind: EntityKind::ShoppingItem,
            id: line.id,
            updated_at: 1,
            deleted: false,
            payload: serde_json::to_string(&line).unwrap(),
        },
    ];
    assert_eq!(db.sync_store().apply_remote(&records).unwrap(), 2);
    assert_eq!(db.recipes().list().unwrap(), [recipe]);
    assert_eq!(db.shopping().list().unwrap(), [line]);
}

#[test]
fn corrupt_remote_payload_fails_and_applies_nothing() {
    let (db, _) = db();
    let good = milk();
    let mut bad = remote(&milk(), 1, false);
    bad.payload = "not json".into();
    let result = db
        .sync_store()
        .apply_remote(&[remote(&good, 1, false), bad]);
    assert!(result.is_err());
    assert!(db.pantry().list().unwrap().is_empty());
}

#[test]
fn cursor_defaults_to_zero_and_persists() {
    let (db, _) = db();
    let store = db.sync_store();
    assert_eq!(store.cursor().unwrap(), 0);
    store.set_cursor(42).unwrap();
    assert_eq!(db.sync_store().cursor().unwrap(), 42);
}

#[test]
fn reset_marks_everything_pending_and_rewinds_cursor() {
    let (db, _) = db();
    db.pantry().save(&milk()).unwrap();
    let store = db.sync_store();
    store.mark_pushed(&store.pending().unwrap()).unwrap();
    store.set_cursor(42).unwrap();
    store.reset().unwrap();
    assert_eq!(store.pending().unwrap().len(), 1);
    assert_eq!(store.cursor().unwrap(), 0);
}
