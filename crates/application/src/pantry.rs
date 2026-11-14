use std::sync::Arc;

use chrono::NaiveDate;
use larder_domain::{
    ExpiryStatus, FoodCategory, Id, IngredientCatalogue, PantryItem, StorageLocation, Unit,
    shopping::default_location,
};

use crate::error::{AppError, AppResult};
use crate::ports::{Clock, PantryRepository};

/// What the user types when adding an item.
#[derive(Debug, Clone, PartialEq)]
pub struct NewPantryItem {
    pub name: String,
    pub category: FoodCategory,
    pub location: StorageLocation,
    pub quantity: f64,
    pub unit: Unit,
    pub expires_on: Option<NaiveDate>,
}

/// Pre-filled values offered once a name has been typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub category: FoodCategory,
    pub location: StorageLocation,
    pub expires_on: Option<NaiveDate>,
}

#[derive(Clone)]
pub struct PantryService {
    repo: Arc<PantryRepository>,
    clock: Arc<dyn Clock>,
    catalogue: Arc<IngredientCatalogue>,
}

impl PantryService {
    pub fn new(
        repo: Arc<PantryRepository>,
        clock: Arc<dyn Clock>,
        catalogue: Arc<IngredientCatalogue>,
    ) -> Self {
        Self {
            repo,
            clock,
            catalogue,
        }
    }

