use std::sync::Arc;

use larder_domain::{
    FoodCategory, Id, IngredientCatalogue, PantryItem, ShoppingItem, StorageLocation, Unit,
    catalogue::normalise, shopping::default_location,
};

use crate::error::{AppError, AppResult};
use crate::ports::{Clock, PantryRepository, ShoppingRepository};

#[derive(Clone)]
pub struct ShoppingService {
    shopping: Arc<ShoppingRepository>,
    pantry: Arc<PantryRepository>,
    clock: Arc<dyn Clock>,
    catalogue: Arc<IngredientCatalogue>,
}

impl ShoppingService {
    pub fn new(
        shopping: Arc<ShoppingRepository>,
        pantry: Arc<PantryRepository>,
        clock: Arc<dyn Clock>,
        catalogue: Arc<IngredientCatalogue>,
    ) -> Self {
        Self {
            shopping,
            pantry,
            clock,
            catalogue,
        }
    }

    /// Unchecked lines first, then by category and name.
    pub fn list(&self) -> AppResult<Vec<ShoppingItem>> {
        let mut items = self.shopping.list()?;
        items.sort_by(|a, b| {
            (a.checked, a.category, a.name.to_lowercase()).cmp(&(
                b.checked,
                b.category,
                b.name.to_lowercase(),
            ))
        });
        Ok(items)
    }

    /// Adds a line. If the same product is already on the list, unticked and
    /// in the same unit, its quantity is increased instead.
    ///
    /// "Same" is the same words once normalised ("Tomato", "tomatoes"), not
    /// the same catalogue entry: Brie and Cheddar are both cheese, and
    /// someone who lists both wants both.
    pub fn add(
        &self,
        name: &str,
        category: Option<FoodCategory>,
        quantity: f64,
        unit: Unit,
    ) -> AppResult<ShoppingItem> {
        let category = category
            .or_else(|| self.catalogue.category(name))
            .unwrap_or(FoodCategory::Other);
        let new = ShoppingItem::new(name, category, quantity, unit)?;
        let product = product(&new.name);
        let existing = self
            .shopping
            .list()?
            .into_iter()
            .find(|i| !i.checked && i.unit == unit && product == self::product(&i.name));
        let item = match existing {
            Some(mut line) => {
                line.quantity += quantity;
                line
            }
            None => new,
        };
        self.shopping.save(&item)?;
        Ok(item)
    }

    /// Adds the ingredients a dish is missing, skipping those already listed.
    /// Returns how many lines were added.
    pub fn add_missing(&self, names: &[String]) -> AppResult<usize> {
        let mut listed: Vec<String> = self
            .shopping
            .list()?
            .into_iter()
            .filter(|i| !i.checked)
            .map(|i| i.name)
            .collect();
        let mut added = 0;
        for name in names {
            if self.catalogue.key(name).as_str().is_empty()
                || listed.iter().any(|l| self.covers(l, name))
            {
                continue;
            }
            let category = self.catalogue.category(name).unwrap_or(FoodCategory::Other);
            self.shopping
                .save(&ShoppingItem::new(name, category, 1.0, Unit::Piece)?)?;
            listed.push(name.clone());
            added += 1;
        }
        Ok(added)
    }

    /// Whether the line `listed` already answers a dish's need for `wanted`:
    /// the same words, or one catalogue entry of which one of the two is the
    /// general name ("zucchini" listed for "courgettes", "cheddar" listed
    /// for "cheese"). Two varieties do not cover each other: Cheddar on the
    /// list does not bring the Brie a dish asks for.
    fn covers(&self, listed: &str, wanted: &str) -> bool {
        if product(listed) == product(wanted) {
            return true;
        }
        let key = self.catalogue.key(wanted);
        key == self.catalogue.key(listed)
            && [listed, wanted]
                .iter()
                .any(|name| normalise(name) == key.as_str())
    }

    pub fn set_checked(&self, id: Id, checked: bool) -> AppResult<()> {
        let mut item = self.shopping.get(id)?.ok_or(AppError::NotFound)?;
        item.checked = checked;
        self.shopping.save(&item)
    }

    pub fn remove(&self, id: Id) -> AppResult<()> {
        self.shopping.delete(id)
    }

    /// The item has been bought: it leaves the list and enters the pantry,
    /// in `location` or the usual place for its category.
    pub fn mark_bought(&self, id: Id, location: Option<StorageLocation>) -> AppResult<PantryItem> {
        let item = self.shopping.get(id)?.ok_or(AppError::NotFound)?;
        let location = location.unwrap_or_else(|| default_location(item.category));
        let pantry_item = item.into_pantry_item(location, self.clock.today());
        // Pantry first: if the second step fails the item is listed twice,
        // which is visible and fixable, rather than lost.
        self.pantry.save(&pantry_item)?;
        self.shopping.delete(id)?;
        Ok(pantry_item)
    }

    /// Puts every ticked line away. Returns how many were moved.
    pub fn move_checked_to_pantry(&self) -> AppResult<usize> {
        let checked: Vec<_> = self
            .shopping
            .list()?
            .into_iter()
            .filter(|i| i.checked)
            .collect();
        for item in &checked {
            self.mark_bought(item.id, None)?;
        }
        Ok(checked.len())
    }
}

