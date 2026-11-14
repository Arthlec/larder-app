use std::collections::HashSet;
use std::sync::Arc;

use larder_domain::{
    Id, IngredientCatalogue, Recipe, RecipeIngredient, RecipeSource, Recommendations, recommend,
};

use crate::error::{AppError, AppResult};
use crate::ports::{
    CatalogQuery, CatalogSelector, Clock, PantryRepository, RecipeRepository, SettingsRepository,
};

/// What the recipe editor produces.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecipeDraft {
    pub title: String,
    pub ingredients: Vec<RecipeIngredient>,
    pub instructions: String,
}

/// What happened with the online part of a recommendation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OnlineStatus {
    /// Online recipes were fetched and are part of the result.
    Included,
    /// The caller asked for offline recipes only.
    NotRequested,
    /// The pantry is empty, so there was nothing to search for.
    NothingToSearch,
    /// The provider could not be reached; only offline recipes are shown.
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecommendationResult {
    pub recommendations: Recommendations,
    pub online: OnlineStatus,
}

#[derive(Clone)]
pub struct RecipeService {
    recipes: Arc<RecipeRepository>,
    pantry: Arc<PantryRepository>,
    settings: Arc<dyn SettingsRepository>,
    clock: Arc<dyn Clock>,
    catalogue: Arc<IngredientCatalogue>,
    online: Arc<dyn CatalogSelector>,
}

impl RecipeService {
    pub fn new(
        recipes: Arc<RecipeRepository>,
        pantry: Arc<PantryRepository>,
        settings: Arc<dyn SettingsRepository>,
        clock: Arc<dyn Clock>,
        catalogue: Arc<IngredientCatalogue>,
        online: Arc<dyn CatalogSelector>,
    ) -> Self {
        Self {
            recipes,
            pantry,
            settings,
            clock,
            catalogue,
            online,
        }
    }

    /// Own recipes and favourites, by title.
    pub fn list_offline(&self) -> AppResult<Vec<Recipe>> {
        let mut recipes = self.recipes.list()?;
        recipes.sort_by_key(|r| r.title.to_lowercase());
        Ok(recipes)
    }

    pub fn create_own(&self, draft: RecipeDraft) -> AppResult<Recipe> {
        let recipe = Recipe::own(&draft.title, draft.ingredients, &draft.instructions)?;
        self.recipes.save(&recipe)?;
        Ok(recipe)
    }

    /// Edits a recipe the household wrote. Favourites are copies of online
    /// recipes and are not editable.
    pub fn update_own(&self, id: Id, draft: RecipeDraft) -> AppResult<Recipe> {
        let existing = self.recipes.get(id)?.ok_or(AppError::NotFound)?;
        if existing.source != RecipeSource::Own {
            return Err(AppError::NotFound);
        }
        let mut recipe = Recipe::own(&draft.title, draft.ingredients, &draft.instructions)?;
        recipe.id = id;
        self.recipes.save(&recipe)?;
        Ok(recipe)
    }

    /// Saves an online recipe for offline use (and household sharing).
    pub fn favourite(&self, recipe: &Recipe) -> AppResult<Recipe> {
        let favourite = recipe.as_favourite();
        favourite.validate()?;
        self.recipes.save(&favourite)?;
        Ok(favourite)
    }

    /// Deletes an own recipe or removes a favourite.
    pub fn remove(&self, id: Id) -> AppResult<()> {
        self.recipes.delete(id)
    }

