//! TheMealDB (https://www.themealdb.com/api.php): free, no account needed.
//!
//! The free API can only filter by one ingredient at a time and returns
//! summaries, so a search is: one `filter` call per pantry ingredient, keep
//! the meals that came up most often, then one `lookup` call per meal for the
//! full recipe. It has no diet filter; the domain checks diets itself.
//!
//! `filter` only answers to TheMealDB's own ingredient names ("Prawns",
//! "Spring Onions", "Chicken Stock"), not to the app's ("prawn", "spring
//! onion", "meat stock"). Its ingredient list is therefore fetched first and
//! each pantry ingredient is translated through the shared catalogue.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use futures::future::join_all;
use larder_application::error::{AppError, AppResult};
use larder_application::ports::{CatalogQuery, RecipeCatalog};
use larder_domain::catalogue::normalise;
use larder_domain::{
    IngredientCatalogue, IngredientKey, Recipe, RecipeIngredient, RecipeSource, id_for_external,
};
use serde::Deserialize;

use crate::http::HttpGet;
use crate::recipes::encode;

/// "1" is the public test key documented by TheMealDB for non-commercial use.
const BASE: &str = "https://www.themealdb.com/api/json/v1/1";
/// Pantry ingredients searched (the most urgent ones).
const MAX_INGREDIENTS: usize = 6;
/// Full recipes fetched per search.
const MAX_RECIPES: usize = 15;
/// TheMealDB names searched for one pantry ingredient: "meat stock" is both
/// its "Chicken Stock" and its "Beef Stock".
const MAX_NAMES_PER_INGREDIENT: usize = 2;

pub struct MealDbCatalog {
    http: Arc<dyn HttpGet>,
    catalogue: Arc<IngredientCatalogue>,
}

impl MealDbCatalog {
    pub fn new(http: Arc<dyn HttpGet>, catalogue: Arc<IngredientCatalogue>) -> Self {
        Self { http, catalogue }
    }

