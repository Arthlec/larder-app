use serde::{Deserialize, Serialize};

use crate::catalogue::IngredientCatalogue;
use crate::diet::{DietCheck, DietProfile};
use crate::{Id, ValidationError, new_id};

/// Where a recipe comes from, which also says whether it is usable offline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RecipeSource {
    /// Fetched from a recipe API for this search; needs internet.
    Online,
    /// Written by a household member; stored on the device and synced.
    Own,
    /// An online recipe saved as a favourite; stored on the device and synced.
    Favourite,
}

impl RecipeSource {
    pub fn is_offline(self) -> bool {
        !matches!(self, Self::Online)
    }

    /// Text of the badge shown on every recipe card.
    pub fn badge(self) -> &'static str {
        match self {
            Self::Online => "Online",
            Self::Own => "Offline · My recipe",
            Self::Favourite => "Offline · Favourite",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeIngredient {
    pub name: String,
    /// Free text such as "200 g" or "1 cup"; not interpreted.
    #[serde(default)]
    pub measure: String,
}

impl RecipeIngredient {
    pub fn new(name: &str, measure: &str) -> Self {
        Self {
            name: name.trim().to_string(),
            measure: measure.trim().to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipe {
    pub id: Id,
    pub title: String,
    pub source: RecipeSource,
    pub ingredients: Vec<RecipeIngredient>,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub image_url: Option<String>,
    #[serde(default)]
    pub source_url: Option<String>,
    /// `"<provider>:<id>"` for recipes that came from an API. Lets the app
    /// recognise an online result that is already a favourite.
    #[serde(default)]
    pub external_id: Option<String>,
}

impl Recipe {
    /// A recipe written by the user.
    pub fn own(
        title: &str,
        ingredients: Vec<RecipeIngredient>,
        instructions: &str,
    ) -> Result<Self, ValidationError> {
        let recipe = Self {
            id: new_id(),
            title: title.trim().to_string(),
            source: RecipeSource::Own,
            ingredients: ingredients
                .into_iter()
                .filter(|i| !i.name.trim().is_empty())
                .collect(),
            instructions: instructions.trim().to_string(),
            image_url: None,
            source_url: None,
            external_id: None,
        };
        recipe.validate()?;
        Ok(recipe)
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.title.trim().is_empty() {
            return Err(ValidationError::EmptyName);
        }
        if self.ingredients.is_empty() {
            return Err(ValidationError::NoIngredients);
        }
        Ok(())
    }

    /// Copy of an online recipe to keep offline. Keeps the same id so that
    /// favouriting the same result twice does not duplicate it.
    pub fn as_favourite(&self) -> Recipe {
        Recipe {
            source: RecipeSource::Favourite,
            ..self.clone()
        }
    }

    /// Worst diet check across all ingredients.
    pub fn check_diet(&self, catalogue: &IngredientCatalogue, profile: &DietProfile) -> DietCheck {
        self.ingredients
            .iter()
            .map(|i| catalogue.check(&i.name, profile))
            .fold(DietCheck::Compatible, DietCheck::worst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diet::Diet;

    fn ing(names: &[&str]) -> Vec<RecipeIngredient> {
        names.iter().map(|n| RecipeIngredient::new(n, "")).collect()
    }

    #[test]
    fn own_recipe_is_offline() {
        let r = Recipe::own(" Omelette ", ing(&["eggs", "butter"]), "Whisk. Fry.").unwrap();
        assert_eq!(r.title, "Omelette");
        assert_eq!(r.source, RecipeSource::Own);
        assert!(r.source.is_offline());
    }

    #[test]
    fn own_recipe_needs_title_and_ingredients() {
        assert_eq!(
            Recipe::own("", ing(&["eggs"]), "").unwrap_err(),
            ValidationError::EmptyName
        );
        assert_eq!(
            Recipe::own("Air", ing(&["  "]), "").unwrap_err(),
            ValidationError::NoIngredients
        );
    }

    #[test]
    fn favourite_keeps_identity_and_becomes_offline() {
        let mut online = Recipe::own("Curry", ing(&["rice"]), "").unwrap();
        online.source = RecipeSource::Online;
        online.external_id = Some("themealdb:1".into());
        assert!(!online.source.is_offline());
        let fav = online.as_favourite();
        assert_eq!(fav.id, online.id);
        assert_eq!(fav.external_id, online.external_id);
        assert!(fav.source.is_offline());
    }

    #[test]
    fn badges_distinguish_online_from_offline() {
        assert_eq!(RecipeSource::Online.badge(), "Online");
        assert!(RecipeSource::Own.badge().starts_with("Offline"));
        assert!(RecipeSource::Favourite.badge().starts_with("Offline"));
    }

    #[test]
    fn diet_check_is_worst_of_ingredients() {
        let c = IngredientCatalogue::bundled();
        let vegetarian = DietProfile::new(Diet::Vegetarian);
        let ok = Recipe::own("Salad", ing(&["tomato", "feta"]), "").unwrap();
        let unknown = Recipe::own("Odd", ing(&["tomato", "dragon fruit"]), "").unwrap();
        let meat = Recipe::own("BLT", ing(&["dragon fruit", "bacon"]), "").unwrap();
        assert_eq!(ok.check_diet(&c, &vegetarian), DietCheck::Compatible);
        assert_eq!(unknown.check_diet(&c, &vegetarian), DietCheck::Unverified);
        assert_eq!(meat.check_diet(&c, &vegetarian), DietCheck::Incompatible);
    }
}
