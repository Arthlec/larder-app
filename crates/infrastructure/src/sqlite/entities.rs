//! Mapping between domain entities and table rows.

use chrono::NaiveDate;
use larder_application::ports::EntityKind;
use larder_domain::{
    FoodCategory, Id, PantryItem, Recipe, RecipeIngredient, RecipeSource, ShoppingItem,
    StorageLocation, Unit,
};
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// An entity stored in a synced table.
pub(crate) trait Stored: Serialize + DeserializeOwned + Sized {
    const TABLE: &'static str;
    const KIND: EntityKind;

    /// Inserts or replaces the row (and clears any tombstone).
    ///
    /// A local change (`dirty`) is always dated after the version it
    /// replaces, whatever the clock says: a device whose clock is behind
    /// would otherwise date its edit before the version it has just
    /// received, and lose against it everywhere. A remote version (not
    /// `dirty`) keeps the date it came with.
    fn upsert(&self, conn: &Connection, updated_at: i64, dirty: bool) -> rusqlite::Result<()>;
    /// Live (not deleted) rows.
    fn load_all(conn: &Connection) -> rusqlite::Result<Vec<Self>>;
    fn load(conn: &Connection, id: Id) -> rusqlite::Result<Option<Self>>;
}

fn bad(column: usize, what: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, Type::Text, what.into())
}

/// Unit-like enums are stored under their variant name ("Vegetable").
fn enum_text<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(s)) => s,
        _ => unreachable!("only unit-variant enums are stored as text"),
    }
}

fn enum_from<T: DeserializeOwned>(row: &Row, column: usize) -> rusqlite::Result<T> {
    let text: String = row.get(column)?;
    serde_json::from_value(serde_json::Value::String(text.clone()))
        .map_err(|_| bad(column, format!("unknown value {text:?}")))
}

fn id_from(row: &Row, column: usize) -> rusqlite::Result<Id> {
    let text: String = row.get(column)?;
    text.parse()
        .map_err(|_| bad(column, format!("bad uuid {text:?}")))
}

fn date_from(row: &Row, column: usize) -> rusqlite::Result<Option<NaiveDate>> {
    let text: Option<String> = row.get(column)?;
    text.map(|t| {
        t.parse()
            .map_err(|_| bad(column, format!("bad date {t:?}")))
    })
    .transpose()
}

fn unit_from(row: &Row, column: usize) -> rusqlite::Result<Unit> {
    let text: String = row.get(column)?;
    Unit::from_label(&text).ok_or_else(|| bad(column, format!("unknown unit {text:?}")))
}

impl Stored for PantryItem {
    const TABLE: &'static str = "pantry_items";
    const KIND: EntityKind = EntityKind::PantryItem;

    fn upsert(&self, conn: &Connection, updated_at: i64, dirty: bool) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO pantry_items
                (id, name, category, location, quantity, unit, expires_on, added_on,
                 updated_at, deleted, dirty)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name, category = excluded.category,
                location = excluded.location, quantity = excluded.quantity,
                unit = excluded.unit, expires_on = excluded.expires_on,
                added_on = excluded.added_on, updated_at = CASE WHEN excluded.dirty
                    THEN MAX(excluded.updated_at, pantry_items.updated_at + 1)
                    ELSE excluded.updated_at END,
                deleted = 0, dirty = excluded.dirty",
            params![
                self.id.to_string(),
                self.name,
                enum_text(&self.category),
                self.location.label(),
                self.quantity,
                self.unit.label(),
                self.expires_on.map(|d| d.to_string()),
                self.added_on.to_string(),
                updated_at,
                dirty,
            ],
        )?;
        Ok(())
    }

    fn load_all(conn: &Connection) -> rusqlite::Result<Vec<Self>> {
        conn.prepare(&format!("{PANTRY_SELECT} WHERE deleted = 0 ORDER BY id"))?
            .query_map([], pantry_row)?
            .collect()
    }

    fn load(conn: &Connection, id: Id) -> rusqlite::Result<Option<Self>> {
        conn.query_row(
            &format!("{PANTRY_SELECT} WHERE id = ?1 AND deleted = 0"),
            [id.to_string()],
            pantry_row,
        )
        .optional()
    }
}

const PANTRY_SELECT: &str =
    "SELECT id, name, category, location, quantity, unit, expires_on, added_on FROM pantry_items";

fn pantry_row(row: &Row) -> rusqlite::Result<PantryItem> {
    Ok(PantryItem {
        id: id_from(row, 0)?,
        name: row.get(1)?,
        category: enum_from::<FoodCategory>(row, 2)?,
        location: StorageLocation::from_label(&row.get::<_, String>(3)?),
        quantity: row.get(4)?,
        unit: unit_from(row, 5)?,
        expires_on: date_from(row, 6)?,
        added_on: date_from(row, 7)?.ok_or_else(|| bad(7, "missing date".into()))?,
    })
}

impl Stored for ShoppingItem {
    const TABLE: &'static str = "shopping_items";
    const KIND: EntityKind = EntityKind::ShoppingItem;

