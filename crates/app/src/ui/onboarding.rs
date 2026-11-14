use std::collections::BTreeSet;

use dioxus::prelude::*;
use larder_domain::{Diet, DietProfile, Exclusion};

use super::run;
use crate::services::svc;

/// Diet and exclusions pickers, shared by onboarding and Settings.
#[component]
pub fn DietPicker(diet: Signal<Diet>, exclusions: Signal<BTreeSet<Exclusion>>) -> Element {
    rsx! {
        div { class: "choices",
            for option in Diet::ALL {
                button {
                    class: if diet() == option { "choice selected" } else { "choice" },
                    onclick: move |_| diet.set(option),
                    strong { "{option.label()}" }
                    span { "{option.description()}" }
                }
            }
        }
        h3 { "Anything to avoid?" }
        div { class: "chips",
            for exclusion in Exclusion::ALL {
                button {
                    class: if exclusions().contains(&exclusion) { "chip selected" } else { "chip" },
                    onclick: move |_| {
                        let mut set = exclusions.write();
                        if !set.remove(&exclusion) {
                            set.insert(exclusion);
                        }
                    },
                    "{exclusion.label()}"
                }
            }
        }
    }
}

/// First launch: the app needs to know the diet before recommending anything.
#[component]
pub fn Onboarding() -> Element {
    let diet = use_signal(|| Diet::Omnivore);
    let exclusions = use_signal(BTreeSet::new);

    rsx! {
        main { class: "screen onboarding",
            h1 { "Welcome to Larder" }
            p { class: "lead", "Which diet do you follow? Dish suggestions will respect it." }
            DietPicker { diet, exclusions }
            button {
                class: "primary wide",
                onclick: move |_| {
                    let profile = DietProfile {
                        diet: diet(),
                        exclusions: exclusions(),
                    };
                    run(svc().settings.set_profile(profile));
                },
                "Continue"
            }
            p { class: "hint", "You can change this later in Settings." }
        }
    }
}