/// What two lines must share to be one product: the normalised name, or
/// the name as typed when normalisation leaves nothing of it.
fn product(name: &str) -> String {
    match normalise(name) {
        words if words.is_empty() => name.trim().to_lowercase(),
        words => words,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::Repository;
    use crate::testing::{FixedClock, MemRepo, day};
    use larder_domain::ValidationError;

    struct Fixture {
        service: ShoppingService,
        pantry: Arc<MemRepo<PantryItem>>,
    }

    fn fixture() -> Fixture {
        let pantry = Arc::new(MemRepo::<PantryItem>::default());
        Fixture {
            service: ShoppingService::new(
                Arc::new(MemRepo::<ShoppingItem>::default()),
                pantry.clone(),
                Arc::new(FixedClock(day(14))),
                Arc::new(IngredientCatalogue::bundled()),
            ),
            pantry,
        }
    }

    #[test]
    fn add_infers_category_from_catalogue() {
        let f = fixture();
        let item = f.service.add("Milk", None, 1.0, Unit::Litre).unwrap();
        assert_eq!(item.category, FoodCategory::Dairy);
    }

    #[test]
    fn add_respects_explicit_category() {
        let f = fixture();
        let item = f
            .service
            .add("Milk", Some(FoodCategory::Beverage), 1.0, Unit::Litre)
            .unwrap();
        assert_eq!(item.category, FoodCategory::Beverage);
    }

    #[test]
    fn add_same_ingredient_merges_quantities() {
        let f = fixture();
        f.service.add("Tomato", None, 2.0, Unit::Piece).unwrap();
        f.service.add("tomatoes", None, 3.0, Unit::Piece).unwrap();
        let list = f.service.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].quantity, 5.0);
    }

    #[test]
    fn two_varieties_of_one_ingredient_stay_two_lines() {
        let f = fixture();
        f.service.add("Cheddar", None, 1.0, Unit::Piece).unwrap();
        f.service.add("Brie", None, 1.0, Unit::Piece).unwrap();
        f.service.add("red wine", None, 1.0, Unit::Piece).unwrap();
        f.service.add("white wine", None, 1.0, Unit::Piece).unwrap();
        let list = f.service.list().unwrap();
        assert_eq!(list.len(), 4);
        assert!(list.iter().all(|line| line.quantity == 1.0));
    }

    #[test]
    fn add_missing_does_not_take_one_variety_for_another() {
        let f = fixture();
        f.service.add("Cheddar", None, 1.0, Unit::Piece).unwrap();
        let added = f
            .service
            .add_missing(&["Brie".into(), "cheese".into()])
            .unwrap();
        // The Brie is added; "cheese" is covered by the Cheddar.
        assert_eq!(added, 1);
    }

    #[test]
    fn add_same_ingredient_in_other_unit_stays_separate() {
        let f = fixture();
        f.service.add("flour", None, 1.0, Unit::Kilogram).unwrap();
        f.service.add("flour", None, 1.0, Unit::Pack).unwrap();
        assert_eq!(f.service.list().unwrap().len(), 2);
    }

    #[test]
    fn add_rejects_invalid_input() {
        let f = fixture();
        assert_eq!(
            f.service.add("", None, 1.0, Unit::Piece).unwrap_err(),
            AppError::Validation(ValidationError::EmptyName)
        );
    }

    #[test]
    fn add_missing_skips_what_is_already_listed() {
        let f = fixture();
        f.service.add("zucchini", None, 1.0, Unit::Piece).unwrap();
        let added = f
            .service
            .add_missing(&["Courgettes".into(), "Basil".into(), "basil".into()])
            .unwrap();
        assert_eq!(added, 1);
        assert_eq!(f.service.list().unwrap().len(), 2);
    }

    #[test]
    fn checked_items_sort_last() {
        let f = fixture();
        let apple = f.service.add("apple", None, 1.0, Unit::Piece).unwrap();
        f.service.add("rice", None, 1.0, Unit::Pack).unwrap();
        f.service.set_checked(apple.id, true).unwrap();
        let names: Vec<_> = f
            .service
            .list()
            .unwrap()
            .into_iter()
            .map(|i| i.name)
            .collect();
        assert_eq!(names, ["rice", "apple"]);
    }

    #[test]
    fn mark_bought_moves_item_to_pantry_with_defaults() {
        let f = fixture();
        let item = f.service.add("Milk", None, 2.0, Unit::Litre).unwrap();
        let bought = f.service.mark_bought(item.id, None).unwrap();
        assert!(f.service.list().unwrap().is_empty());
        let pantry = f.pantry.list().unwrap();
        assert_eq!(pantry, std::slice::from_ref(&bought));
        assert_eq!(bought.location, StorageLocation::Fridge);
        assert_eq!(bought.quantity, 2.0);
        assert_eq!(bought.expires_on, Some(day(21)));
    }

    #[test]
    fn mark_bought_honours_chosen_location() {
        let f = fixture();
        let item = f.service.add("Chicken", None, 1.0, Unit::Pack).unwrap();
        let bought = f
            .service
            .mark_bought(item.id, Some(StorageLocation::Freezer))
            .unwrap();
        assert_eq!(bought.location, StorageLocation::Freezer);
    }

    #[test]
    fn mark_bought_unknown_is_not_found() {
        let f = fixture();
        assert_eq!(
            f.service
                .mark_bought(larder_domain::new_id(), None)
                .unwrap_err(),
            AppError::NotFound
        );
    }

    #[test]
    fn move_checked_only_moves_ticked_lines() {
        let f = fixture();
        let a = f.service.add("apple", None, 1.0, Unit::Piece).unwrap();
        f.service.add("rice", None, 1.0, Unit::Pack).unwrap();
        f.service.set_checked(a.id, true).unwrap();
        assert_eq!(f.service.move_checked_to_pantry().unwrap(), 1);
        assert_eq!(f.service.list().unwrap().len(), 1);
        assert_eq!(f.pantry.list().unwrap()[0].name, "apple");
    }
}