    /// All items, soonest expiry first, undated items last, then by name.
    pub fn list(&self) -> AppResult<Vec<PantryItem>> {
        let mut items = self.repo.list()?;
        items.sort_by(|a, b| {
            let key = |i: &PantryItem| (i.expires_on.is_none(), i.expires_on);
            key(a)
                .cmp(&key(b))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(items)
    }

    pub fn add(&self, new: NewPantryItem) -> AppResult<PantryItem> {
        let item = PantryItem::new(
            &new.name,
            new.category,
            new.location,
            new.quantity,
            new.unit,
            new.expires_on,
            self.clock.today(),
        )?;
        self.repo.save(&item)?;
        Ok(item)
    }

    pub fn update(&self, item: &PantryItem) -> AppResult<()> {
        item.validate()?;
        if self.repo.get(item.id)?.is_none() {
            return Err(AppError::NotFound);
        }
        self.repo.save(item)
    }

    /// Uses up part of an item; removes it when nothing is left.
    /// Returns the remaining item, if any.
    pub fn consume(&self, id: Id, amount: f64) -> AppResult<Option<PantryItem>> {
        let mut item = self.repo.get(id)?.ok_or(AppError::NotFound)?;
        if item.consume(amount)? {
            self.repo.delete(id)?;
            Ok(None)
        } else {
            self.repo.save(&item)?;
            Ok(Some(item))
        }
    }

    pub fn remove(&self, id: Id) -> AppResult<()> {
        self.repo.delete(id)
    }

    /// Items expired or expiring within `lead_days`, most urgent first.
    pub fn needing_attention(&self, lead_days: u32) -> AppResult<Vec<(PantryItem, ExpiryStatus)>> {
        let today = self.clock.today();
        Ok(self
            .list()?
            .into_iter()
            .filter_map(|item| {
                let status = item.expiry_status(today, lead_days);
                status.needs_attention().then_some((item, status))
            })
            .collect())
    }

    /// Category, usual location and default expiry date for a typed name.
    pub fn suggest(&self, name: &str) -> Suggestion {
        let category = self.catalogue.category(name).unwrap_or(FoodCategory::Other);
        let location = default_location(category);
        let expires_on = self.default_expiry(category, &location);
        Suggestion {
            category,
            location,
            expires_on,
        }
    }

    pub fn default_expiry(
        &self,
        category: FoodCategory,
        location: &StorageLocation,
    ) -> Option<NaiveDate> {
        category
            .default_shelf_life_days(location)
            .map(|days| self.clock.today() + chrono::Days::new(u64::from(days)))
    }

    pub fn today(&self) -> NaiveDate {
        self.clock.today()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{FixedClock, MemRepo, day};
    use larder_domain::ValidationError;

    fn service() -> PantryService {
        PantryService::new(
            Arc::new(MemRepo::<PantryItem>::default()),
            Arc::new(FixedClock(day(14))),
            Arc::new(IngredientCatalogue::bundled()),
        )
    }

    fn new(name: &str, expires: Option<u32>) -> NewPantryItem {
        NewPantryItem {
            name: name.into(),
            category: FoodCategory::Other,
            location: StorageLocation::Fridge,
            quantity: 2.0,
            unit: Unit::Piece,
            expires_on: expires.map(day),
        }
    }

    #[test]
    fn add_persists_and_list_orders_by_expiry_then_name() {
        let s = service();
        s.add(new("yogurt", Some(20))).unwrap();
        s.add(new("rice", None)).unwrap();
        s.add(new("Apple", None)).unwrap();
        s.add(new("milk", Some(15))).unwrap();
        let names: Vec<_> = s.list().unwrap().into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["milk", "yogurt", "Apple", "rice"]);
    }

    #[test]
    fn add_rejects_invalid_item_and_stores_nothing() {
        let s = service();
        let err = s.add(new("  ", None)).unwrap_err();
        assert_eq!(err, AppError::Validation(ValidationError::EmptyName));
        assert!(s.list().unwrap().is_empty());
    }

    #[test]
    fn update_changes_item() {
        let s = service();
        let mut item = s.add(new("milk", None)).unwrap();
        item.location = StorageLocation::Freezer;
        s.update(&item).unwrap();
        assert_eq!(s.list().unwrap()[0].location, StorageLocation::Freezer);
    }

    #[test]
    fn update_unknown_item_is_not_found() {
        let s = service();
        let ghost = PantryItem::new(
            "ghost",
            FoodCategory::Other,
            StorageLocation::Pantry,
            1.0,
            Unit::Piece,
            None,
            day(1),
        )
        .unwrap();
        assert_eq!(s.update(&ghost).unwrap_err(), AppError::NotFound);
    }

    #[test]
    fn consume_part_then_all() {
        let s = service();
        let item = s.add(new("eggs", None)).unwrap();
        let left = s.consume(item.id, 0.5).unwrap().unwrap();
        assert_eq!(left.quantity, 1.5);
        assert_eq!(s.consume(item.id, 1.5).unwrap(), None);
        assert!(s.list().unwrap().is_empty());
    }

    #[test]
    fn consume_unknown_item_is_not_found() {
        assert_eq!(
            service().consume(larder_domain::new_id(), 1.0).unwrap_err(),
            AppError::NotFound
        );
    }

    #[test]
    fn needing_attention_lists_expired_and_soon_only() {
        let s = service();
        s.add(new("old ham", Some(12))).unwrap();
        s.add(new("milk", Some(16))).unwrap();
        s.add(new("jam", Some(30))).unwrap();
        s.add(new("rice", None)).unwrap();
        let found = s.needing_attention(3).unwrap();
        let names: Vec<_> = found.iter().map(|(i, _)| i.name.as_str()).collect();
        assert_eq!(names, ["old ham", "milk"]);
        assert_eq!(found[0].1, ExpiryStatus::Expired { days_ago: 2 });
        assert_eq!(found[1].1, ExpiryStatus::ExpiringSoon { days_left: 2 });
    }

    #[test]
    fn suggest_uses_catalogue() {
        let s = service().suggest("Chicken breasts");
        assert_eq!(s.category, FoodCategory::Meat);
        assert_eq!(s.location, StorageLocation::Fridge);
        assert_eq!(s.expires_on, Some(day(16)));
    }

    #[test]
    fn suggest_for_unknown_name_is_neutral() {
        let s = service().suggest("mystery");
        assert_eq!(s.category, FoodCategory::Other);
        assert_eq!(s.location, StorageLocation::Pantry);
        assert_eq!(s.expires_on, None);
    }
}
