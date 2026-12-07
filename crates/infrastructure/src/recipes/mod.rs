//! Online recipe providers behind the `RecipeCatalog` port.

mod mealdb;
mod spoonacular;

use std::sync::Arc;
use std::time::Duration;

use larder_application::error::AppResult;
use larder_application::ports::{CatalogSelector, RecipeCatalog};
use larder_application::settings::{RecipeProvider, Settings};
use larder_domain::IngredientCatalogue;

use crate::http::{CachedHttp, HttpGet, ReqwestHttp};
use crate::sqlite::Database;

pub use mealdb::MealDbCatalog;
pub use spoonacular::SpoonacularCatalog;

/// Recipe API responses are kept for a day: recipes rarely change, and the
/// free tiers are small.
const CACHE_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// Builds the catalogue for the provider chosen in Settings.
pub struct ProviderSelector {
    http: Arc<dyn HttpGet>,
    catalogue: Arc<IngredientCatalogue>,
}

impl ProviderSelector {
    pub fn new(db: Database, catalogue: Arc<IngredientCatalogue>) -> AppResult<Self> {
        Ok(Self {
            http: Arc::new(CachedHttp::new(ReqwestHttp::new()?, db, CACHE_FOR)),
            catalogue,
        })
    }
}

impl CatalogSelector for ProviderSelector {
    fn select(&self, settings: &Settings) -> Arc<dyn RecipeCatalog> {
        let key = settings
            .spoonacular_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty());
        match (settings.provider, key) {
            (RecipeProvider::Spoonacular, Some(key)) => {
                Arc::new(SpoonacularCatalog::new(self.http.clone(), key))
            }
            // Spoonacular without a key cannot work: use the keyless provider.
            _ => Arc::new(MealDbCatalog::new(
                self.http.clone(),
                self.catalogue.clone(),
            )),
        }
    }
}

/// Percent-encodes a query-string value.
pub(crate) fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_escapes_reserved_characters() {
        assert_eq!(encode("bell pepper"), "bell%20pepper");
        assert_eq!(encode("a,b&c=d"), "a%2Cb%26c%3Dd");
        assert_eq!(encode("crème"), "cr%C3%A8me");
        assert_eq!(encode("plain-text_1.0~"), "plain-text_1.0~");
    }
}