    /// Dishes for what is in the pantry: ready-to-cook first, then those
    /// missing a few ingredients. Offline recipes are always considered;
    /// online ones when `include_online` is set and the provider answers.
    /// A provider failure degrades to offline-only instead of failing.
    pub async fn recommend(&self, include_online: bool) -> AppResult<RecommendationResult> {
        let settings = self.settings.load()?;
        let profile = settings
            .profile
            .clone()
            .unwrap_or_else(|| larder_domain::DietProfile::new(larder_domain::Diet::Omnivore));
        let today = self.clock.today();
        let pantry = self.pantry.list()?;
        let mut candidates = self.recipes.list()?;

        let online = if !include_online {
            OnlineStatus::NotRequested
        } else {
            // Usable items, closest to expiry first, one name per ingredient.
            let mut usable: Vec<_> = pantry
                .iter()
                .filter(|i| {
                    !i.expiry_status(today, settings.reminder_lead_days)
                        .is_expired()
                })
                .collect();
            usable.sort_by_key(|i| (i.expires_on.is_none(), i.expires_on));
            let mut seen = HashSet::new();
            let ingredients: Vec<String> = usable
                .into_iter()
                .map(|i| self.catalogue.key(&i.name))
                .filter(|k| !k.as_str().is_empty() && seen.insert(k.clone()))
                .map(|k| k.0)
                .collect();
            if ingredients.is_empty() {
                OnlineStatus::NothingToSearch
            } else {
                let query = CatalogQuery {
                    ingredients,
                    profile: profile.clone(),
                };
                match self.online.select(&settings).search(&query).await {
                    Ok(found) => {
                        // A result already saved locally is shown once, as
                        // the offline copy.
                        let local: HashSet<Id> = candidates.iter().map(|r| r.id).collect();
                        candidates.extend(found.into_iter().filter(|r| !local.contains(&r.id)));
                        OnlineStatus::Included
                    }
                    Err(e) => OnlineStatus::Unavailable(e.to_string()),
                }
            }
        };

        let recommendations = recommend(
            &candidates,
            &pantry,
            &profile,
            &self.catalogue,
            &settings.match_settings(),
            today,
        );
        Ok(RecommendationResult {
            recommendations,
            online,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{FakeCatalog, FixedClock, MemRepo, MemSettings, day};
    use larder_domain::{
        Diet, DietProfile, FoodCategory, PantryItem, StorageLocation, Unit, ValidationError,
    };

    struct Fixture {
        service: RecipeService,
        pantry: Arc<MemRepo<PantryItem>>,
        settings: Arc<MemSettings>,
        catalog: Arc<FakeCatalog>,
    }

    fn fixture() -> Fixture {
        let pantry = Arc::new(MemRepo::<PantryItem>::default());
        let settings = Arc::new(MemSettings::default());
        let catalog = Arc::new(FakeCatalog::default());
        Fixture {
            service: RecipeService::new(
                Arc::new(MemRepo::<Recipe>::default()),
                pantry.clone(),
                settings.clone(),
                Arc::new(FixedClock(day(14))),
                Arc::new(IngredientCatalogue::bundled()),
                Arc::new(catalog.clone()),
            ),
            pantry,
            settings,
            catalog,
        }
    }

    fn stock(f: &Fixture, name: &str, expires: Option<u32>) {
        use crate::ports::Repository;
        f.pantry
            .save(&PantryItem {
                id: larder_domain::new_id(),
                name: name.into(),
                category: FoodCategory::Other,
                location: StorageLocation::Fridge,
                quantity: 1.0,
                unit: Unit::Piece,
                expires_on: expires.map(day),
                added_on: day(1),
            })
            .unwrap();
    }

    fn draft(title: &str, ingredients: &[&str]) -> RecipeDraft {
        RecipeDraft {
            title: title.into(),
            ingredients: ingredients
                .iter()
                .map(|n| RecipeIngredient::new(n, ""))
                .collect(),
            instructions: "Cook.".into(),
        }
    }

    fn online(title: &str, ingredients: &[&str]) -> Recipe {
        let external = format!("test:{title}");
        Recipe {
            id: larder_domain::id_for_external(&external),
            title: title.into(),
            source: RecipeSource::Online,
            ingredients: ingredients
                .iter()
                .map(|n| RecipeIngredient::new(n, ""))
                .collect(),
            instructions: String::new(),
            image_url: None,
            source_url: None,
            external_id: Some(external),
        }
    }

    fn titles(matches: &[larder_domain::RecipeMatch]) -> Vec<&str> {
        matches.iter().map(|m| m.recipe.title.as_str()).collect()
    }

    #[test]
    fn create_own_saves_offline_recipe() {
        let f = fixture();
        let r = f.service.create_own(draft("Omelette", &["egg"])).unwrap();
        assert_eq!(r.source, RecipeSource::Own);
        assert_eq!(f.service.list_offline().unwrap(), [r]);
    }

    #[test]
    fn create_own_rejects_empty_recipe() {
        let f = fixture();
        assert_eq!(
            f.service.create_own(draft("Air", &[])).unwrap_err(),
            AppError::Validation(ValidationError::NoIngredients)
        );
    }

    #[test]
    fn update_own_keeps_id() {
        let f = fixture();
        let r = f.service.create_own(draft("Omelette", &["egg"])).unwrap();
        let updated = f
            .service
            .update_own(r.id, draft("Cheese omelette", &["egg", "cheese"]))
            .unwrap();
        assert_eq!(updated.id, r.id);
        let all = f.service.list_offline().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].title, "Cheese omelette");
    }

    #[test]
    fn favourites_cannot_be_edited() {
        let f = fixture();
        let fav = f.service.favourite(&online("Curry", &["rice"])).unwrap();
        assert_eq!(
            f.service
                .update_own(fav.id, draft("Mine now", &["rice"]))
                .unwrap_err(),
            AppError::NotFound
        );
    }

    #[test]
    fn favourite_is_stored_offline_once() {
        let f = fixture();
        let recipe = online("Curry", &["rice"]);
        f.service.favourite(&recipe).unwrap();
        f.service.favourite(&recipe).unwrap();
        let all = f.service.list_offline().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].source, RecipeSource::Favourite);
    }

    #[test]
    fn remove_deletes_recipe() {
        let f = fixture();
        let r = f.service.create_own(draft("Omelette", &["egg"])).unwrap();
        f.service.remove(r.id).unwrap();
        assert!(f.service.list_offline().unwrap().is_empty());
    }

    #[tokio::test]
    async fn offline_only_does_not_call_the_provider() {
        let f = fixture();
        stock(&f, "eggs", None);
        f.service.create_own(draft("Omelette", &["egg"])).unwrap();
        let result = f.service.recommend(false).await.unwrap();
        assert_eq!(result.online, OnlineStatus::NotRequested);
        assert_eq!(titles(&result.recommendations.ready), ["Omelette"]);
        assert!(f.catalog.queries().is_empty());
    }

    #[tokio::test]
    async fn online_and_offline_recipes_are_ranked_together() {
        let f = fixture();
        stock(&f, "eggs", None);
        stock(&f, "rice", None);
        f.service.create_own(draft("Omelette", &["egg"])).unwrap();
        f.catalog.set_results(vec![
            online("Egg fried rice", &["egg", "rice"]),
            online("Paella", &["rice", "prawn", "chicken"]),
        ]);
        let result = f.service.recommend(true).await.unwrap();
        assert_eq!(result.online, OnlineStatus::Included);
        let ready = &result.recommendations.ready;
        assert_eq!(titles(ready), ["Egg fried rice", "Omelette"]);
        assert_eq!(ready[0].recipe.source, RecipeSource::Online);
        assert_eq!(ready[1].recipe.source, RecipeSource::Own);
        assert_eq!(titles(&result.recommendations.almost), ["Paella"]);
    }

    #[tokio::test]
    async fn provider_failure_falls_back_to_offline_recipes() {
        let f = fixture();
        stock(&f, "eggs", None);
        f.service.create_own(draft("Omelette", &["egg"])).unwrap();
        f.catalog.fail_with(AppError::Network("no route".into()));
        let result = f.service.recommend(true).await.unwrap();
        assert!(matches!(result.online, OnlineStatus::Unavailable(_)));
        assert_eq!(titles(&result.recommendations.ready), ["Omelette"]);
    }

    #[tokio::test]
    async fn favourited_online_result_is_shown_once_as_offline() {
        let f = fixture();
        stock(&f, "rice", None);
        let curry = online("Curry", &["rice"]);
        f.service.favourite(&curry).unwrap();
        f.catalog.set_results(vec![curry]);
        let result = f.service.recommend(true).await.unwrap();
        let ready = &result.recommendations.ready;
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].recipe.source, RecipeSource::Favourite);
    }

    #[tokio::test]
    async fn query_lists_usable_ingredients_most_urgent_first() {
        let f = fixture();
        stock(&f, "rice", None);
        stock(&f, "Tomatoes", Some(20));
        stock(&f, "cherry tomato", Some(18));
        stock(&f, "spinach", Some(15));
        stock(&f, "old milk", Some(10));
        f.service.recommend(true).await.unwrap();
        let queries = f.catalog.queries();
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].ingredients, ["spinach", "tomato", "rice"]);
    }

    #[tokio::test]
    async fn empty_pantry_skips_online_search() {
        let f = fixture();
        let result = f.service.recommend(true).await.unwrap();
        assert_eq!(result.online, OnlineStatus::NothingToSearch);
        assert!(f.catalog.queries().is_empty());
    }

    #[tokio::test]
    async fn diet_profile_filters_and_is_passed_to_provider() {
        let f = fixture();
        use crate::ports::SettingsRepository;
        let mut s = f.settings.load().unwrap();
        s.profile = Some(DietProfile::new(Diet::Vegetarian));
        f.settings.save(&s).unwrap();
        stock(&f, "eggs", None);
        stock(&f, "bacon", None);
        f.catalog.set_results(vec![
            online("Bacon and eggs", &["bacon", "egg"]),
            online("Boiled egg", &["egg"]),
        ]);
        let result = f.service.recommend(true).await.unwrap();
        assert_eq!(titles(&result.recommendations.ready), ["Boiled egg"]);
        assert_eq!(f.catalog.queries()[0].profile.diet, Diet::Vegetarian);
    }

    #[tokio::test]
    async fn max_missing_setting_is_honoured() {
        let f = fixture();
        use crate::ports::SettingsRepository;
        let mut s = f.settings.load().unwrap();
        s.max_missing = 1;
        f.settings.save(&s).unwrap();
        stock(&f, "rice", None);
        f.service
            .create_own(draft("Veg rice", &["rice", "carrot", "leek"]))
            .unwrap();
        let result = f.service.recommend(false).await.unwrap();
        assert!(result.recommendations.is_empty());
    }
}
