use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::expiry::ExpiryStatus;
use crate::food::{FoodCategory, StorageLocation, Unit};
use crate::{Id, ValidationError, new_id};

/// Something the household currently has in the kitchen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PantryItem {
    pub id: Id,
    pub name: String,
    pub category: FoodCategory,
    pub location: StorageLocation,
    pub quantity: f64,
    pub unit: Unit,
    pub expires_on: Option<NaiveDate>,
    pub added_on: NaiveDate,
}

impl PantryItem {
    pub fn new(
        name: &str,
        category: FoodCategory,
        location: StorageLocation,
        quantity: f64,
        unit: Unit,
        expires_on: Option<NaiveDate>,
        today: NaiveDate,
    ) -> Result<Self, ValidationError> {
        let item = Self {
            id: new_id(),
            name: name.trim().to_string(),
            category,
            location,
            quantity,
            unit,
            expires_on,
            added_on: today,
        };
        item.validate()?;
        Ok(item)
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.name.trim().is_empty() {
            return Err(ValidationError::EmptyName);
        }
        if !self.quantity.is_finite() || self.quantity <= 0.0 {
            return Err(ValidationError::InvalidQuantity);
        }
        Ok(())
    }

    pub fn expiry_status(&self, today: NaiveDate, lead_days: u32) -> ExpiryStatus {
        ExpiryStatus::of(self.expires_on, today, lead_days)
    }

    /// Removes `amount` from the item. Returns `true` when nothing is left
    /// and the item should be deleted.
    pub fn consume(&mut self, amount: f64) -> Result<bool, ValidationError> {
        if !amount.is_finite() || amount <= 0.0 {
            return Err(ValidationError::InvalidQuantity);
        }
        self.quantity = (self.quantity - amount).max(0.0);
        Ok(self.quantity <= f64::EPSILON)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 14).unwrap()
    }

    fn milk(quantity: f64) -> Result<PantryItem, ValidationError> {
        PantryItem::new(
            " Milk ",
            FoodCategory::Dairy,
            StorageLocation::Fridge,
            quantity,
            Unit::Litre,
            None,
            today(),
        )
    }

    #[test]
    fn new_trims_name_and_stamps_date() {
        let item = milk(1.0).unwrap();
        assert_eq!(item.name, "Milk");
        assert_eq!(item.added_on, today());
    }

    #[test]
    fn rejects_empty_name() {
        let result = PantryItem::new(
            "  ",
            FoodCategory::Other,
            StorageLocation::Pantry,
            1.0,
            Unit::Piece,
            None,
            today(),
        );
        assert_eq!(result.unwrap_err(), ValidationError::EmptyName);
    }

    #[test]
    fn rejects_non_positive_or_nan_quantity() {
        assert_eq!(milk(0.0).unwrap_err(), ValidationError::InvalidQuantity);
        assert_eq!(milk(-1.0).unwrap_err(), ValidationError::InvalidQuantity);
        assert_eq!(
            milk(f64::NAN).unwrap_err(),
            ValidationError::InvalidQuantity
        );
    }

    #[test]
    fn consume_part_keeps_item() {
        let mut item = milk(2.0).unwrap();
        assert!(!item.consume(0.5).unwrap());
        assert_eq!(item.quantity, 1.5);
    }

    #[test]
    fn consume_all_or_more_empties_item() {
        let mut item = milk(1.0).unwrap();
        assert!(item.consume(3.0).unwrap());
        assert_eq!(item.quantity, 0.0);
    }

    #[test]
    fn consume_rejects_bad_amount() {
        let mut item = milk(1.0).unwrap();
        assert!(item.consume(0.0).is_err());
        assert_eq!(item.quantity, 1.0);
    }
}