    fn upsert(&self, conn: &Connection, updated_at: i64, dirty: bool) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO shopping_items
                (id, name, category, quantity, unit, checked, updated_at, deleted, dirty)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name, category = excluded.category,
                quantity = excluded.quantity, unit = excluded.unit,
                checked = excluded.checked, updated_at = CASE WHEN excluded.dirty
                    THEN MAX(excluded.updated_at, shopping_items.updated_at + 1)
                    ELSE excluded.updated_at END,
                deleted = 0, dirty = excluded.dirty",
            params![
                self.id.to_string(),
                self.name,
                enum_text(&self.category),
                self.quantity,
                self.unit.label(),
                self.checked,
                updated_at,
                dirty,
            ],
        )?;
        Ok(())
    }

    fn load_all(conn: &Connection) -> rusqlite::Result<Vec<Self>> {
        conn.prepare(&format!("{SHOPPING_SELECT} WHERE deleted = 0 ORDER BY id"))?
            .query_map([], shopping_row)?
            .collect()
    }

    fn load(conn: &Connection, id: Id) -> rusqlite::Result<Option<Self>> {
        conn.query_row(
            &format!("{SHOPPING_SELECT} WHERE id = ?1 AND deleted = 0"),
            [id.to_string()],
            shopping_row,
        )
        .optional()
    }
}

const SHOPPING_SELECT: &str =
    "SELECT id, name, category, quantity, unit, checked FROM shopping_items";

fn shopping_row(row: &Row) -> rusqlite::Result<ShoppingItem> {
    Ok(ShoppingItem {
        id: id_from(row, 0)?,
        name: row.get(1)?,
        category: enum_from::<FoodCategory>(row, 2)?,
        quantity: row.get(3)?,
        unit: unit_from(row, 4)?,
        checked: row.get(5)?,
    })
}

impl Stored for Recipe {
    const TABLE: &'static str = "recipes";
    const KIND: EntityKind = EntityKind::Recipe;

    fn upsert(&self, conn: &Connection, updated_at: i64, dirty: bool) -> rusqlite::Result<()> {
        let id = self.id.to_string();
        conn.execute(
            "INSERT INTO recipes
                (id, title, source, instructions, image_url, source_url, external_id,
                 updated_at, deleted, dirty)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9)
             ON CONFLICT(id) DO UPDATE SET
                title = excluded.title, source = excluded.source,
                instructions = excluded.instructions, image_url = excluded.image_url,
                source_url = excluded.source_url, external_id = excluded.external_id,
                updated_at = CASE WHEN excluded.dirty
                    THEN MAX(excluded.updated_at, recipes.updated_at + 1)
                    ELSE excluded.updated_at END, deleted = 0, dirty = excluded.dirty",
            params![
                id,
                self.title,
                enum_text(&self.source),
                self.instructions,
                self.image_url,
                self.source_url,
                self.external_id,
                updated_at,
                dirty,
            ],
        )?;
        conn.execute("DELETE FROM recipe_ingredients WHERE recipe_id = ?1", [&id])?;
        let mut insert = conn.prepare(
            "INSERT INTO recipe_ingredients (recipe_id, position, name, measure)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for (position, ingredient) in self.ingredients.iter().enumerate() {
            insert.execute(params![
                id,
                position as i64,
                ingredient.name,
                ingredient.measure
            ])?;
        }
        Ok(())
    }

    fn load_all(conn: &Connection) -> rusqlite::Result<Vec<Self>> {
        let recipes: Vec<Recipe> = conn
            .prepare(&format!("{RECIPE_SELECT} WHERE deleted = 0 ORDER BY id"))?
            .query_map([], recipe_row)?
            .collect::<rusqlite::Result<_>>()?;
        recipes
            .into_iter()
            .map(|r| with_ingredients(conn, r))
            .collect()
    }

    fn load(conn: &Connection, id: Id) -> rusqlite::Result<Option<Self>> {
        conn.query_row(
            &format!("{RECIPE_SELECT} WHERE id = ?1 AND deleted = 0"),
            [id.to_string()],
            recipe_row,
        )
        .optional()?
        .map(|r| with_ingredients(conn, r))
        .transpose()
    }
}

const RECIPE_SELECT: &str =
    "SELECT id, title, source, instructions, image_url, source_url, external_id FROM recipes";

fn recipe_row(row: &Row) -> rusqlite::Result<Recipe> {
    Ok(Recipe {
        id: id_from(row, 0)?,
        title: row.get(1)?,
        source: enum_from::<RecipeSource>(row, 2)?,
        ingredients: Vec::new(),
        instructions: row.get(3)?,
        image_url: row.get(4)?,
        source_url: row.get(5)?,
        external_id: row.get(6)?,
    })
}

fn with_ingredients(conn: &Connection, mut recipe: Recipe) -> rusqlite::Result<Recipe> {
    recipe.ingredients = conn
        .prepare_cached(
            "SELECT name, measure FROM recipe_ingredients
             WHERE recipe_id = ?1 ORDER BY position",
        )?
        .query_map([recipe.id.to_string()], |row| {
            Ok(RecipeIngredient {
                name: row.get(0)?,
                measure: row.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(recipe)
}
