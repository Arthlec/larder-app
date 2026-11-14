use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::food::FoodCategory;

/// The regime the user follows. Asked on first launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Diet {
    Omnivore,
    Pescatarian,
    Vegetarian,
    Vegan,
}

impl Diet {
    pub const ALL: [Diet; 4] = [
        Self::Omnivore,
        Self::Pescatarian,
        Self::Vegetarian,
        Self::Vegan,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Omnivore => "Omnivore",
            Self::Pescatarian => "Pescatarian",
            Self::Vegetarian => "Vegetarian",
            Self::Vegan => "Vegan",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Omnivore => "I eat everything",
            Self::Pescatarian => "No meat, but fish and seafood",
            Self::Vegetarian => "No meat or fish",
            Self::Vegan => "No animal products",
        }
    }

    /// Whether food of this category is allowed by the diet.
    pub fn allows_category(self, category: FoodCategory) -> bool {
        use FoodCategory::*;
        match self {
            Self::Omnivore => true,
            Self::Pescatarian => category != Meat,
            Self::Vegetarian => !matches!(category, Meat | Fish | Shellfish),
            Self::Vegan => !matches!(category, Meat | Fish | Shellfish | Dairy | Egg),
        }
    }
}

/// Things the user avoids on top of the diet (intolerances, allergies).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Exclusion {
    Gluten,
    Lactose,
    Nuts,
    Eggs,
    Shellfish,
}

impl Exclusion {
    pub const ALL: [Exclusion; 5] = [
        Self::Gluten,
        Self::Lactose,
        Self::Nuts,
        Self::Eggs,
        Self::Shellfish,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Gluten => "Gluten",
            Self::Lactose => "Lactose",
            Self::Nuts => "Nuts",
            Self::Eggs => "Eggs",
            Self::Shellfish => "Shellfish",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DietProfile {
    pub diet: Diet,
    #[serde(default)]
    pub exclusions: BTreeSet<Exclusion>,
}

impl DietProfile {
    pub fn new(diet: Diet) -> Self {
        Self {
            diet,
            exclusions: BTreeSet::new(),
        }
    }

    pub fn with_exclusions(diet: Diet, exclusions: impl IntoIterator<Item = Exclusion>) -> Self {
        Self {
            diet,
            exclusions: exclusions.into_iter().collect(),
        }
    }
}

/// Result of checking an ingredient or a recipe against a profile.
///
/// `Unverified` means at least one ingredient is unknown to the catalogue, so
/// the app cannot promise the dish fits; it is shown with a warning instead of
/// being hidden or silently approved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DietCheck {
    Compatible,
    Unverified,
    Incompatible,
}

impl DietCheck {
    /// Combines checks of several ingredients: the worst one wins.
    pub fn worst(self, other: DietCheck) -> DietCheck {
        self.max(other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use FoodCategory::*;

    #[test]
    fn omnivore_allows_everything() {
        assert!(
            FoodCategory::ALL
                .iter()
                .all(|c| Diet::Omnivore.allows_category(*c))
        );
    }

    #[test]
    fn pescatarian_allows_fish_not_meat() {
        assert!(Diet::Pescatarian.allows_category(Fish));
        assert!(Diet::Pescatarian.allows_category(Shellfish));
        assert!(!Diet::Pescatarian.allows_category(Meat));
    }

    #[test]
    fn vegetarian_allows_dairy_and_eggs_not_fish() {
        assert!(Diet::Vegetarian.allows_category(Dairy));
        assert!(Diet::Vegetarian.allows_category(Egg));
        assert!(!Diet::Vegetarian.allows_category(Fish));
        assert!(!Diet::Vegetarian.allows_category(Meat));
    }

    #[test]
    fn vegan_rejects_all_animal_products() {
        for c in [Meat, Fish, Shellfish, Dairy, Egg] {
            assert!(!Diet::Vegan.allows_category(c), "{c:?}");
        }
        assert!(Diet::Vegan.allows_category(Legume));
    }

    #[test]
    fn worst_check_wins() {
        use DietCheck::*;
        assert_eq!(Compatible.worst(Unverified), Unverified);
        assert_eq!(Unverified.worst(Incompatible), Incompatible);
        assert_eq!(Compatible.worst(Compatible), Compatible);
    }
}
