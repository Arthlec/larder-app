//! Fills a Larder database with demo data, to try the app without typing.
//!
//! ```sh
//! cargo run -p larder-infrastructure --example seed -- /tmp/larder-demo
//! LARDER_DATA_DIR=/tmp/larder-demo cargo run -p larder
//! ```

use std::path::PathBuf;

use chrono::{Days, Local};
use larder_application::ports::{Repository, SettingsRepository};
use larder_application::settings::Settings;
use larder_domain::{
    Diet, DietProfile, FoodCategory, IngredientCatalogue, PantryItem, Recipe, RecipeIngredient,
    ShoppingItem, StorageLocation, Unit, shopping::default_location,
};
use larder_infrastructure::Database;
use larder_infrastructure::db_key::default_key_store;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args().nth(1).ok_or("usage: seed <data-dir>")?;
    // The same key the app will use on this machine.
    let path = PathBuf::from(dir).join("larder.db");
    let key = default_key_store(&path).load_or_create()?;
    let db = Database::open(&path, &key)?;
    let catalogue = IngredientCatalogue::bundled();
    let today = Local::now().date_naive();

    db.settings().save(&Settings {
        profile: Some(DietProfile::new(Diet::Vegetarian)),
        ..Settings::default()
    })?;

    // (name, quantity, unit, days until expiry; negative = already expired)
    let stock: [(&str, f64, Unit, Option<i64>); 10] = [
        ("Eggs", 6.0, Unit::Piece, Some(12)),
        ("Milk", 1.0, Unit::Litre, Some(1)),
        ("Spinach", 1.0, Unit::Pack, Some(0)),
        ("Yogurt", 4.0, Unit::Piece, Some(-2)),
        ("Cheddar", 200.0, Unit::Gram, Some(20)),
        ("Tomatoes", 5.0, Unit::Piece, Some(4)),
        ("Onions", 3.0, Unit::Piece, None),
        ("Rice", 1.0, Unit::Kilogram, None),
        ("Spaghetti", 500.0, Unit::Gram, None),
        ("Garlic", 1.0, Unit::Piece, None),
    ];
    for (name, quantity, unit, days) in stock {
        let category = catalogue.category(name).unwrap_or(FoodCategory::Other);
        let expires_on = days.map(|d| {
            if d >= 0 {
                today + Days::new(d as u64)
            } else {
                today - Days::new(d.unsigned_abs())
            }
        });
        db.pantry().save(&PantryItem::new(
            name,
            category,
            default_location(category),
            quantity,
            unit,
            expires_on,
            today,
        )?)?;
    }
    db.pantry().save(&PantryItem::new(
        "Peas",
        FoodCategory::Vegetable,
        StorageLocation::Freezer,
        1.0,
        Unit::Pack,
        None,
        today,
    )?)?;

    for (name, quantity, unit) in [("Butter", 1.0, Unit::Pack), ("Basil", 1.0, Unit::Piece)] {
        let category = catalogue.category(name).unwrap_or(FoodCategory::Other);
        db.shopping()
            .save(&ShoppingItem::new(name, category, quantity, unit)?)?;
    }

    let ingredients = |list: &[(&str, &str)]| -> Vec<RecipeIngredient> {
        list.iter()
            .map(|(name, measure)| RecipeIngredient::new(name, measure))
            .collect()
    };
    db.recipes().save(&Recipe::own(
        "Spinach omelette",
        ingredients(&[("eggs", "3"), ("spinach", "1 handful"), ("cheddar", "30 g")]),
        "Whisk the eggs. Wilt the spinach in a pan, pour in the eggs, add the cheese and fold.",
    )?)?;
    db.recipes().save(&Recipe::own(
        "Tomato spaghetti",
        ingredients(&[
            ("spaghetti", "200 g"),
            ("tomatoes", "4"),
            ("garlic", "1 clove"),
            ("basil", "a few leaves"),
            ("parmesan", "to serve"),
        ]),
        "Cook the pasta. Soften the garlic, add chopped tomatoes, simmer 10 minutes, toss together.",
    )?)?;

    println!("Demo data written.");
    Ok(())
}
