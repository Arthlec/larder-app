//! Bundled ingredient catalogue and name normalisation.
//!
//! Recipes (online or hand-written) and pantry items name ingredients in free
//! text: "2 large Tomatoes", "tomato", "Cherry tomatoes". The catalogue maps
//! those to one canonical key so they can be compared, and knows each
//! ingredient's category and allergens so diets can be checked.

use std::collections::HashMap;

use crate::diet::{DietCheck, DietProfile, Exclusion};
use crate::food::FoodCategory;

/// Canonical, comparable name of an ingredient.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct IngredientKey(pub String);

impl IngredientKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IngredientInfo {
    pub name: &'static str,
    pub category: FoodCategory,
    pub contains: &'static [Exclusion],
}

impl IngredientInfo {
    pub fn check(&self, profile: &DietProfile) -> DietCheck {
        let excluded = self.contains.iter().any(|e| profile.exclusions.contains(e))
            || implied_exclusion(self.category).is_some_and(|e| profile.exclusions.contains(&e));
        if excluded || !profile.diet.allows_category(self.category) {
            DietCheck::Incompatible
        } else {
            DietCheck::Compatible
        }
    }
}

/// Allergen implied by the category itself, so it need not be repeated on
/// every catalogue row.
fn implied_exclusion(category: FoodCategory) -> Option<Exclusion> {
    match category {
        FoodCategory::Dairy => Some(Exclusion::Lactose),
        FoodCategory::Egg => Some(Exclusion::Eggs),
        FoodCategory::Shellfish => Some(Exclusion::Shellfish),
        _ => None,
    }
}

/// Words that describe preparation or size, not the ingredient itself.
const DESCRIPTORS: &[&str] = &[
    "fresh",
    "freshly",
    "chopped",
    "diced",
    "sliced",
    "minced",
    "grated",
    "shredded",
    "crushed",
    "ground",
    "large",
    "small",
    "medium",
    "big",
    "ripe",
    "raw",
    "cooked",
    "boneless",
    "skinless",
    "peeled",
    "finely",
    "roughly",
    "thinly",
    "organic",
    "whole",
    "dried",
    "frozen",
    "of",
    "a",
    "an",
    "the",
    "to",
    "taste",
    "for",
    "serving",
    "garnish",
    "extra",
    "virgin",
    "unsalted",
    "salted",
    "plain",
    "free",
    "range",
    "optional",
    "and",
    "or",
    "cold",
    "hot",
    "warm",
    "soft",
    "softened",
    "melted",
    "beaten",
    "halved",
    "quartered",
    "cubed",
    "trimmed",
    "rinsed",
    "drained",
    "leaf",
    "leave",
    "sprig",
    "bunch",
    "piece",
    "handful",
    "pinch",
    "clove",
    "stick",
    "fillet",
    "boiling",
];

fn singular(word: &str) -> String {
    let w = word;
    if w.len() <= 3 {
        return w.to_string();
    }
    if let Some(stem) = w.strip_suffix("ies") {
        return format!("{stem}y");
    }
    if let Some(stem) = w.strip_suffix("oes") {
        return format!("{stem}o");
    }
    for suffix in ["shes", "ches", "xes", "sses"] {
        if w.ends_with(suffix) {
            return w[..w.len() - 2].to_string();
        }
    }
    if w.ends_with('s') && !w.ends_with("ss") && !w.ends_with("us") && !w.ends_with("is") {
        return w[..w.len() - 1].to_string();
    }
    w.to_string()
}

/// Lowercases, strips punctuation, digits and descriptor words, and
/// singularises: `"2 large Tomatoes, chopped"` becomes `["tomato"]`.
fn tokens(raw: &str) -> Vec<String> {
    raw.to_lowercase()
        .split(|c: char| !c.is_alphabetic())
        .filter(|t| !t.is_empty())
        .map(singular)
        .filter(|t| !DESCRIPTORS.contains(&t.as_str()))
        .collect()
}

