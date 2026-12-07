use std::collections::BTreeMap;

use chrono::NaiveDate;
use dioxus::prelude::*;
use larder_application::NewPantryItem;
use larder_domain::{ExpiryStatus, FoodCategory, PantryItem, StorageLocation, Unit};

use super::{REV, notice, run, sync_in_background};
use crate::services::svc;

#[derive(Clone, Copy, PartialEq)]
enum Grouping {
    Location,
    Category,
}

fn status_class(status: ExpiryStatus) -> &'static str {
    match status {
        ExpiryStatus::Expired { .. } => "pill bad",
        ExpiryStatus::ExpiringSoon { .. } => "pill warn",
        _ => "pill",
    }
}

fn form_key(editing: &Option<PantryItem>) -> String {
    match editing {
        Some(item) => item.id.to_string(),
        None => "new".to_string(),
    }
}

/// "Use one" only means something for what is counted, not weighed: one
/// tap would otherwise empty "Rice, 1 kg".
fn counted(unit: Unit) -> bool {
    matches!(unit, Unit::Piece | Unit::Pack)
}

/// The place typed in the form. Built-in places match whatever the case,
/// so "fridge" is the fridge and not a second place of that name.
fn place(label: &str) -> StorageLocation {
    let typed = label.trim();
    ["Fridge", "Freezer", "Pantry"]
        .into_iter()
        .find(|known| known.eq_ignore_ascii_case(typed))
        .map_or_else(
            || StorageLocation::from_label(typed),
            StorageLocation::from_label,
        )
}

#[component]
pub fn PantryScreen() -> Element {
    let mut grouping = use_signal(|| Grouping::Location);
    // None: form closed. Some(None): adding. Some(Some(item)): editing.
    let mut form = use_signal(|| None::<Option<PantryItem>>);

    let _ = REV();
    let items = svc().pantry.list().unwrap_or_default();
    let lead = svc()
        .settings
        .get()
        .map(|s| s.reminder_lead_days)
        .unwrap_or(3);
    let today = svc().pantry.today();
    let urgent: Vec<(PantryItem, ExpiryStatus)> =
        svc().pantry.needing_attention(lead).unwrap_or_default();

    let mut groups: BTreeMap<String, Vec<PantryItem>> = BTreeMap::new();
    for item in &items {
        let key = match grouping() {
            Grouping::Location => item.location.label().to_string(),
            Grouping::Category => item.category.label().to_string(),
        };
        groups.entry(key).or_default().push(item.clone());
    }

    rsx! {
        header { class: "bar",
            h1 { "Pantry" }
            button { class: "primary", onclick: move |_| form.set(Some(None)), "+ Add" }
        }

        // A keyed list of one: opening the form on another item builds a
        // new form. Without the key the fields would keep the first item's
        // values and Save would write them onto the second.
        for editing in form() {
            ItemForm {
                key: "{form_key(&editing)}",
                editing,
                on_close: move |_| form.set(None),
            }
        }

        if !urgent.is_empty() {
            section { class: "card alert",
                h2 { "Use soon" }
                for (item, status) in urgent {
                    div { class: "row", key: "{item.id}",
                        span { class: "grow", "{item.name}" }
                        span { class: status_class(status), "{status.label()}" }
                    }
                }
            }
        }

        div { class: "segmented",
            button {
                class: if grouping() == Grouping::Location { "selected" } else { "" },
                onclick: move |_| grouping.set(Grouping::Location),
                "By location"
            }
            button {
                class: if grouping() == Grouping::Category { "selected" } else { "" },
                onclick: move |_| grouping.set(Grouping::Category),
                "By type"
            }
        }

        if items.is_empty() {
            p { class: "empty", "Nothing here yet. Add what is in your fridge and cupboards." }
        }

        for (group, members) in groups {
            section { class: "card", key: "{group}",
                h2 { "{group}" }
                for item in members {
                    ItemRow {
                        key: "{item.id}",
                        item: item.clone(),
                        status: item.expiry_status(today, lead),
                        on_edit: move |item| form.set(Some(Some(item))),
                    }
                }
            }
        }
    }
}

#[component]
fn ItemRow(item: PantryItem, status: ExpiryStatus, on_edit: EventHandler<PantryItem>) -> Element {
    let id = item.id;
    let edit_target = item.clone();
    let label = status.label();
    rsx! {
        div { class: "row",
            div { class: "grow clickable", onclick: move |_| on_edit.call(edit_target.clone()),
                div { class: "title", "{item.name}" }
                div { class: "sub", "{item.quantity} {item.unit.label()}" }
            }
            if status.needs_attention() {
                span { class: status_class(status), "{label}" }
            } else if let Some(date) = item.expires_on {
                span { class: "pill", "{date}" }
            }
            if counted(item.unit) {
                button {
                    class: "ghost",
                    title: "Use one",
                    onclick: move |_| {
                        run(svc().pantry.consume(id, 1.0));
                        sync_in_background(false);
                    },
                    "−1"
                }
            }
        }
    }
}

