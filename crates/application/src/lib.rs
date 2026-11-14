//! Larder application layer: use cases and the ports they need.
//!
//! Nothing here knows about SQLite, HTTP or the UI. Adapters in the
//! infrastructure crate implement the traits in [`ports`]; the UI calls the
//! services.

pub mod error;
pub mod pantry;
pub mod ports;
pub mod recipes;
pub mod reminders;
pub mod settings;
pub mod shopping;
pub mod sync;

#[cfg(test)]
pub(crate) mod testing;

pub use error::AppError;
pub use pantry::{NewPantryItem, PantryService, Suggestion};
pub use recipes::{OnlineStatus, RecipeDraft, RecipeService, RecommendationResult};
pub use reminders::{PLAN_DAYS, PlannedReminder, REMINDER_TITLE, ReminderService};
pub use settings::{RecipeProvider, Session, Settings, SettingsService};
pub use shopping::ShoppingService;
pub use sync::{SyncReport, SyncService};