    /// TheMealDB's names for each of the app's ingredient keys, best first.
    /// Empty when its ingredient list cannot be had: the search then goes
    /// on with the app's own names, which TheMealDB knows in part.
    async fn provider_names(&self) -> HashMap<IngredientKey, Vec<String>> {
        let listed = match self.http.get(&ingredient_list_url()).await {
            Ok(body) => parse::<ListedIngredient>(&body).unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        let mut names: HashMap<IngredientKey, Vec<String>> = HashMap::new();
        for ingredient in listed {
            let key = self.catalogue.key(&ingredient.name);
            names.entry(key).or_default().push(ingredient.name);
        }
        for (key, candidates) in &mut names {
            // The name that is the ingredient itself before its varieties.
            candidates.sort_by_key(|name| normalise(name) != key.as_str());
            candidates.truncate(MAX_NAMES_PER_INGREDIENT);
        }
        names
    }
}

#[derive(Deserialize)]
struct ListedIngredient {
    #[serde(rename = "strIngredient")]
    name: String,
}

pub(crate) fn ingredient_list_url() -> String {
    format!("{BASE}/list.php?i=list")
}

#[derive(Deserialize)]
struct Envelope<T> {
    /// `null` when nothing matches.
    meals: Option<Vec<T>>,
}

#[derive(Deserialize)]
struct Summary {
    #[serde(rename = "idMeal")]
    id: String,
}

pub(crate) fn filter_url(ingredient: &str) -> String {
    format!(
        "{BASE}/filter.php?i={}",
        encode(&ingredient.replace(' ', "_"))
    )
}

pub(crate) fn lookup_url(id: &str) -> String {
    format!("{BASE}/lookup.php?i={}", encode(id))
}

fn text(meal: &serde_json::Value, field: &str) -> Option<String> {
    meal.get(field)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Maps one `lookup` meal object. `None` if it lacks an id, a title or any
/// ingredient.
fn to_recipe(meal: &serde_json::Value) -> Option<Recipe> {
    let external_id = format!("themealdb:{}", text(meal, "idMeal")?);
    // Ingredients come as strIngredient1..20 / strMeasure1..20.
    let ingredients: Vec<RecipeIngredient> = (1..=20)
        .filter_map(|n| {
            let name = text(meal, &format!("strIngredient{n}"))?;
            let measure = text(meal, &format!("strMeasure{n}")).unwrap_or_default();
            Some(RecipeIngredient::new(&name, &measure))
        })
        .collect();
    if ingredients.is_empty() {
        return None;
    }
    Some(Recipe {
        id: id_for_external(&external_id),
        title: text(meal, "strMeal")?,
        source: RecipeSource::Online,
        ingredients,
        instructions: text(meal, "strInstructions")
            .unwrap_or_default()
            .replace("\r\n", "\n"),
        image_url: text(meal, "strMealThumb"),
        source_url: text(meal, "strSource").or_else(|| text(meal, "strYoutube")),
        external_id: Some(external_id),
    })
}

fn parse<T: for<'de> Deserialize<'de>>(body: &str) -> AppResult<Vec<T>> {
    serde_json::from_str::<Envelope<T>>(body)
        .map(|e| e.meals.unwrap_or_default())
        .map_err(|e| AppError::Remote(format!("unexpected answer from TheMealDB: {e}")))
}

#[async_trait]
impl RecipeCatalog for MealDbCatalog {
    async fn search(&self, query: &CatalogQuery) -> AppResult<Vec<Recipe>> {
        let provider_names = self.provider_names().await;
        let names: Vec<String> = query
            .ingredients
            .iter()
            .take(MAX_INGREDIENTS)
            .flat_map(
                |ingredient| match provider_names.get(&self.catalogue.key(ingredient)) {
                    Some(names) => names.clone(),
                    None => vec![ingredient.clone()],
                },
            )
            .collect();
        let filters = join_all(
            names
                .iter()
                .map(|name| async move { self.http.get(&filter_url(name)).await }),
        )
        .await;

        // The search fails only if every request failed; an ingredient the
        // provider does not know, or one flaky call, should not hide the rest.
        let mut first_error = None;
        let mut any_ok = false;
        // meal id -> (how many pantry ingredients it uses, order first seen)
        let mut hits: HashMap<String, (usize, usize)> = HashMap::new();
        for result in filters {
            match result.and_then(|body| parse::<Summary>(&body)) {
                Ok(meals) => {
                    any_ok = true;
                    for meal in meals {
                        let next = hits.len();
                        hits.entry(meal.id).or_insert((0, next)).0 += 1;
                    }
                }
                Err(e) => first_error = first_error.or(Some(e)),
            }
        }
        if !any_ok {
            return match first_error {
                Some(e) => Err(e),
                None => Ok(Vec::new()),
            };
        }

        let mut ranked: Vec<(String, (usize, usize))> = hits.into_iter().collect();
        ranked.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.1.1.cmp(&b.1.1)));
        ranked.truncate(MAX_RECIPES);

        let details = join_all(
            ranked
                .iter()
                .map(|(id, _)| async move { self.http.get(&lookup_url(id)).await }),
        )
        .await;
        Ok(details
            .into_iter()
            .filter_map(|r| r.ok())
            .filter_map(|body| parse::<serde_json::Value>(&body).ok())
            .flatten()
            .filter_map(|meal| to_recipe(&meal))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::testing::FakeHttp;
    use larder_domain::{Diet, DietProfile};

    const LOOKUP: &str = include_str!("../../tests/fixtures/mealdb_lookup_52772.json");
    const FILTER_EGG: &str = include_str!("../../tests/fixtures/mealdb_filter_egg.json");
    const FILTER_NONE: &str = include_str!("../../tests/fixtures/mealdb_filter_none.json");

    fn catalogue() -> Arc<IngredientCatalogue> {
        Arc::new(IngredientCatalogue::bundled())
    }

    fn query(ingredients: &[&str]) -> CatalogQuery {
        CatalogQuery {
            ingredients: ingredients.iter().map(|s| s.to_string()).collect(),
            profile: DietProfile::new(Diet::Omnivore),
        }
    }

    fn filter_body(ids: &[&str]) -> String {
        let meals: Vec<_> = ids
            .iter()
            .map(|id| serde_json::json!({"idMeal": id, "strMeal": id, "strMealThumb": ""}))
            .collect();
        serde_json::json!({ "meals": meals }).to_string()
    }

    fn lookup_body(id: &str, title: &str) -> String {
        serde_json::json!({"meals": [{
            "idMeal": id, "strMeal": title, "strIngredient1": "egg", "strMeasure1": "2"
        }]})
        .to_string()
    }

    #[test]
    fn maps_a_recorded_lookup_response() {
        let meals = parse::<serde_json::Value>(LOOKUP).unwrap();
        let recipe = to_recipe(&meals[0]).unwrap();
        assert_eq!(recipe.title, "Teriyaki Chicken Casserole");
        assert_eq!(recipe.source, RecipeSource::Online);
        assert_eq!(recipe.external_id.as_deref(), Some("themealdb:52772"));
        assert_eq!(recipe.id, id_for_external("themealdb:52772"));
        assert_eq!(recipe.ingredients.len(), 9);
        assert_eq!(
            recipe.ingredients[0],
            RecipeIngredient::new("soy sauce", "3/4 cup")
        );
        assert_eq!(
            recipe.ingredients[8],
            RecipeIngredient::new("brown rice", "3 cups")
        );
        assert!(recipe.instructions.starts_with("Preheat oven"));
        assert!(!recipe.instructions.contains('\r'));
        assert!(recipe.image_url.unwrap().ends_with(".jpg"));
        // strSource is null in this record, so the video link is used.
        assert!(recipe.source_url.unwrap().contains("youtube"));
    }

    #[test]
    fn parses_recorded_filter_responses() {
        assert_eq!(parse::<Summary>(FILTER_EGG).unwrap().len(), 4);
        assert!(parse::<Summary>(FILTER_NONE).unwrap().is_empty());
    }

    #[test]
    fn meal_without_ingredients_or_title_is_skipped() {
        assert!(to_recipe(&serde_json::json!({"idMeal": "1", "strMeal": "Empty"})).is_none());
        assert!(to_recipe(&serde_json::json!({"idMeal": "1", "strIngredient1": "egg"})).is_none());
    }

    #[test]
    fn urls_are_encoded() {
        assert!(filter_url("bell pepper").ends_with("filter.php?i=bell_pepper"));
        assert!(filter_url("crème").ends_with("filter.php?i=cr%C3%A8me"));
    }

    #[tokio::test]
    async fn meals_matching_more_ingredients_come_first() {
        let http = FakeHttp::default()
            .with(&filter_url("egg"), &filter_body(&["1", "2"]))
            .with(&filter_url("rice"), &filter_body(&["2", "3"]))
            .with(&lookup_url("1"), &lookup_body("1", "One"))
            .with(&lookup_url("2"), &lookup_body("2", "Two"))
            .with(&lookup_url("3"), &lookup_body("3", "Three"));
        let catalog = MealDbCatalog::new(Arc::new(http), catalogue());
        let found = catalog.search(&query(&["egg", "rice"])).await.unwrap();
        let titles: Vec<_> = found.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, ["Two", "One", "Three"]);
        assert!(found.iter().all(|r| r.source == RecipeSource::Online));
    }

    #[tokio::test]
    async fn unknown_ingredient_yields_no_results_not_an_error() {
        let http = FakeHttp::default().with(&filter_url("zzz"), FILTER_NONE);
        let catalog = MealDbCatalog::new(Arc::new(http), catalogue());
        assert!(catalog.search(&query(&["zzz"])).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn one_failed_ingredient_does_not_hide_the_others() {
        let http = FakeHttp::default()
            .with(&filter_url("egg"), &filter_body(&["1"]))
            .with(&lookup_url("1"), &lookup_body("1", "One"));
        let catalog = MealDbCatalog::new(Arc::new(http), catalogue());
        let found = catalog.search(&query(&["egg", "rice"])).await.unwrap();
        assert_eq!(found.len(), 1);
    }

    #[tokio::test]
    async fn search_fails_when_every_request_fails() {
        let catalog = MealDbCatalog::new(Arc::new(FakeHttp::default()), catalogue());
        let err = catalog.search(&query(&["egg", "rice"])).await.unwrap_err();
        assert!(matches!(err, AppError::Network(_)));
    }

    #[tokio::test]
    async fn failed_lookup_is_skipped() {
        let http = FakeHttp::default()
            .with(&filter_url("egg"), &filter_body(&["1", "2"]))
            .with(&lookup_url("2"), &lookup_body("2", "Two"));
        let catalog = MealDbCatalog::new(Arc::new(http), catalogue());
        let found = catalog.search(&query(&["egg"])).await.unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "Two");
    }

    #[tokio::test]
    async fn only_the_most_urgent_ingredients_are_searched() {
        let http = Arc::new(FakeHttp::default());
        let catalog = MealDbCatalog::new(http.clone(), catalogue());
        let many: Vec<String> = (0..20).map(|i| format!("i{i}")).collect();
        let names: Vec<&str> = many.iter().map(String::as_str).collect();
        let _ = catalog.search(&query(&names)).await;
        let filters = http
            .requested()
            .iter()
            .filter(|url| url.contains("filter.php"))
            .count();
        assert_eq!(filters, MAX_INGREDIENTS);
    }

    fn ingredient_list(names: &[&str]) -> String {
        let meals: Vec<_> = names
            .iter()
            .map(|name| serde_json::json!({"idIngredient": "1", "strIngredient": name}))
            .collect();
        serde_json::json!({ "meals": meals }).to_string()
    }

    #[tokio::test]
    async fn ingredients_are_searched_under_the_names_themealdb_uses() {
        let http = Arc::new(
            FakeHttp::default()
                .with(
                    &ingredient_list_url(),
                    &ingredient_list(&[
                        "Beef Stock",
                        "Prawns",
                        "King Prawns",
                        "Tiger Prawns",
                        "Spring Onions",
                        "Chicken Stock",
                    ]),
                )
                .with(&filter_url("Prawns"), &filter_body(&["1"]))
                .with(&lookup_url("1"), &lookup_body("1", "One")),
        );
        let catalog = MealDbCatalog::new(http.clone(), catalogue());
        let found = catalog
            .search(&query(&[
                "prawn",
                "spring onion",
                "meat stock",
                "dragon fruit",
            ]))
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        let searched: Vec<String> = http
            .requested()
            .into_iter()
            .filter(|url| url.contains("filter.php"))
            .collect();
        assert_eq!(
            searched,
            [
                // The ingredient itself first, then one variety.
                filter_url("Prawns"),
                filter_url("King Prawns"),
                filter_url("Spring Onions"),
                filter_url("Beef Stock"),
                filter_url("Chicken Stock"),
                // Unknown to TheMealDB: asked as the app names it.
                filter_url("dragon fruit"),
            ]
        );
    }

    /// Talks to the real API. Run with `cargo test -- --ignored`.
    #[tokio::test]
    #[ignore = "needs internet"]
    async fn live_search_returns_recipes() {
        let catalog = MealDbCatalog::new(
            Arc::new(crate::http::ReqwestHttp::new().unwrap()),
            catalogue(),
        );
        // Names TheMealDB does not know as the app writes them.
        let found = catalog
            .search(&query(&["courgette", "prawn", "spring onion"]))
            .await
            .unwrap();
        assert!(!found.is_empty());
        assert!(found.iter().all(|r| !r.ingredients.is_empty()));
    }

    #[tokio::test]
    async fn malformed_answer_is_reported() {
        let http = FakeHttp::default().with(&filter_url("egg"), "<html>down</html>");
        let catalog = MealDbCatalog::new(Arc::new(http), catalogue());
        let err = catalog.search(&query(&["egg"])).await.unwrap_err();
        assert!(matches!(err, AppError::Remote(_)));
    }
}
