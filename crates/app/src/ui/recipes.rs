use dioxus::prelude::*;
use larder_application::{OnlineStatus, RecipeDraft};
use larder_domain::{DietCheck, Recipe, RecipeIngredient, RecipeMatch, RecipeSource};

use super::{REV, notice, run, sync_in_background};
use crate::services::svc;

#[derive(Clone, Copy, PartialEq)]
enum View {
    Suggestions,
    Mine,
}

#[component]
pub fn RecipesScreen() -> Element {
    let mut view = use_signal(|| {
        if super::start_tab() == "saved" {
            View::Mine
        } else {
            View::Suggestions
        }
    });
    rsx! {
        header { class: "bar",
            h1 { "Recipes" }
        }
        div { class: "segmented",
            button {
                class: if view() == View::Suggestions { "selected" } else { "" },
                onclick: move |_| view.set(View::Suggestions),
                "What can I cook?"
            }
            button {
                class: if view() == View::Mine { "selected" } else { "" },
                onclick: move |_| view.set(View::Mine),
                "Saved recipes"
            }
        }
        match view() {
            View::Suggestions => rsx! { Suggestions {} },
            View::Mine => rsx! { Saved {} },
        }
    }
}

#[component]
fn Suggestions() -> Element {
    let mut include_online = use_signal(|| true);
    let result = use_resource(move || {
        // Read here so the search re-runs when either changes.
        let online = include_online();
        let _ = REV();
        async move { svc().recipes.recommend(online).await }
    });

    let body = match &*result.read() {
        None => rsx! { p { class: "empty", "Looking for dishes…" } },
        Some(Err(e)) => rsx! { p { class: "banner bad", "{e}" } },
        Some(Ok(found)) => {
            let banner = match &found.online {
                OnlineStatus::Included | OnlineStatus::NotRequested => None,
                OnlineStatus::NothingToSearch => Some(
                    "Your pantry is empty, so there is nothing to search online with.".to_string(),
                ),
                OnlineStatus::Unavailable(reason) => Some(format!(
                    "Online recipes are unavailable ({reason}). Showing offline recipes only."
                )),
            };
            let recs = found.recommendations.clone();
            rsx! {
                if let Some(text) = banner {
                    p { class: "banner", "{text}" }
                }
                h2 { class: "section", "Ready to cook ({recs.ready.len()})" }
                if recs.ready.is_empty() {
                    p { class: "empty", "No dish uses only what you have right now." }
                }
                for m in recs.ready {
                    MatchCard { key: "{m.recipe.id}", m }
                }
                h2 { class: "section", "Missing a few ingredients ({recs.almost.len()})" }
                if recs.almost.is_empty() {
                    p { class: "empty", "Nothing close either. Add more items to your pantry or save some recipes." }
                }
                for m in recs.almost {
                    MatchCard { key: "{m.recipe.id}", m }
                }
            }
        }
    };

    rsx! {
        label { class: "toggle",
            input {
                r#type: "checkbox",
                checked: include_online(),
                onchange: move |e| include_online.set(e.checked()),
            }
            "Include online recipes"
        }
        {body}
    }
}

fn badge_class(source: RecipeSource) -> &'static str {
    if source.is_offline() {
        "pill offline"
    } else {
        "pill online"
    }
}

#[component]
fn MatchCard(m: RecipeMatch) -> Element {
    let missing = m.missing.clone();
    let has_missing = !missing.is_empty();
    rsx! {
        RecipeCard { recipe: m.recipe.clone(),
            if m.diet_check == DietCheck::Unverified {
                p { class: "sub warn-text", "Contains ingredients Larder does not know: check it fits your diet." }
            }
            if m.uses_expiring > 0 {
                p { class: "sub", "Uses {m.uses_expiring} item(s) that expire soon" }
            }
            if has_missing {
                p { class: "sub", "Missing: {m.missing.join(\", \")}" }
                button {
                    class: "ghost",
                    onclick: move |_| {
                        if let Some(added) = run(svc().shopping.add_missing(&missing)) {
                            notice(format!("{added} item(s) added to the shopping list"));
                            sync_in_background(false);
                        }
                    },
                    "Add missing to shopping list"
                }
            }
        }
    }
}

