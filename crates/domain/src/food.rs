use serde::{Deserialize, Serialize};

/// Type of food. Drives grouping in the pantry, diet rules and the default
/// shelf life suggested when an item is added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum FoodCategory {
    Vegetable,
    Fruit,
    Meat,
    Fish,
    Shellfish,
    Dairy,
    Egg,
    Grain,
    Legume,
    Nut,
    Bakery,
    Condiment,
    Beverage,
    Sweet,
    Other,
}

impl FoodCategory {
    pub const ALL: [FoodCategory; 15] = [
        Self::Vegetable,
        Self::Fruit,
        Self::Meat,
        Self::Fish,
        Self::Shellfish,
        Self::Dairy,
        Self::Egg,
        Self::Grain,
        Self::Legume,
        Self::Nut,
        Self::Bakery,
        Self::Condiment,
        Self::Beverage,
        Self::Sweet,
        Self::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Vegetable => "Vegetables",
            Self::Fruit => "Fruit",
            Self::Meat => "Meat",
            Self::Fish => "Fish",
            Self::Shellfish => "Shellfish",
            Self::Dairy => "Dairy",
            Self::Egg => "Eggs",
            Self::Grain => "Grains & pasta",
            Self::Legume => "Legumes",
            Self::Nut => "Nuts & seeds",
            Self::Bakery => "Bakery",
            Self::Condiment => "Condiments & spices",
            Self::Beverage => "Drinks",
            Self::Sweet => "Sweets",
            Self::Other => "Other",
        }
    }

    /// Conservative shelf life, in days, used to pre-fill the expiry date.
    /// `None` means "no sensible default" and the field is left empty.
    pub fn default_shelf_life_days(self, location: &StorageLocation) -> Option<u32> {
        let fridge = match self {
            Self::Vegetable => 7,
            Self::Fruit => 7,
            Self::Meat => 2,
            Self::Fish | Self::Shellfish => 1,
            Self::Dairy => 7,
            Self::Egg => 21,
            Self::Bakery => 4,
            Self::Legume | Self::Grain | Self::Nut => 180,
            Self::Condiment => 180,
            Self::Beverage => 30,
            Self::Sweet => 60,
            Self::Other => return None,
        };
        match location {
            StorageLocation::Freezer => Some(match self {
                Self::Meat | Self::Fish | Self::Shellfish => 120,
                Self::Bakery => 90,
                _ => 240,
            }),
            StorageLocation::Fridge => Some(fridge),
            // Room temperature: perishables keep less well, dry goods the same.
            StorageLocation::Pantry | StorageLocation::Custom(_) => match self {
                Self::Meat | Self::Fish | Self::Shellfish | Self::Dairy => None,
                Self::Vegetable | Self::Fruit => Some(5),
                _ => Some(fridge),
            },
        }
    }
}

/// Where an item is kept in the kitchen.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum StorageLocation {
    Fridge,
    Freezer,
    Pantry,
    Custom(String),
}

impl StorageLocation {
    pub fn label(&self) -> &str {
        match self {
            Self::Fridge => "Fridge",
            Self::Freezer => "Freezer",
            Self::Pantry => "Pantry",
            Self::Custom(name) => name,
        }
    }

    /// Parses a label back into a location; anything unknown is a custom one.
    pub fn from_label(label: &str) -> Self {
        match label.trim() {
            "Fridge" => Self::Fridge,
            "Freezer" => Self::Freezer,
            "Pantry" | "" => Self::Pantry,
            other => Self::Custom(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Unit {
    Piece,
    Gram,
    Kilogram,
    Millilitre,
    Litre,
    Pack,
}

impl Unit {
    pub const ALL: [Unit; 6] = [
        Self::Piece,
        Self::Gram,
        Self::Kilogram,
        Self::Millilitre,
        Self::Litre,
        Self::Pack,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Piece => "pc",
            Self::Gram => "g",
            Self::Kilogram => "kg",
            Self::Millilitre => "ml",
            Self::Litre => "l",
            Self::Pack => "pack",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|u| u.label() == label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn location_label_round_trips() {
        for loc in [
            StorageLocation::Fridge,
            StorageLocation::Freezer,
            StorageLocation::Pantry,
            StorageLocation::Custom("Cellar".into()),
        ] {
            assert_eq!(StorageLocation::from_label(loc.label()), loc);
        }
    }

    #[test]
    fn unit_label_round_trips() {
        for unit in Unit::ALL {
            assert_eq!(Unit::from_label(unit.label()), Some(unit));
        }
        assert_eq!(Unit::from_label("bushel"), None);
    }

    #[test]
    fn freezer_extends_shelf_life_of_meat() {
        let fridge = FoodCategory::Meat.default_shelf_life_days(&StorageLocation::Fridge);
        let freezer = FoodCategory::Meat.default_shelf_life_days(&StorageLocation::Freezer);
        assert!(freezer > fridge);
    }

    #[test]
    fn no_default_for_meat_at_room_temperature() {
        assert_eq!(
            FoodCategory::Meat.default_shelf_life_days(&StorageLocation::Pantry),
            None
        );
    }
}