pub fn normalise(raw: &str) -> String {
    tokens(raw).join(" ")
}

pub struct IngredientCatalogue {
    entries: Vec<IngredientInfo>,
    /// normalised name or alias -> index in `entries`
    index: HashMap<String, usize>,
}

impl IngredientCatalogue {
    /// The catalogue shipped with the app.
    pub fn bundled() -> Self {
        let mut entries = Vec::with_capacity(DATA.len());
        let mut index = HashMap::new();
        for (i, (name, aliases, category, contains)) in DATA.iter().enumerate() {
            entries.push(IngredientInfo {
                name,
                category: *category,
                contains,
            });
            index.insert(normalise(name), i);
            for alias in *aliases {
                index.insert(normalise(alias), i);
            }
        }
        Self { entries, index }
    }

    /// Finds the catalogue entry for a free-text ingredient name.
    ///
    /// Tries the whole phrase first, then shorter word groups, longest first
    /// and rightmost first ("smoked streaky bacon" -> "bacon"), so a specific
    /// entry such as "coconut milk" wins over the generic "milk".
    pub fn resolve(&self, raw: &str) -> Option<&IngredientInfo> {
        let toks = tokens(raw);
        for len in (1..=toks.len()).rev() {
            for start in (0..=toks.len() - len).rev() {
                let phrase = toks[start..start + len].join(" ");
                if let Some(&i) = self.index.get(&phrase) {
                    return Some(&self.entries[i]);
                }
            }
        }
        None
    }

    /// Comparable key: the canonical name when known, else the normalised text.
    pub fn key(&self, raw: &str) -> IngredientKey {
        match self.resolve(raw) {
            Some(info) => IngredientKey(info.name.to_string()),
            None => IngredientKey(normalise(raw)),
        }
    }

    pub fn category(&self, raw: &str) -> Option<FoodCategory> {
        self.resolve(raw).map(|i| i.category)
    }

    pub fn check(&self, raw: &str, profile: &DietProfile) -> DietCheck {
        match self.resolve(raw) {
            Some(info) => info.check(profile),
            None => DietCheck::Unverified,
        }
    }

    /// Canonical names, for autocomplete.
    pub fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.entries.iter().map(|e| e.name)
    }
}

use Exclusion::{Eggs as E, Gluten as G, Lactose as L, Nuts as N};
use FoodCategory::*;

type Row = (
    &'static str,
    &'static [&'static str],
    FoodCategory,
    &'static [Exclusion],
);