#[component]
fn ItemForm(editing: Option<PantryItem>, on_close: EventHandler<()>) -> Element {
    let existing = editing.clone();
    let start = editing.clone();
    let mut name = use_signal(|| start.as_ref().map(|i| i.name.clone()).unwrap_or_default());
    let mut category = use_signal(|| {
        start
            .as_ref()
            .map(|i| i.category)
            .unwrap_or(FoodCategory::Other)
    });
    let mut location = use_signal(|| {
        start
            .as_ref()
            .map(|i| i.location.label().to_string())
            .unwrap_or_else(|| "Fridge".to_string())
    });
    let mut quantity = use_signal(|| {
        start
            .as_ref()
            .map(|i| i.quantity.to_string())
            .unwrap_or_else(|| "1".to_string())
    });
    let mut unit = use_signal(|| start.as_ref().map(|i| i.unit).unwrap_or(Unit::Piece));
    let mut expires = use_signal(|| {
        start
            .as_ref()
            .and_then(|i| i.expires_on)
            .map(|d| d.to_string())
            .unwrap_or_default()
    });
    let is_new = existing.is_none();
    let delete_id = existing.as_ref().map(|i| i.id);

    rsx! {
        section { class: "card form",
            h2 { if is_new { "Add an item" } else { "Edit item" } }
            label { "Name"
                input {
                    value: "{name}",
                    placeholder: "e.g. Milk",
                    oninput: move |e| name.set(e.value()),
                    // Once a name is typed, pre-fill type, place and a
                    // typical expiry date. Only when adding: an edit must
                    // not silently overwrite what the user chose.
                    onchange: move |_| {
                        if is_new {
                            let suggestion = svc().pantry.suggest(&name());
                            category.set(suggestion.category);
                            location.set(suggestion.location.label().to_string());
                            expires.set(
                                suggestion.expires_on.map(|d| d.to_string()).unwrap_or_default(),
                            );
                        }
                    },
                }
            }
            div { class: "grid2",
                label { "Quantity"
                    input {
                        r#type: "number",
                        min: "0",
                        step: "any",
                        value: "{quantity}",
                        oninput: move |e| quantity.set(e.value()),
                    }
                }
                label { "Unit"
                    select { onchange: move |e| {
                            if let Some(u) = Unit::from_label(&e.value()) {
                                unit.set(u);
                            }
                        },
                        for option in Unit::ALL {
                            option { value: option.label(), selected: unit() == option, "{option.label()}" }
                        }
                    }
                }
            }
            div { class: "grid2",
                label { "Type"
                    select { onchange: move |e| {
                            if let Some(c) = FoodCategory::ALL.into_iter().find(|c| c.label() == e.value()) {
                                category.set(c);
                            }
                        },
                        for option in FoodCategory::ALL {
                            option { value: option.label(), selected: category() == option, "{option.label()}" }
                        }
                    }
                }
                label { "Where"
                    input {
                        list: "locations",
                        value: "{location}",
                        oninput: move |e| location.set(e.value()),
                    }
                    datalist { id: "locations",
                        option { value: "Fridge" }
                        option { value: "Freezer" }
                        option { value: "Pantry" }
                    }
                }
            }
            label { "Expires on (optional)"
                input {
                    r#type: "date",
                    value: "{expires}",
                    oninput: move |e| expires.set(e.value()),
                }
            }
            div { class: "actions",
                button {
                    class: "primary",
                    onclick: move |_| {
                        let Ok(amount) = quantity().trim().replace(',', ".").parse::<f64>() else {
                            notice("Quantity must be a number");
                            return;
                        };
                        let expires_on = match expires().trim() {
                            "" => None,
                            text => match text.parse::<NaiveDate>() {
                                Ok(date) => Some(date),
                                Err(_) => {
                                    notice("The expiry date is not valid");
                                    return;
                                }
                            },
                        };
                        let place = place(&location());
                        let saved = match &existing {
                            Some(item) => run(svc().pantry.update(&PantryItem {
                                name: name().trim().to_string(),
                                category: category(),
                                location: place,
                                quantity: amount,
                                unit: unit(),
                                expires_on,
                                ..item.clone()
                            })).is_some(),
                            None => run(svc().pantry.add(NewPantryItem {
                                name: name(),
                                category: category(),
                                location: place,
                                quantity: amount,
                                unit: unit(),
                                expires_on,
                            })).is_some(),
                        };
                        if saved {
                            sync_in_background(false);
                            on_close.call(());
                        }
                    },
                    "Save"
                }
                button { class: "ghost", onclick: move |_| on_close.call(()), "Cancel" }
                if let Some(id) = delete_id {
                    button {
                        class: "danger",
                        onclick: move |_| {
                            if run(svc().pantry.remove(id)).is_some() {
                                sync_in_background(false);
                                on_close.call(());
                            }
                        },
                        "Delete"
                    }
                }
            }
        }
    }
}
