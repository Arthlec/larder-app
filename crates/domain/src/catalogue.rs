//! Bundled ingredient catalogue and name normalisation.
//!
//! Recipes (online or hand-written) and pantry items name ingredients in free
//! text: "2 large Tomatoes", "tomato", "Cherry tomatoes". The catalogue maps
//! those to one canonical key so they can be compared, and knows each
//! ingredient's category and allergens so diets can be checked.

use std::collections::HashMap;

use crate::diet::{Diet, DietCheck, DietProfile, Exclusion};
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
    /// Comes from an animal without being meat, fish, dairy or egg (honey).
    pub animal_derived: bool,
}

impl IngredientInfo {
    pub fn check(&self, profile: &DietProfile) -> DietCheck {
        let excluded = self.contains.iter().any(|e| profile.exclusions.contains(e))
            || implied_exclusion(self.category).is_some_and(|e| profile.exclusions.contains(&e));
        // A vegan avoids eggs and dairy inside a prepared ingredient too
        // (mayonnaise, pesto, milk chocolate), whatever its category.
        let not_vegan = profile.diet == Diet::Vegan
            && (self.animal_derived
                || self
                    .contains
                    .iter()
                    .any(|e| matches!(e, Exclusion::Eggs | Exclusion::Lactose)));
        if excluded || not_vegan || !profile.diet.allows_category(self.category) {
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
    // Not "chilly": the singular keeps its i.
    if let "chillies" | "chilies" = w {
        return w[..w.len() - 2].to_string();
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

/// Plurals that name another ingredient than their singular: "pepper" is
/// the spice, "peppers" are the vegetable.
const PLURAL_MEANS: &[(&str, &str)] = &[("peppers", "capsicum")];

/// Descriptors that are also an ingredient when nothing else is named:
/// "garlic clove" is garlic, "cloves" alone are the spice.
const ALSO_INGREDIENTS: &[&str] = &["clove"];

/// The unaccented letters of `c`, so "Gruyère" and "gruyere" compare equal.
fn unaccented(c: char) -> &'static str {
    match c {
        'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => "a",
        'ç' => "c",
        'è' | 'é' | 'ê' | 'ë' => "e",
        'ì' | 'í' | 'î' | 'ï' => "i",
        'ñ' => "n",
        'ò' | 'ó' | 'ô' | 'ö' | 'õ' => "o",
        'ù' | 'ú' | 'û' | 'ü' => "u",
        'œ' => "oe",
        'æ' => "ae",
        _ => "",
    }
}

/// Lowercases, removes accents, strips punctuation, digits and descriptor
/// words, and singularises: `"2 large Tomatoes, chopped"` becomes
/// `["tomato"]`.
fn tokens(raw: &str) -> Vec<String> {
    let mut plain = String::with_capacity(raw.len());
    for c in raw.to_lowercase().chars() {
        match unaccented(c) {
            "" => plain.push(c),
            letters => plain.push_str(letters),
        }
    }
    let words: Vec<String> = plain
        .split(|c: char| !c.is_alphabetic())
        .filter(|t| !t.is_empty())
        .map(
            |t| match PLURAL_MEANS.iter().find(|(plural, _)| *plural == t) {
                Some((_, meaning)) => meaning.to_string(),
                None => singular(t),
            },
        )
        .collect();
    let named: Vec<String> = words
        .iter()
        .filter(|t| !DESCRIPTORS.contains(&t.as_str()))
        .cloned()
        .collect();
    if named.is_empty() {
        return words
            .into_iter()
            .filter(|t| ALSO_INGREDIENTS.contains(&t.as_str()))
            .take(1)
            .collect();
    }
    named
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
                animal_derived: ANIMAL_DERIVED.contains(name),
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

    /// Checks a free-text ingredient against a diet profile.
    ///
    /// Every known word group counts and the worst one wins, so "peanut oil"
    /// is judged as peanut and oil, not as oil alone. This errs on the side
    /// of refusing: "cocoa butter" is treated as containing butter. Nothing
    /// known at all gives `Unverified`.
    pub fn check(&self, raw: &str, profile: &DietProfile) -> DietCheck {
        self.parts(raw)
            .into_iter()
            .map(|info| info.check(profile))
            .reduce(DietCheck::worst)
            .unwrap_or(DietCheck::Unverified)
    }

    /// Every catalogue entry named in `raw`, reading left to right and taking
    /// the longest word group each time ("coconut milk" is one entry, not
    /// coconut then milk). Unknown words are skipped.
    fn parts(&self, raw: &str) -> Vec<&IngredientInfo> {
        let toks = tokens(raw);
        let mut found = Vec::new();
        let mut start = 0;
        while start < toks.len() {
            let longest = (1..=toks.len() - start).rev().find_map(|len| {
                self.index
                    .get(&toks[start..start + len].join(" "))
                    .map(|&i| (len, i))
            });
            match longest {
                Some((len, i)) => {
                    found.push(&self.entries[i]);
                    start += len;
                }
                None => start += 1,
            }
        }
        found
    }

    /// Canonical names, for autocomplete.
    pub fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.entries.iter().map(|e| e.name)
    }
}

use Exclusion::{Eggs as E, Gluten as G, Lactose as L, Nuts as N};
use FoodCategory::*;

/// Catalogue names that come from an animal although their category does
/// not say so.
const ANIMAL_DERIVED: &[&str] = &["honey"];

type Row = (
    &'static str,
    &'static [&'static str],
    FoodCategory,
    &'static [Exclusion],
);

#[rustfmt::skip]
const DATA: &[Row] = &[
    // Vegetables
    ("tomato", &["cherry tomato", "plum tomato", "vine tomato", "beef tomato"], Vegetable, &[]),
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
    ("aubergine", &["eggplant", "egg plant"], Vegetable, &[]),
    ("cucumber", &[], Vegetable, &[]),
    ("lettuce", &["salad", "romaine", "iceberg", "salad leaves", "lamb's lettuce"], Vegetable, &[]),
    ("spinach", &["baby spinach"], Vegetable, &[]),
    ("kale", &[], Vegetable, &[]),
    ("cabbage", &["red cabbage", "white cabbage", "savoy cabbage"], Vegetable, &[]),
    ("broccoli", &[], Vegetable, &[]),
    ("cauliflower", &["cauliflower steak"], Vegetable, &[]),
    ("leek", &[], Vegetable, &[]),
    ("celery", &[], Vegetable, &[]),
    ("mushroom", &["button mushroom", "chestnut mushroom", "portobello", "oyster mushroom"], Vegetable, &[]),
    ("pea", &["green pea", "garden pea"], Vegetable, &[]),
    ("green bean", &["french bean", "string bean"], Vegetable, &[]),
    ("sweetcorn", &["corn", "corn kernel"], Vegetable, &[]),
    ("pumpkin", &["squash", "butternut squash", "butternut"], Vegetable, &[]),
    ("beetroot", &["beet"], Vegetable, &[]),
    ("asparagus", &[], Vegetable, &[]),
    ("avocado", &[], Vegetable, &[]),
    ("ginger", &["ginger root"], Vegetable, &[]),
    ("water chestnut", &[], Vegetable, &[]),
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
    ("apple", &["crab apple"], Fruit, &[]),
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
    ("salmon", &["smoked salmon", "salmon steak"], Fish, &[]),
    ("tuna", &["canned tuna", "tinned tuna", "tuna steak"], Fish, &[]),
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
    ("seafood", &["shellfish", "lobster", "langoustine", "crayfish"], Shellfish, &[]),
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
    ("egg", &["egg yolk", "egg white", "free range egg", "duck egg", "quail egg"], Egg, &[]),
    ("mayonnaise", &["mayo"], Condiment, &[E]),
    // Plant milks: listed so "coconut milk" is not mistaken for dairy.
    ("coconut milk", &["coconut cream"], Beverage, &[]),
    ("plant milk", &["soy milk", "oat milk", "rice milk", "soya milk"], Beverage, &[]),
    ("nut milk", &["almond milk", "cashew milk", "hazelnut milk"], Beverage, &[N]),
    // Grains, pasta, bakery
    ("rice", &["basmati rice", "long grain rice", "jasmine rice", "white rice", "brown rice", "risotto rice", "arborio rice"], Grain, &[]),
    ("pasta", &["spaghetti", "penne", "fusilli", "macaroni", "tagliatelle", "linguine", "lasagne sheet", "lasagne", "farfalle", "rigatoni"], Grain, &[G]),
    ("noodle", &["ramen noodle", "udon"], Grain, &[G]),
    ("egg noodle", &[], Grain, &[G, E]),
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
    ("peanut", &["peanut butter", "groundnut"], Nut, &[N]),
    ("nut butter", &["almond butter", "cashew butter", "hazelnut butter"], Nut, &[N]),
    ("hazelnut", &[], Nut, &[N]),
    ("pine nut", &[], Nut, &[N]),
    ("pistachio", &[], Nut, &[N]),
    ("pecan", &[], Nut, &[N]),
    ("macadamia", &[], Nut, &[N]),
    ("brazil nut", &[], Nut, &[N]),
    ("chestnut", &[], Nut, &[N]),
    ("nut", &["mixed nut"], Nut, &[N]),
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
    ("vegetable stock", &["vegetable broth", "vegetable stock cube", "vegetable bouillon"], Condiment, &[]),
    ("cumin", &["cumin seed"], Condiment, &[]),
    ("paprika", &["smoked paprika"], Condiment, &[]),
    ("turmeric", &[], Condiment, &[]),
    ("curry powder", &["curry paste", "garam masala"], Condiment, &[]),
    ("chilli powder", &["chilli flake", "cayenne", "cayenne pepper"], Condiment, &[]),
    ("cinnamon", &[], Condiment, &[]),
    ("clove", &[], Condiment, &[]),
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
    fn names_as_people_and_providers_write_them() {
        let c = cat();
        let cases = [
            ("Dried Red Chillies", "chilli"),
            ("Birds-eye Chillies", "chilli"),
            ("Blueberries", "blueberry"),
            ("Gruyère", "cheese"),
            ("crème fraîche", "cream"),
            ("Jalapeño", "chilli"),
            ("Egg Plants", "aubergine"),
            ("tuna steak", "tuna"),
            ("steak", "beef"),
            ("Peppers", "bell pepper"),
            ("Mixed peppers", "bell pepper"),
            ("black pepper", "pepper"),
            ("pepper", "pepper"),
            ("Cloves", "clove"),
            ("2 garlic cloves", "garlic"),
            ("Mixed Spice", "mixed spice"),
        ];
        for (written, key) in cases {
            assert_eq!(c.key(written).as_str(), key, "{written}");
        }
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
    fn an_allergen_named_beside_another_ingredient_is_seen() {
        let c = cat();
        let no_nuts = DietProfile::with_exclusions(Diet::Omnivore, [Exclusion::Nuts]);
        let no_eggs = DietProfile::with_exclusions(Diet::Omnivore, [Exclusion::Eggs]);
        let no_shellfish = DietProfile::with_exclusions(Diet::Omnivore, [Exclusion::Shellfish]);
        let vegetarian = DietProfile::new(Diet::Vegetarian);
        let vegan = DietProfile::new(Diet::Vegan);
        let cases: &[(&str, &DietProfile)] = &[
            ("Peanut Oil", &no_nuts),
            ("Ground Nut Oil", &no_nuts),
            ("walnut oil", &no_nuts),
            ("almond butter", &no_nuts),
            ("cashew milk", &no_nuts),
            ("Almond Milk", &no_nuts),
            ("mixed nuts", &no_nuts),
            ("peanut butter", &no_nuts),
            ("Egg Noodles", &no_eggs),
            ("Egg Noodles", &vegan),
            ("Shrimp Stock", &no_shellfish),
            ("Seafood stock", &no_shellfish),
            ("mixed seafood", &no_shellfish),
            ("mixed seafood", &vegan),
            ("Lamb Stock", &vegetarian),
            ("Chicken Bouillon Powder", &vegetarian),
            ("tuna in olive oil", &vegetarian),
            ("sardines in oil", &vegan),
        ];
        for (name, profile) in cases {
            assert_eq!(c.check(name, profile), DietCheck::Incompatible, "{name}");
        }
    }

    #[test]
    fn a_vegan_avoids_eggs_dairy_and_honey_inside_prepared_ingredients() {
        let c = cat();
        let vegan = DietProfile::new(Diet::Vegan);
        for name in ["mayonnaise", "pesto", "milk chocolate", "honey"] {
            assert_eq!(c.check(name, &vegan), DietCheck::Incompatible, "{name}");
        }
        let vegetarian = DietProfile::new(Diet::Vegetarian);
        for name in ["mayonnaise", "pesto", "milk chocolate", "honey"] {
            assert_eq!(c.check(name, &vegetarian), DietCheck::Compatible, "{name}");
        }
    }

    #[test]
    fn a_word_group_naming_one_ingredient_is_not_split() {
        let c = cat();
        let no_nuts = DietProfile::with_exclusions(Diet::Omnivore, [Exclusion::Nuts]);
        let no_lactose = DietProfile::with_exclusions(Diet::Omnivore, [Exclusion::Lactose]);
        let no_eggs = DietProfile::with_exclusions(Diet::Omnivore, [Exclusion::Eggs]);
        let vegetarian = DietProfile::new(Diet::Vegetarian);
        let vegan = DietProfile::new(Diet::Vegan);
        assert_eq!(c.check("coconut milk", &no_lactose), DietCheck::Compatible);
        assert_eq!(c.check("oat milk", &no_nuts), DietCheck::Compatible);
        assert_eq!(c.check("peanut butter", &no_lactose), DietCheck::Compatible);
        assert_eq!(c.check("almond butter", &no_lactose), DietCheck::Compatible);
        assert_eq!(c.check("butter beans", &vegan), DietCheck::Compatible);
        assert_eq!(c.check("butternut squash", &no_nuts), DietCheck::Compatible);
        assert_eq!(c.check("eggplant", &no_eggs), DietCheck::Compatible);
        assert_eq!(
            c.check("oyster mushrooms", &vegetarian),
            DietCheck::Compatible
        );
        assert_eq!(c.check("beef tomatoes", &vegetarian), DietCheck::Compatible);
        assert_eq!(c.check("water chestnuts", &no_nuts), DietCheck::Compatible);
        assert_eq!(c.check("vegetable stock", &vegan), DietCheck::Compatible);
    }

    #[test]
    fn a_stock_of_unknown_origin_is_unverified() {
        let c = cat();
        let vegetarian = DietProfile::new(Diet::Vegetarian);
        assert_eq!(c.check("stock cube", &vegetarian), DietCheck::Unverified);
        assert_eq!(c.check("bouillon", &vegetarian), DietCheck::Unverified);
    }

    /// An alias that normalisation reduces to one word ("garlic clove"
    /// becomes "garlic") must end up as a name its row already has. Otherwise the
    /// leftover word becomes a name of its own: "mixed leaves" once turned
    /// every "mixed ..." into lettuce.
    #[test]
    fn no_alias_is_reduced_to_a_stray_word() {
        for (name, aliases, _, _) in DATA {
            let all: Vec<&str> = std::iter::once(*name)
                .chain(aliases.iter().copied())
                .collect();
            let kept_whole: Vec<String> = all
                .iter()
                .filter(|raw| tokens(raw).len() >= raw.split_whitespace().count())
                .map(|raw| normalise(raw))
                .collect();
            for raw in &all {
                let reduced = normalise(raw);
                assert!(
                    reduced.contains(' ') || kept_whole.contains(&reduced),
                    "{raw:?} is reduced to {reduced:?}, which {name:?} is not otherwise called"
                );
            }
        }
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
