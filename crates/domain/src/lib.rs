//! Larder domain: entities, value objects and business rules.
//!
//! This crate performs no IO. It depends only on `chrono` (dates), `uuid`
//! (identifiers), `thiserror` (error messages) and `serde` (so entities can be stored and synced without a
//! parallel set of DTOs).

pub mod catalogue;
pub mod diet;
pub mod expiry;
pub mod food;
pub mod matcher;
pub mod pantry;
pub mod recipe;
pub mod shopping;

pub use catalogue::{IngredientCatalogue, IngredientInfo, IngredientKey};
pub use diet::{Diet, DietCheck, DietProfile, Exclusion};
pub use expiry::ExpiryStatus;
pub use food::{FoodCategory, StorageLocation, Unit};
pub use matcher::{MatchSettings, RecipeMatch, Recommendations, recommend};
pub use pantry::PantryItem;
pub use recipe::{Recipe, RecipeIngredient, RecipeSource};
pub use shopping::ShoppingItem;

/// Identifier shared by every entity. UUIDv7 so ids are unique across
/// devices (needed for sync) and sort roughly by creation time.
pub type Id = uuid::Uuid;

pub fn new_id() -> Id {
    uuid::Uuid::now_v7()
}

/// Stable id for a recipe that came from an API, derived from its
/// `"<provider>:<id>"` reference. The same online recipe therefore has the
/// same id on every search and on every device.
pub fn id_for_external(external_id: &str) -> Id {
    uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, external_id.as_bytes())
}

/// Why user input was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ValidationError {
    #[error("a name is required")]
    EmptyName,
    #[error("quantity must be a positive number")]
    InvalidQuantity,
    #[error("a recipe needs at least one ingredient")]
    NoIngredients,
}
