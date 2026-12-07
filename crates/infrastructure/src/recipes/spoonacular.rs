//! Spoonacular (https://spoonacular.com/food-api): needs the user's own key.
//!
//! `findByIngredients` returns the dishes closest to the pantry, then
//! `informationBulk` returns their full details in a single call. Dishes the
//! provider flags as not matching the user's diet are dropped here; the
//! domain still checks every ingredient afterwards.

use std::sync::Arc;

use async_trait::async_trait;
use larder_application::error::{AppError, AppResult};
use larder_application::ports::{CatalogQuery, RecipeCatalog};
use larder_domain::{
    Diet, DietProfile, Exclusion, Recipe, RecipeIngredient, RecipeSource, id_for_external,
};
use serde::Deserialize;

use crate::http::HttpGet;
use crate::recipes::encode;

const BASE: &str = "https://api.spoonacular.com/recipes";
const MAX_INGREDIENTS: usize = 12;
const MAX_RECIPES: usize = 15;

pub struct SpoonacularCatalog {
    http: Arc<dyn HttpGet>,
    key: String,
}

impl SpoonacularCatalog {
    pub fn new(http: Arc<dyn HttpGet>, key: &str) -> Self {
        Self {
            http,
            key: key.to_string(),
        }
    }

    fn find_url(&self, ingredients: &[String]) -> String {
        let list: Vec<&str> = ingredients
            .iter()
            .take(MAX_INGREDIENTS)
            .map(String::as_str)
            .collect();
        // ranking=2: fewest missing ingredients first.
        format!(
            "{BASE}/findByIngredients?ingredients={}&number={MAX_RECIPES}&ranking=2&ignorePantry=true&apiKey={}",
            encode(&list.join(",")),
            encode(&self.key)
        )
    }

    fn bulk_url(&self, ids: &[u64]) -> String {
        let ids: Vec<String> = ids.iter().map(u64::to_string).collect();
        format!(
            "{BASE}/informationBulk?ids={}&includeNutrition=false&apiKey={}",
            encode(&ids.join(",")),
            encode(&self.key)
        )
    }
}

#[derive(Deserialize)]
struct Found {
    id: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Info {
    id: u64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    source_url: Option<String>,
    #[serde(default)]
    instructions: Option<String>,
    #[serde(default)]
    extended_ingredients: Vec<Ingredient>,
    #[serde(default)]
    vegetarian: Option<bool>,
    #[serde(default)]
    vegan: Option<bool>,
    #[serde(default)]
    gluten_free: Option<bool>,
    #[serde(default)]
    dairy_free: Option<bool>,
}

#[derive(Deserialize)]
struct Ingredient {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    amount: Option<f64>,
    #[serde(default)]
    unit: Option<String>,
}

impl Info {
    /// False only when the provider explicitly says the dish does not fit.
    fn fits(&self, profile: &DietProfile) -> bool {
        let diet_ok = match profile.diet {
            Diet::Vegan => self.vegan != Some(false),
            Diet::Vegetarian => self.vegetarian != Some(false),
            // No flag for these: the domain's ingredient check decides.
            Diet::Pescatarian | Diet::Omnivore => true,
        };
        let gluten_ok =
            !profile.exclusions.contains(&Exclusion::Gluten) || self.gluten_free != Some(false);
        let lactose_ok =
            !profile.exclusions.contains(&Exclusion::Lactose) || self.dairy_free != Some(false);
        diet_ok && gluten_ok && lactose_ok
    }

