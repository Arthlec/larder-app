//! Dish recommendation: which recipes can be cooked with what is in stock.

use std::collections::{HashMap, HashSet};

use chrono::NaiveDate;

use crate::catalogue::{IngredientCatalogue, IngredientKey};
use crate::diet::{DietCheck, DietProfile};
use crate::pantry::PantryItem;
use crate::recipe::Recipe;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchSettings {
    /// A dish missing more ingredients than this is not suggested at all.
    pub max_missing: usize,
    /// Days before expiry at which an item counts as "use it soon".
    pub lead_days: u32,
    /// Ingredients assumed to always be at hand (salt, water, ...).
    pub staples: Vec<String>,
}

impl Default for MatchSettings {
    fn default() -> Self {
        Self {
            max_missing: 3,
            lead_days: 3,
            staples: ["salt", "pepper", "water", "oil", "olive oil"]
                .map(String::from)
                .to_vec(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeMatch {
    pub recipe: Recipe,
    /// Ingredient names (as written in the recipe) not found in the pantry.
    pub missing: Vec<String>,
    /// How many soon-to-expire pantry items this dish would use up.
    pub uses_expiring: usize,
    /// `Unverified` when an ingredient is unknown to the catalogue.
    pub diet_check: DietCheck,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recommendations {
    /// Every ingredient is available.
    pub ready: Vec<RecipeMatch>,
    /// A few ingredients are missing (at most `max_missing`).
    pub almost: Vec<RecipeMatch>,
}

impl Recommendations {
    pub fn is_empty(&self) -> bool {
        self.ready.is_empty() && self.almost.is_empty()
    }
}

/// Ranks `recipes` against the pantry.
///
/// - Recipes incompatible with the diet profile are dropped.
/// - Expired pantry items do not count as available.
/// - Staples count as available even when not in the pantry.
/// - Quantities are not compared: having an ingredient is enough.
/// - Both tiers are ordered by fewest missing ingredients, then by most
///   expiring items used, then by title (so the order is stable).
pub fn recommend(
    recipes: &[Recipe],
    pantry: &[PantryItem],
    profile: &DietProfile,
    catalogue: &IngredientCatalogue,
    settings: &MatchSettings,
    today: NaiveDate,
) -> Recommendations {
    // key -> is at least one usable item of it expiring soon?
    let mut stock: HashMap<IngredientKey, bool> = HashMap::new();
    for item in pantry {
        let status = item.expiry_status(today, settings.lead_days);
        if status.is_expired() {
            continue;
        }
        *stock.entry(catalogue.key(&item.name)).or_insert(false) |= status.needs_attention();
    }
    let staples: HashSet<IngredientKey> =
        settings.staples.iter().map(|s| catalogue.key(s)).collect();

    let mut out = Recommendations::default();
    for recipe in recipes {
        let diet_check = recipe.check_diet(catalogue, profile);
        if diet_check == DietCheck::Incompatible {
            continue;
        }
        let mut missing = Vec::new();
        let mut expiring_used = HashSet::new();
        let mut seen = HashSet::new();
        for ingredient in &recipe.ingredients {
            let key = catalogue.key(&ingredient.name);
            if key.as_str().is_empty() || !seen.insert(key.clone()) {
                continue;
            }
            match stock.get(&key) {
                Some(expiring) => {
                    if *expiring {
                        expiring_used.insert(key);
                    }
                }
                None if staples.contains(&key) => {}
                None => missing.push(ingredient.name.clone()),
            }
        }
        if missing.len() > settings.max_missing {
            continue;
        }
        let m = RecipeMatch {
            recipe: recipe.clone(),
            missing,
            uses_expiring: expiring_used.len(),
            diet_check,
        };
        if m.missing.is_empty() {
            out.ready.push(m);
        } else {
            out.almost.push(m);
        }
    }
    let order = |a: &RecipeMatch, b: &RecipeMatch| {
        a.missing
            .len()
            .cmp(&b.missing.len())
            .then(b.uses_expiring.cmp(&a.uses_expiring))
            .then_with(|| a.recipe.title.cmp(&b.recipe.title))
    };
    out.ready.sort_by(order);
    out.almost.sort_by(order);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diet::{Diet, Exclusion};
    use crate::food::{FoodCategory, StorageLocation, Unit};
    use crate::recipe::RecipeIngredient;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 14).unwrap()
    }

    fn item(name: &str, expires_in: Option<i64>) -> PantryItem {
        PantryItem {
            id: crate::new_id(),
            name: name.to_string(),
            category: FoodCategory::Other,
            location: StorageLocation::Fridge,
            quantity: 1.0,
            unit: Unit::Piece,
            expires_on: expires_in.map(|d| today() + chrono::Duration::days(d)),
            added_on: today(),
        }
    }

    fn recipe(title: &str, ingredients: &[&str]) -> Recipe {
        Recipe::own(
            title,
            ingredients
                .iter()
                .map(|n| RecipeIngredient::new(n, ""))
                .collect(),
            "",
        )
        .unwrap()
    }

    fn run(recipes: &[Recipe], pantry: &[PantryItem], profile: &DietProfile) -> Recommendations {
        recommend(
            recipes,
            pantry,
            profile,
            &IngredientCatalogue::bundled(),
            &MatchSettings::default(),
            today(),
        )
    }

    fn omnivore() -> DietProfile {
        DietProfile::new(Diet::Omnivore)
    }

    fn titles(matches: &[RecipeMatch]) -> Vec<&str> {
        matches.iter().map(|m| m.recipe.title.as_str()).collect()
    }

    #[test]
    fn fully_available_recipe_is_ready() {
        let pantry = [item("Eggs", None), item("butter", None)];
        let r = run(
            &[recipe("Omelette", &["egg", "Butter"])],
            &pantry,
            &omnivore(),
        );
        assert_eq!(titles(&r.ready), ["Omelette"]);
        assert!(r.almost.is_empty());
        assert!(r.ready[0].missing.is_empty());
    }

    #[test]
    fn staples_are_assumed_available() {
        let pantry = [item("eggs", None)];
        let r = run(
            &[recipe("Boiled egg", &["egg", "water", "salt"])],
            &pantry,
            &omnivore(),
        );
        assert_eq!(titles(&r.ready), ["Boiled egg"]);
    }

    #[test]
    fn recipe_missing_a_few_goes_to_second_tier_with_names() {
        let pantry = [item("pasta", None)];
        let r = run(
            &[recipe(
                "Pasta al pomodoro",
                &["spaghetti", "Tomatoes", "basil"],
            )],
            &pantry,
            &omnivore(),
        );
        assert!(r.ready.is_empty());
        assert_eq!(titles(&r.almost), ["Pasta al pomodoro"]);
        assert_eq!(r.almost[0].missing, ["Tomatoes", "basil"]);
    }

    #[test]
    fn recipe_missing_too_many_is_dropped() {
        let r = run(
            &[recipe("Feast", &["beef", "carrot", "leek", "potato"])],
            &[],
            &omnivore(),
        );
        assert!(r.is_empty());
    }

    #[test]
    fn max_missing_boundary_is_inclusive() {
        let r = run(
            &[recipe("Soup", &["carrot", "leek", "potato"])],
            &[],
            &omnivore(),
        );
        assert_eq!(titles(&r.almost), ["Soup"]);
    }

    #[test]
    fn aliases_and_plurals_match() {
        let pantry = [item("Zucchini", None), item("scallions", None)];
        let r = run(
            &[recipe(
                "Stir fry",
                &["courgettes", "2 spring onions, sliced"],
            )],
            &pantry,
            &omnivore(),
        );
        assert_eq!(titles(&r.ready), ["Stir fry"]);
    }

    #[test]
    fn expired_items_do_not_count() {
        let pantry = [item("milk", Some(-1))];
        let r = run(&[recipe("Milkshake", &["milk"])], &pantry, &omnivore());
        assert!(r.ready.is_empty());
        assert_eq!(r.almost[0].missing, ["milk"]);
    }

    #[test]
    fn fresh_duplicate_of_an_expired_item_counts() {
        let pantry = [item("milk", Some(-1)), item("milk", Some(5))];
        let r = run(&[recipe("Milkshake", &["milk"])], &pantry, &omnivore());
        assert_eq!(titles(&r.ready), ["Milkshake"]);
    }

    #[test]
    fn incompatible_recipes_are_hidden() {
        let pantry = [item("bacon", None), item("eggs", None)];
        let recipes = [recipe("Bacon and eggs", &["bacon", "egg"])];
        let vegetarian = DietProfile::new(Diet::Vegetarian);
        assert!(run(&recipes, &pantry, &vegetarian).is_empty());
        assert_eq!(run(&recipes, &pantry, &omnivore()).ready.len(), 1);
    }

    #[test]
    fn exclusions_hide_recipes() {
        let pantry = [item("pasta", None)];
        let no_gluten = DietProfile::with_exclusions(Diet::Omnivore, [Exclusion::Gluten]);
        assert!(run(&[recipe("Plain pasta", &["pasta"])], &pantry, &no_gluten).is_empty());
    }

    #[test]
    fn unknown_ingredient_is_kept_but_flagged() {
        let pantry = [item("dragon fruit", None)];
        let vegan = DietProfile::new(Diet::Vegan);
        let r = run(&[recipe("Fruit bowl", &["Dragon fruits"])], &pantry, &vegan);
        assert_eq!(r.ready[0].diet_check, DietCheck::Unverified);
    }

    #[test]
    fn dishes_using_expiring_food_come_first() {
        let pantry = [
            item("spinach", Some(1)),
            item("eggs", Some(20)),
            item("rice", None),
        ];
        let recipes = [
            recipe("Egg fried rice", &["egg", "rice"]),
            recipe("Spinach omelette", &["egg", "spinach"]),
        ];
        let r = run(&recipes, &pantry, &omnivore());
        assert_eq!(titles(&r.ready), ["Spinach omelette", "Egg fried rice"]);
        assert_eq!(r.ready[0].uses_expiring, 1);
        assert_eq!(r.ready[1].uses_expiring, 0);
    }

    #[test]
    fn second_tier_sorted_by_fewest_missing() {
        let pantry = [item("rice", None)];
        let recipes = [
            recipe("B two missing", &["rice", "leek", "carrot"]),
            recipe("A one missing", &["rice", "leek"]),
        ];
        let r = run(&recipes, &pantry, &omnivore());
        assert_eq!(titles(&r.almost), ["A one missing", "B two missing"]);
    }

    #[test]
    fn repeated_ingredient_is_counted_once() {
        let r = run(
            &[recipe(
                "Lemon cake",
                &["lemon juice", "lemon zest", "flour", "egg"],
            )],
            &[],
            &omnivore(),
        );
        assert_eq!(r.almost[0].missing.len(), 3);
    }
}