/// A recipe with its Online/Offline badge, expandable details and the
/// actions that fit its source.
#[component]
fn RecipeCard(recipe: Recipe, children: Element) -> Element {
    let mut open = use_signal(|| false);
    let mut editing = use_signal(|| false);
    let id = recipe.id;
    let source = recipe.source;
    let to_save = recipe.clone();
    let to_edit = recipe.clone();

    rsx! {
        section { class: "card",
            div { class: "row clickable", onclick: move |_| open.set(!open()),
                div { class: "grow title", "{recipe.title}" }
                span { class: badge_class(source), "{source.badge()}" }
            }
            {children}
            if open() {
                if let Some(url) = &recipe.image_url {
                    img { class: "photo", src: "{url}", alt: "" }
                }
                ul { class: "ingredients",
                    for ingredient in &recipe.ingredients {
                        li {
                            "{ingredient.name}"
                            if !ingredient.measure.is_empty() {
                                span { class: "sub", " — {ingredient.measure}" }
                            }
                        }
                    }
                }
                p { class: "instructions", "{recipe.instructions}" }
                if let Some(url) = &recipe.source_url {
                    p { class: "sub", "Source: {url}" }
                }
            }
            div { class: "actions",
                match source {
                    RecipeSource::Online => rsx! {
                        button {
                            class: "ghost",
                            onclick: move |_| {
                                if run(svc().recipes.favourite(&to_save)).is_some() {
                                    notice("Saved offline and shared with your household");
                                    sync_in_background(false);
                                }
                            },
                            "Save offline"
                        }
                    },
                    RecipeSource::Favourite => rsx! {
                        button {
                            class: "ghost danger-text",
                            onclick: move |_| {
                                run(svc().recipes.remove(id));
                                sync_in_background(false);
                            },
                            "Remove favourite"
                        }
                    },
                    RecipeSource::Own => rsx! {
                        button { class: "ghost", onclick: move |_| editing.set(true), "Edit" }
                        button {
                            class: "ghost danger-text",
                            onclick: move |_| {
                                run(svc().recipes.remove(id));
                                sync_in_background(false);
                            },
                            "Delete"
                        }
                    },
                }
            }
            if editing() {
                Editor { existing: Some(to_edit.clone()), on_close: move |_| editing.set(false) }
            }
        }
    }
}

#[component]
fn Saved() -> Element {
    let mut creating = use_signal(|| false);
    let _ = REV();
    let recipes = svc().recipes.list_offline().unwrap_or_default();

    rsx! {
        if creating() {
            section { class: "card",
                Editor { existing: None, on_close: move |_| creating.set(false) }
            }
        } else {
            button { class: "primary wide", onclick: move |_| creating.set(true), "+ New recipe" }
        }
        if recipes.is_empty() {
            p { class: "empty", "No saved recipes yet. Write your own, or save an online one: both stay available offline and are shared with your household." }
        }
        for recipe in recipes {
            RecipeCard { key: "{recipe.id}", recipe }
        }
    }
}

/// One ingredient per line, with an optional measure after a comma:
/// "eggs, 3".
fn parse_ingredients(text: &str) -> Vec<RecipeIngredient> {
    text.lines()
        .filter_map(|line| {
            let (name, measure) = line.split_once(',').unwrap_or((line, ""));
            (!name.trim().is_empty()).then(|| RecipeIngredient::new(name, measure))
        })
        .collect()
}

fn format_ingredients(ingredients: &[RecipeIngredient]) -> String {
    ingredients
        .iter()
        .map(|i| {
            if i.measure.is_empty() {
                i.name.clone()
            } else {
                format!("{}, {}", i.name, i.measure)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[component]
fn Editor(existing: Option<Recipe>, on_close: EventHandler<()>) -> Element {
    let start = existing.clone();
    let mut title = use_signal(|| start.as_ref().map(|r| r.title.clone()).unwrap_or_default());
    let mut ingredients = use_signal(|| {
        start
            .as_ref()
            .map(|r| format_ingredients(&r.ingredients))
            .unwrap_or_default()
    });
    let mut instructions = use_signal(|| {
        start
            .as_ref()
            .map(|r| r.instructions.clone())
            .unwrap_or_default()
    });
    let id = existing.as_ref().map(|r| r.id);

    rsx! {
        div { class: "form",
            h2 { if id.is_some() { "Edit recipe" } else { "New recipe" } }
            label { "Title"
                input { value: "{title}", oninput: move |e| title.set(e.value()) }
            }
            label { "Ingredients (one per line, quantity after a comma)"
                textarea {
                    rows: "6",
                    placeholder: "eggs, 3\nbutter, 1 knob",
                    value: "{ingredients}",
                    oninput: move |e| ingredients.set(e.value()),
                }
            }
            label { "Instructions"
                textarea {
                    rows: "6",
                    value: "{instructions}",
                    oninput: move |e| instructions.set(e.value()),
                }
            }
            div { class: "actions",
                button {
                    class: "primary",
                    onclick: move |_| {
                        let draft = RecipeDraft {
                            title: title(),
                            ingredients: parse_ingredients(&ingredients()),
                            instructions: instructions(),
                        };
                        let saved = match id {
                            Some(id) => run(svc().recipes.update_own(id, draft)).is_some(),
                            None => run(svc().recipes.create_own(draft)).is_some(),
                        };
                        if saved {
                            sync_in_background(false);
                            on_close.call(());
                        }
                    },
                    "Save"
                }
                button { class: "ghost", onclick: move |_| on_close.call(()), "Cancel" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ingredient_lines_are_parsed_with_optional_measure() {
        let parsed = parse_ingredients("eggs, 3\n\n  butter , 1 knob, soft \nsalt\n ,oops");
        assert_eq!(
            parsed,
            [
                RecipeIngredient::new("eggs", "3"),
                RecipeIngredient::new("butter", "1 knob, soft"),
                RecipeIngredient::new("salt", ""),
            ]
        );
    }

    #[test]
    fn formatting_then_parsing_gives_back_the_ingredients() {
        let ingredients = vec![
            RecipeIngredient::new("eggs", "3"),
            RecipeIngredient::new("salt", ""),
        ];
        assert_eq!(
            parse_ingredients(&format_ingredients(&ingredients)),
            ingredients
        );
    }
}
