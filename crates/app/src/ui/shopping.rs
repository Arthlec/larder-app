use dioxus::prelude::*;
use larder_domain::{ShoppingItem, Unit};

use super::{REV, notice, run, sync_in_background};
use crate::services::svc;

#[component]
pub fn ShoppingScreen() -> Element {
    let mut name = use_signal(String::new);
    let mut quantity = use_signal(|| "1".to_string());
    let mut unit = use_signal(|| Unit::Piece);

    let _ = REV();
    let items = svc().shopping.list().unwrap_or_default();
    let ticked = items.iter().filter(|i| i.checked).count();

    let mut add = move || {
        let Ok(amount) = quantity().trim().replace(',', ".").parse::<f64>() else {
            notice("Quantity must be a number");
            return;
        };
        if run(svc().shopping.add(&name(), None, amount, unit())).is_some() {
            name.set(String::new());
            quantity.set("1".to_string());
            sync_in_background(false);
        }
    };

    rsx! {
        header { class: "bar",
            h1 { "Shopping list" }
        }
        section { class: "card form",
            div { class: "addline",
                input {
                    class: "grow",
                    value: "{name}",
                    placeholder: "Add an item",
                    oninput: move |e| name.set(e.value()),
                    onkeydown: move |e| {
                        if e.key() == Key::Enter {
                            add();
                        }
                    },
                }
                input {
                    class: "qty",
                    r#type: "number",
                    min: "0",
                    step: "any",
                    value: "{quantity}",
                    oninput: move |e| quantity.set(e.value()),
                }
                select { onchange: move |e| {
                        if let Some(u) = Unit::from_label(&e.value()) {
                            unit.set(u);
                        }
                    },
                    for option in Unit::ALL {
                        option { value: option.label(), selected: unit() == option, "{option.label()}" }
                    }
                }
                button { class: "primary", onclick: move |_| add(), "Add" }
            }
        }

        if items.is_empty() {
            p { class: "empty", "Your list is empty. Missing ingredients from a recipe can be added from the Recipes tab." }
        } else {
            section { class: "card",
                for item in items {
                    Line { key: "{item.id}", item }
                }
            }
        }

        if ticked > 0 {
            button {
                class: "primary wide",
                onclick: move |_| {
                    if let Some(moved) = run(svc().shopping.move_checked_to_pantry()) {
                        notice(format!("{moved} item(s) moved to the pantry"));
                        sync_in_background(false);
                    }
                },
                "Put {ticked} ticked item(s) in the pantry"
            }
        }
    }
}

#[component]
fn Line(item: ShoppingItem) -> Element {
    let id = item.id;
    let checked = item.checked;
    rsx! {
        div { class: if checked { "row done" } else { "row" },
            input {
                r#type: "checkbox",
                checked,
                onchange: move |e| {
                    run(svc().shopping.set_checked(id, e.checked()));
                    sync_in_background(false);
                },
            }
            div { class: "grow",
                div { class: "title", "{item.name}" }
                div { class: "sub", "{item.quantity} {item.unit.label()} · {item.category.label()}" }
            }
            button {
                class: "ghost",
                title: "Bought: move to the pantry",
                onclick: move |_| {
                    if let Some(bought) = run(svc().shopping.mark_bought(id, None)) {
                        notice(format!("{} is now in: {}", bought.name, bought.location.label()));
                        sync_in_background(false);
                    }
                },
                "Bought"
            }
            button {
                class: "ghost danger-text",
                title: "Remove from the list",
                onclick: move |_| {
                    run(svc().shopping.remove(id));
                    sync_in_background(false);
                },
                "✕"
            }
        }
    }
}