    fn into_recipe(self) -> Option<Recipe> {
        let external_id = format!("spoonacular:{}", self.id);
        let ingredients: Vec<RecipeIngredient> = self
            .extended_ingredients
            .into_iter()
            .filter_map(|i| {
                let name = i.name.filter(|name| !name.trim().is_empty())?;
                let measure = match (i.amount, i.unit.as_deref().unwrap_or("").trim()) {
                    (Some(amount), unit) => format!("{} {unit}", trim_number(amount)),
                    (None, unit) => unit.to_string(),
                };
                Some(RecipeIngredient::new(&name, &measure))
            })
            .collect();
        let title = self.title.unwrap_or_default().trim().to_string();
        if ingredients.is_empty() || title.is_empty() {
            return None;
        }
        Some(Recipe {
            id: id_for_external(&external_id),
            title,
            source: RecipeSource::Online,
            ingredients,
            instructions: strip_html(self.instructions.as_deref().unwrap_or("")),
            image_url: self.image.filter(|s| !s.is_empty()),
            source_url: self.source_url.filter(|s| !s.is_empty()),
            external_id: Some(external_id),
        })
    }
}

/// 2.0 -> "2", 0.5 -> "0.5", 0.333333 -> "0.33".
fn trim_number(n: f64) -> String {
    let s = format!("{n:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Instructions arrive as HTML (`<ol><li>..</li></ol>`); keep the text, one
/// step per line, with `&amp;` and the like turned back into characters.
fn strip_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut tag = String::new();
    for c in html.chars() {
        match (in_tag, c) {
            (false, '<') => {
                in_tag = true;
                tag.clear();
            }
            (true, '>') => {
                in_tag = false;
                // The name only: `<li class="step">` is still a list item.
                let name = tag
                    .trim_matches('/')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim_end_matches('/')
                    .to_lowercase();
                if ["li", "p", "br", "ol", "ul", "div"].contains(&name.as_str()) {
                    out.push('\n');
                }
            }
            (true, c) => tag.push(c),
            (false, c) => out.push(c),
        }
    }
    // `&amp;` last, so "&amp;lt;" stays the text "&lt;".
    let out = [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&nbsp;", " "),
        ("&amp;", "&"),
    ]
    .iter()
    .fold(out, |text, (entity, character)| {
        text.replace(entity, character)
    });
    out.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse<T: for<'de> Deserialize<'de>>(body: &str) -> AppResult<T> {
    serde_json::from_str(body)
        .map_err(|e| AppError::Remote(format!("unexpected answer from Spoonacular: {e}")))
}

#[async_trait]
impl RecipeCatalog for SpoonacularCatalog {
    async fn search(&self, query: &CatalogQuery) -> AppResult<Vec<Recipe>> {
        let body = self.http.get(&self.find_url(&query.ingredients)).await?;
        let ids: Vec<u64> = parse::<Vec<Found>>(&body)?
            .into_iter()
            .map(|f| f.id)
            .collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let body = self.http.get(&self.bulk_url(&ids)).await?;
        // One recipe at a time: a single odd record must not lose the rest.
        Ok(parse::<Vec<serde_json::Value>>(&body)?
            .into_iter()
            .filter_map(|recipe| serde_json::from_value::<Info>(recipe).ok())
            .filter(|info| info.fits(&query.profile))
            .filter_map(Info::into_recipe)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::testing::FakeHttp;

    // Hand-written from the field names in Spoonacular's documentation; not
    // a recorded response, because recording one needs an API key.
    const FOUND: &str = r#"[{"id": 11, "title": "Veg curry", "missedIngredientCount": 1},
                            {"id": 12, "title": "Beef stew", "missedIngredientCount": 2}]"#;
    const BULK: &str = r#"[
      {"id": 11, "title": " Veg curry ", "image": "https://img/11.jpg",
       "sourceUrl": "https://example.org/curry",
       "instructions": "<ol><li>Chop the veg.</li><li>Simmer &amp; serve.</li></ol>",
       "vegetarian": true, "vegan": true, "glutenFree": true, "dairyFree": true,
       "extendedIngredients": [
         {"name": "chickpeas", "amount": 400.0, "unit": "g"},
         {"name": "coconut milk", "amount": 0.5, "unit": "cup"},
         {"name": "salt", "amount": 1.0, "unit": ""}]},
      {"id": 12, "title": "Beef stew", "instructions": null,
       "vegetarian": false, "vegan": false, "glutenFree": false, "dairyFree": true,
       "extendedIngredients": [{"name": "beef", "amount": 1.0, "unit": "kg"},
                               {"name": "flour"}]}
    ]"#;

    fn catalog(http: FakeHttp) -> SpoonacularCatalog {
        SpoonacularCatalog::new(Arc::new(http), "secret key")
    }

    fn query(profile: DietProfile) -> CatalogQuery {
        CatalogQuery {
            ingredients: vec!["chickpea".into(), "bell pepper".into()],
            profile,
        }
    }

    fn http_with_both(c: &SpoonacularCatalog) -> FakeHttp {
        FakeHttp::default()
            .with(
                &c.find_url(&query(DietProfile::new(Diet::Omnivore)).ingredients),
                FOUND,
            )
            .with(&c.bulk_url(&[11, 12]), BULK)
    }

    async fn search(profile: DietProfile) -> Vec<Recipe> {
        let urls = catalog(FakeHttp::default());
        catalog(http_with_both(&urls))
            .search(&query(profile))
            .await
            .unwrap()
    }

    #[test]
    fn urls_carry_encoded_ingredients_and_key() {
        let c = catalog(FakeHttp::default());
        let url = c.find_url(&["chickpea".into(), "bell pepper".into()]);
        assert!(url.contains("ingredients=chickpea%2Cbell%20pepper"));
        assert!(url.contains("ranking=2"));
        assert!(url.ends_with("apiKey=secret%20key"));
        assert!(c.bulk_url(&[1, 2]).contains("ids=1%2C2"));
    }

    #[tokio::test]
    async fn one_odd_record_does_not_lose_the_others() {
        let c = catalog(FakeHttp::default());
        let query = query(DietProfile::new(Diet::Omnivore));
        let bulk = r#"[
          {"id": 11, "title": null, "extendedIngredients": [{"name": "rice"}]},
          {"id": "not a number", "title": "Broken"},
          {"id": 13, "title": "Rice bowl",
           "extendedIngredients": [{"name": null}, {"name": "rice", "amount": 1.0, "unit": "cup"}]}
        ]"#;
        let http = FakeHttp::default()
            .with(&c.find_url(&query.ingredients), FOUND)
            .with(&c.bulk_url(&[11, 12]), bulk);
        let found = catalog(http).search(&query).await.unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "Rice bowl");
        assert_eq!(
            found[0].ingredients,
            [RecipeIngredient::new("rice", "1 cup")]
        );
    }

    #[tokio::test]
    async fn maps_details_to_online_recipes() {
        let found = search(DietProfile::new(Diet::Omnivore)).await;
        assert_eq!(found.len(), 2);
        let curry = &found[0];
        assert_eq!(curry.title, "Veg curry");
        assert_eq!(curry.source, RecipeSource::Online);
        assert_eq!(curry.external_id.as_deref(), Some("spoonacular:11"));
        assert_eq!(
            curry.ingredients[0],
            RecipeIngredient::new("chickpeas", "400 g")
        );
        assert_eq!(
            curry.ingredients[1],
            RecipeIngredient::new("coconut milk", "0.5 cup")
        );
        assert_eq!(curry.ingredients[2], RecipeIngredient::new("salt", "1"));
        assert_eq!(curry.instructions, "Chop the veg.\nSimmer & serve.");
        assert_eq!(
            curry.source_url.as_deref(),
            Some("https://example.org/curry")
        );
        let stew = &found[1];
        assert_eq!(stew.instructions, "");
        assert_eq!(stew.ingredients[1], RecipeIngredient::new("flour", ""));
    }

    #[tokio::test]
    async fn provider_diet_flags_filter_results() {
        let vegan = search(DietProfile::new(Diet::Vegan)).await;
        assert_eq!(vegan.len(), 1);
        assert_eq!(vegan[0].title, "Veg curry");
        let no_gluten = search(DietProfile::with_exclusions(
            Diet::Omnivore,
            [Exclusion::Gluten],
        ))
        .await;
        assert_eq!(no_gluten.len(), 1);
        let no_lactose = search(DietProfile::with_exclusions(
            Diet::Omnivore,
            [Exclusion::Lactose],
        ))
        .await;
        assert_eq!(no_lactose.len(), 2);
    }

    #[tokio::test]
    async fn no_match_skips_the_details_call() {
        let c = catalog(FakeHttp::default());
        let q = query(DietProfile::new(Diet::Omnivore));
        let http = Arc::new(FakeHttp::default().with(&c.find_url(&q.ingredients), "[]"));
        let c = SpoonacularCatalog::new(http.clone(), "secret key");
        assert!(c.search(&q).await.unwrap().is_empty());
        assert_eq!(http.requested().len(), 1);
    }

    #[tokio::test]
    async fn rejected_key_is_reported_as_unauthorised() {
        let c = catalog(FakeHttp::default());
        let q = query(DietProfile::new(Diet::Omnivore));
        let http = FakeHttp::default().failing(
            &c.find_url(&q.ingredients),
            AppError::Unauthorized("bad key".into()),
        );
        let err = catalog(http).search(&q).await.unwrap_err();
        assert!(matches!(err, AppError::Unauthorized(_)));
    }

    #[test]
    fn numbers_and_html_are_tidied() {
        assert_eq!(trim_number(2.0), "2");
        assert_eq!(trim_number(0.5), "0.5");
        assert_eq!(trim_number(1.0 / 3.0), "0.33");
        assert_eq!(strip_html("Plain text."), "Plain text.");
        assert_eq!(
            strip_html(
                r#"<ol><li class="step">Whisk</li><li class="step">Bake at 180&nbsp;C</li></ol>"#
            ),
            "Whisk\nBake at 180 C"
        );
        assert_eq!(
            strip_html("Salt &amp; pepper, &lt;1 tsp, it&#39;s &quot;done&quot;"),
            "Salt & pepper, <1 tsp, it's \"done\""
        );
        assert_eq!(
            strip_html("<p>One</p><p>Two<br/>Three</p>"),
            "One\nTwo\nThree"
        );
    }
}