#[rustfmt::skip]
const DATA: &[Row] = &[
    // Vegetables
    ("tomato", &["cherry tomato", "plum tomato", "vine tomato"], Vegetable, &[]),
    ("canned tomato", &["tinned tomato", "tomato passata", "passata", "tomato sauce", "tomato puree", "tomato paste"], Vegetable, &[]),
    ("onion", &["red onion", "white onion", "yellow onion", "brown onion"], Vegetable, &[]),
    ("spring onion", &["scallion", "green onion"], Vegetable, &[]),
    ("shallot", &[], Vegetable, &[]),
    ("garlic", &["garlic clove"], Vegetable, &[]),
    ("carrot", &[], Vegetable, &[]),
    ("potato", &["new potato", "baby potato", "floury potato"], Vegetable, &[]),
    ("sweet potato", &[], Vegetable, &[]),
    ("bell pepper", &["red pepper", "green pepper", "yellow pepper", "capsicum", "pepper bell"], Vegetable, &[]),
    ("chilli", &["chili", "chile", "red chilli", "green chilli", "jalapeno", "chilli pepper"], Vegetable, &[]),
    ("courgette", &["zucchini"], Vegetable, &[]),
    ("aubergine", &["eggplant"], Vegetable, &[]),
    ("cucumber", &[], Vegetable, &[]),
    ("lettuce", &["salad", "romaine", "iceberg", "mixed leaves"], Vegetable, &[]),
    ("spinach", &["baby spinach"], Vegetable, &[]),
    ("kale", &[], Vegetable, &[]),
    ("cabbage", &["red cabbage", "white cabbage", "savoy cabbage"], Vegetable, &[]),
    ("broccoli", &[], Vegetable, &[]),
    ("cauliflower", &[], Vegetable, &[]),
    ("leek", &[], Vegetable, &[]),
    ("celery", &[], Vegetable, &[]),
    ("mushroom", &["button mushroom", "chestnut mushroom", "portobello"], Vegetable, &[]),
    ("pea", &["green pea", "garden pea"], Vegetable, &[]),
    ("green bean", &["french bean", "string bean"], Vegetable, &[]),
    ("sweetcorn", &["corn", "corn kernel"], Vegetable, &[]),
    ("pumpkin", &["squash", "butternut squash", "butternut"], Vegetable, &[]),
    ("beetroot", &["beet"], Vegetable, &[]),
    ("asparagus", &[], Vegetable, &[]),
    ("avocado", &[], Vegetable, &[]),
    ("ginger", &["ginger root"], Vegetable, &[]),
    ("radish", &[], Vegetable, &[]),
    ("turnip", &[], Vegetable, &[]),
    ("parsnip", &[], Vegetable, &[]),
    ("fennel", &[], Vegetable, &[]),
    ("olive", &["black olive", "green olive"], Vegetable, &[]),
    // Herbs (kept with vegetables: they are fresh produce in the fridge)
    ("parsley", &[], Vegetable, &[]),
    ("basil", &[], Vegetable, &[]),
    ("coriander", &["cilantro"], Vegetable, &[]),
    ("mint", &[], Vegetable, &[]),
    ("thyme", &[], Vegetable, &[]),
    ("rosemary", &[], Vegetable, &[]),
    ("dill", &[], Vegetable, &[]),
    ("chive", &[], Vegetable, &[]),
    // Fruit
    ("apple", &[], Fruit, &[]),
    ("banana", &[], Fruit, &[]),
    ("lemon", &["lemon juice", "lemon zest"], Fruit, &[]),
    ("lime", &["lime juice"], Fruit, &[]),
    ("orange", &["orange juice", "orange zest"], Fruit, &[]),
    ("strawberry", &[], Fruit, &[]),
    ("blueberry", &[], Fruit, &[]),
    ("raspberry", &[], Fruit, &[]),
    ("grape", &[], Fruit, &[]),
    ("pear", &[], Fruit, &[]),
    ("peach", &[], Fruit, &[]),
    ("mango", &[], Fruit, &[]),
    ("pineapple", &[], Fruit, &[]),
    ("raisin", &["sultana", "currant"], Fruit, &[]),
    ("date", &[], Fruit, &[]),
    // Meat
    ("chicken", &["chicken breast", "chicken thigh", "chicken leg", "chicken wing", "chicken drumstick"], Meat, &[]),
    ("beef", &["minced beef", "beef mince", "steak", "beef steak", "brisket", "sirloin"], Meat, &[]),
    ("pork", &["pork chop", "pork loin", "pork belly", "pork mince"], Meat, &[]),
    ("lamb", &["lamb chop", "lamb mince", "lamb shoulder", "lamb leg"], Meat, &[]),
    ("bacon", &["lardon", "pancetta", "streaky bacon"], Meat, &[]),
    ("ham", &["prosciutto", "parma ham"], Meat, &[]),
    ("sausage", &["chorizo", "salami", "pepperoni"], Meat, &[]),
    ("turkey", &["turkey breast", "turkey mince"], Meat, &[]),
    ("duck", &["duck breast", "duck leg"], Meat, &[]),
    ("veal", &[], Meat, &[]),
    ("meat stock", &["chicken stock", "beef stock", "chicken broth", "beef broth", "chicken stock cube", "beef stock cube", "bone broth"], Meat, &[]),
    ("gelatine", &["gelatin"], Meat, &[]),
    ("lard", &["suet", "dripping"], Meat, &[]),
    // Fish & shellfish
    ("salmon", &["smoked salmon"], Fish, &[]),
    ("tuna", &["canned tuna", "tinned tuna"], Fish, &[]),
    ("cod", &[], Fish, &[]),
    ("white fish", &["haddock", "pollock", "hake", "sea bass", "tilapia", "fish"], Fish, &[]),
    ("mackerel", &[], Fish, &[]),
    ("sardine", &[], Fish, &[]),
    ("anchovy", &[], Fish, &[]),
    ("trout", &[], Fish, &[]),
    ("fish sauce", &["worcestershire sauce", "fish stock"], Fish, &[]),
    ("prawn", &["shrimp", "king prawn", "tiger prawn"], Shellfish, &[]),
    ("mussel", &[], Shellfish, &[]),
    ("clam", &[], Shellfish, &[]),
    ("crab", &[], Shellfish, &[]),
    ("squid", &["calamari"], Shellfish, &[]),
    ("scallop", &[], Shellfish, &[]),
    ("oyster sauce", &["oyster"], Shellfish, &[]),
    // Dairy & eggs
    ("milk", &["whole milk", "semi skimmed milk", "skimmed milk"], Dairy, &[]),
    ("butter", &[], Dairy, &[]),
    ("cream", &["double cream", "single cream", "heavy cream", "whipping cream", "sour cream", "creme fraiche"], Dairy, &[]),
    ("yogurt", &["yoghurt", "greek yogurt", "greek yoghurt", "natural yogurt"], Dairy, &[]),
    ("cheese", &["cheddar", "gruyere", "emmental", "gouda", "goat cheese", "cheddar cheese", "blue cheese", "brie", "camembert", "comte"], Dairy, &[]),
    ("parmesan", &["parmigiano", "parmigiano reggiano", "pecorino", "parmesan cheese"], Dairy, &[]),
    ("mozzarella", &["burrata"], Dairy, &[]),
    ("feta", &["feta cheese", "halloumi"], Dairy, &[]),
    ("cream cheese", &["mascarpone", "ricotta"], Dairy, &[]),
    ("egg", &["egg yolk", "egg white", "free range egg"], Egg, &[]),
    ("mayonnaise", &["mayo"], Condiment, &[E]),
    // Plant milks: listed so "coconut milk" is not mistaken for dairy.
    ("coconut milk", &["coconut cream"], Beverage, &[]),
    ("plant milk", &["soy milk", "oat milk", "almond milk", "rice milk", "soya milk"], Beverage, &[]),
    // Grains, pasta, bakery
    ("rice", &["basmati rice", "long grain rice", "jasmine rice", "white rice", "brown rice", "risotto rice", "arborio rice"], Grain, &[]),
    ("pasta", &["spaghetti", "penne", "fusilli", "macaroni", "tagliatelle", "linguine", "lasagne sheet", "lasagne", "farfalle", "rigatoni"], Grain, &[G]),
    ("noodle", &["egg noodle", "ramen noodle", "udon"], Grain, &[G]),
    ("rice noodle", &["vermicelli"], Grain, &[]),
    ("flour", &["plain flour", "all purpose flour", "self raising flour", "wheat flour", "bread flour"], Grain, &[G]),
    ("cornflour", &["cornstarch", "corn starch"], Grain, &[]),
    ("oat", &["rolled oat", "porridge oat", "oatmeal"], Grain, &[]),
    ("couscous", &["bulgur", "bulgur wheat", "semolina"], Grain, &[G]),
    ("quinoa", &[], Grain, &[]),
    ("barley", &["pearl barley"], Grain, &[G]),
    ("polenta", &["cornmeal"], Grain, &[]),
    ("bread", &["baguette", "sourdough", "toast", "bun", "burger bun", "pitta", "pita", "ciabatta", "bread roll"], Bakery, &[G]),
    ("breadcrumb", &["panko"], Bakery, &[G]),
    ("tortilla", &["wrap", "flour tortilla"], Bakery, &[G]),
    ("pastry", &["puff pastry", "shortcrust pastry", "filo pastry", "pizza dough"], Bakery, &[G]),
    // Legumes
    ("lentil", &["red lentil", "green lentil", "puy lentil"], Legume, &[]),
    ("chickpea", &["garbanzo", "garbanzo bean"], Legume, &[]),
    ("bean", &["kidney bean", "black bean", "white bean", "cannellini bean", "butter bean", "haricot bean", "borlotti bean", "baked bean"], Legume, &[]),
    ("tofu", &["tempeh"], Legume, &[]),
    // Nuts & seeds
    ("almond", &["flaked almond", "almond flour"], Nut, &[N]),
    ("walnut", &[], Nut, &[N]),
    ("cashew", &["cashew nut"], Nut, &[N]),
    ("peanut", &["peanut butter"], Nut, &[N]),
    ("hazelnut", &[], Nut, &[N]),
    ("pine nut", &[], Nut, &[N]),
    ("pistachio", &[], Nut, &[N]),
    ("pecan", &[], Nut, &[N]),
    ("sesame seed", &["sesame", "tahini"], Nut, &[]),
    ("sunflower seed", &["pumpkin seed", "chia seed", "flaxseed", "linseed"], Nut, &[]),
    ("coconut", &["desiccated coconut"], Nut, &[]),
    // Condiments, spices, oils
    ("salt", &["sea salt", "table salt"], Condiment, &[]),
    ("pepper", &["black pepper", "white pepper", "peppercorn"], Condiment, &[]),
    ("olive oil", &[], Condiment, &[]),
    ("oil", &["vegetable oil", "sunflower oil", "rapeseed oil", "canola oil", "sesame oil", "coconut oil", "cooking oil"], Condiment, &[]),
    ("vinegar", &["white wine vinegar", "red wine vinegar", "balsamic vinegar", "cider vinegar", "rice vinegar"], Condiment, &[]),
    ("sugar", &["caster sugar", "brown sugar", "icing sugar", "granulated sugar", "demerara sugar"], Condiment, &[]),
    ("honey", &[], Sweet, &[]),
    ("maple syrup", &["golden syrup", "agave syrup"], Sweet, &[]),
    ("soy sauce", &["soya sauce"], Condiment, &[G]),
    ("mustard", &["dijon mustard", "wholegrain mustard", "mustard powder"], Condiment, &[]),
    ("ketchup", &["tomato ketchup"], Condiment, &[]),
    ("vegetable stock", &["vegetable broth", "vegetable stock cube", "stock", "stock cube", "bouillon"], Condiment, &[]),
    ("cumin", &["cumin seed"], Condiment, &[]),
    ("paprika", &["smoked paprika"], Condiment, &[]),
    ("turmeric", &[], Condiment, &[]),
    ("curry powder", &["curry paste", "garam masala"], Condiment, &[]),
    ("chilli powder", &["chilli flake", "cayenne", "cayenne pepper"], Condiment, &[]),
    ("cinnamon", &[], Condiment, &[]),
    ("nutmeg", &[], Condiment, &[]),
    ("oregano", &["mixed herb", "italian seasoning", "herbes de provence"], Condiment, &[]),
    ("bay leaf", &["bay"], Condiment, &[]),
    ("vanilla", &["vanilla extract", "vanilla essence", "vanilla pod"], Condiment, &[]),
    ("baking powder", &["bicarbonate of soda", "baking soda"], Condiment, &[]),
    ("yeast", &[], Condiment, &[]),
    ("caper", &[], Condiment, &[]),
    ("pesto", &[], Condiment, &[L, N]),
    // Drinks & sweets
    ("water", &[], Beverage, &[]),
    ("wine", &["white wine", "red wine"], Beverage, &[]),
    ("beer", &["lager", "ale", "stout"], Beverage, &[G]),
    ("coffee", &["espresso"], Beverage, &[]),
    ("chocolate", &["dark chocolate", "milk chocolate", "chocolate chip", "white chocolate"], Sweet, &[L]),
    ("cocoa", &["cocoa powder", "cacao"], Sweet, &[]),
    ("jam", &["marmalade"], Sweet, &[]),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diet::Diet;

    fn cat() -> IngredientCatalogue {
        IngredientCatalogue::bundled()
    }

    #[test]
    fn normalise_strips_noise_and_plurals() {
        assert_eq!(normalise("2 large Tomatoes, chopped"), "tomato");
        assert_eq!(normalise("Fresh Blueberries"), "blueberry");
        assert_eq!(normalise("Radishes"), "radish");
        assert_eq!(normalise("Couscous"), "couscous");
        assert_eq!(normalise("glass"), "glass");
    }

    #[test]
    fn aliases_map_to_one_key() {
        let c = cat();
        assert_eq!(c.key("Zucchini"), c.key("courgettes"));
        assert_eq!(c.key("Scallions"), c.key("spring onion"));
        assert_eq!(c.key("Chicken Breasts"), c.key("chicken"));
    }

    #[test]
    fn specific_entry_beats_generic_one() {
        let c = cat();
        assert_eq!(c.key("Coconut Milk").as_str(), "coconut milk");
        assert_eq!(c.key("Sweet Potatoes").as_str(), "sweet potato");
        assert_eq!(c.key("chicken stock").as_str(), "meat stock");
    }

    #[test]
    fn unknown_words_around_a_known_ingredient_are_ignored() {
        let c = cat();
        assert_eq!(c.key("smoked streaky bacon rashers").as_str(), "bacon");
    }

    #[test]
    fn unknown_ingredient_keeps_normalised_text_as_key() {
        let c = cat();
        assert_eq!(c.key("Dragon Fruits").as_str(), "dragon fruit");
        assert!(c.resolve("dragon fruit").is_none());
    }

    #[test]
    fn every_catalogue_name_resolves_to_itself() {
        let c = cat();
        for name in c.names() {
            assert_eq!(c.key(name).as_str(), name, "{name}");
        }
    }

    #[test]
    fn diet_check_uses_category() {
        let c = cat();
        let vegetarian = DietProfile::new(Diet::Vegetarian);
        let vegan = DietProfile::new(Diet::Vegan);
        assert_eq!(c.check("bacon", &vegetarian), DietCheck::Incompatible);
        assert_eq!(c.check("cheddar", &vegetarian), DietCheck::Compatible);
        assert_eq!(c.check("cheddar", &vegan), DietCheck::Incompatible);
        assert_eq!(c.check("coconut milk", &vegan), DietCheck::Compatible);
        assert_eq!(
            c.check("chicken stock", &vegetarian),
            DietCheck::Incompatible
        );
    }

    #[test]
    fn diet_check_uses_exclusions() {
        let c = cat();
        let no_gluten = DietProfile::with_exclusions(Diet::Omnivore, [Exclusion::Gluten]);
        let no_lactose = DietProfile::with_exclusions(Diet::Omnivore, [Exclusion::Lactose]);
        let no_eggs = DietProfile::with_exclusions(Diet::Omnivore, [Exclusion::Eggs]);
        assert_eq!(c.check("spaghetti", &no_gluten), DietCheck::Incompatible);
        assert_eq!(c.check("rice", &no_gluten), DietCheck::Compatible);
        assert_eq!(c.check("milk", &no_lactose), DietCheck::Incompatible);
        assert_eq!(c.check("mayonnaise", &no_eggs), DietCheck::Incompatible);
        assert_eq!(c.check("eggs", &no_eggs), DietCheck::Incompatible);
    }

    #[test]
    fn unknown_ingredient_is_unverified() {
        let c = cat();
        assert_eq!(
            c.check("dragon fruit", &DietProfile::new(Diet::Vegan)),
            DietCheck::Unverified
        );
    }
}
