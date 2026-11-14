use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::food::{FoodCategory, StorageLocation, Unit};
use crate::pantry::PantryItem;
use crate::{Id, ValidationError, new_id};

/// One line of the shopping list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShoppingItem {
    pub id: Id,
    pub name: String,
    pub category: FoodCategory,
    pub quantity: f64,
    pub unit: Unit,
    /// Ticked in the shop, not yet put away.
    pub checked: bool,
}

impl ShoppingItem {
    pub fn new(
        name: &str,
        category: FoodCategory,
        quantity: f64,
        unit: Unit,
    ) -> Result<Self, ValidationError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(ValidationError::EmptyName);
        }
        if !quantity.is_finite() || quantity <= 0.0 {
            return Err(ValidationError::InvalidQuantity);
        }
        Ok(Self {
            id: new_id(),
            name: name.to_string(),
            category,
            quantity,
            unit,
            checked: false,
        })
    }

    /// The pantry item this line becomes once bought. The expiry date is
    /// pre-filled from the category's default shelf life.
    pub fn into_pantry_item(self, location: StorageLocation, today: NaiveDate) -> PantryItem {
        let expires_on = self
            .category
            .default_shelf_life_days(&location)
            .map(|days| today + chrono::Days::new(u64::from(days)));
        PantryItem {
            id: new_id(),
            name: self.name,
            category: self.category,
            location,
            quantity: self.quantity,
            unit: self.unit,
            expires_on,
            added_on: today,
        }
    }
}

/// Where food of a category is normally put away.
pub fn default_location(category: FoodCategory) -> StorageLocation {
    use FoodCategory::*;
    match category {
        Vegetable | Fruit | Meat | Fish | Shellfish | Dairy | Egg => StorageLocation::Fridge,
        _ => StorageLocation::Pantry,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 14).unwrap()
    }

    #[test]
    fn new_item_is_unchecked_and_trimmed() {
        let item = ShoppingItem::new(" Eggs ", FoodCategory::Egg, 6.0, Unit::Piece).unwrap();
        assert_eq!(item.name, "Eggs");
        assert!(!item.checked);
    }

    #[test]
    fn rejects_invalid_input() {
        assert_eq!(
            ShoppingItem::new("", FoodCategory::Egg, 6.0, Unit::Piece).unwrap_err(),
            ValidationError::EmptyName
        );
        assert_eq!(
            ShoppingItem::new("Eggs", FoodCategory::Egg, 0.0, Unit::Piece).unwrap_err(),
            ValidationError::InvalidQuantity
        );
    }

    #[test]
    fn bought_item_gets_default_expiry() {
        let item = ShoppingItem::new("Eggs", FoodCategory::Egg, 6.0, Unit::Piece).unwrap();
        let shopping_id = item.id;
        let pantry = item.into_pantry_item(StorageLocation::Fridge, today());
        assert_eq!(pantry.name, "Eggs");
        assert_eq!(pantry.quantity, 6.0);
        assert_eq!(pantry.added_on, today());
        assert_eq!(
            pantry.expires_on,
            Some(NaiveDate::from_ymd_opt(2026, 12, 5).unwrap())
        );
        assert_ne!(pantry.id, shopping_id);
    }

    #[test]
    fn bought_item_without_default_shelf_life_has_no_expiry() {
        let item = ShoppingItem::new("Foil", FoodCategory::Other, 1.0, Unit::Piece).unwrap();
        let pantry = item.into_pantry_item(StorageLocation::Pantry, today());
        assert_eq!(pantry.expires_on, None);
    }

    #[test]
    fn perishables_default_to_fridge() {
        assert_eq!(
            default_location(FoodCategory::Dairy),
            StorageLocation::Fridge
        );
        assert_eq!(
            default_location(FoodCategory::Grain),
            StorageLocation::Pantry
        );
    }
}
