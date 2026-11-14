use dioxus::prelude::*;
use larder_application::ports::Probe;
use larder_application::{RecipeProvider, Session};
use larder_domain::{Diet, DietProfile};

use super::onboarding::DietPicker;
use super::{REV, changed, notice, run, sync_in_background};
use crate::services::svc;

#[component]
pub fn SettingsScreen() -> Element {
    let current = svc().settings.get().unwrap_or_default();
    let profile = current
        .profile
        .clone()
        .unwrap_or_else(|| DietProfile::new(Diet::Omnivore));

    let diet = use_signal(|| profile.diet);
    let exclusions = use_signal(|| profile.exclusions.clone());
    let mut lead = use_signal(|| current.reminder_lead_days.to_string());
    let mut max_missing = use_signal(|| current.max_missing.to_string());
    let mut staples = use_signal(|| current.staples.join(", "));
    let mut provider = use_signal(|| current.provider);
    let mut key = use_signal(|| current.spoonacular_key.clone().unwrap_or_default());

    rsx! {
        header { class: "bar",
            h1 { "Settings" }
        }

        section { class: "card form",
            h2 { "Diet" }
            DietPicker { diet, exclusions }
        }

        section { class: "card form",
            h2 { "Reminders and suggestions" }
            label { "Warn me this many days before food expires"
                input {
                    r#type: "number",
                    min: "0",
                    value: "{lead}",
                    oninput: move |e| lead.set(e.value()),
                }
            }
            label { "Suggest dishes missing at most this many ingredients"
                input {
                    r#type: "number",
                    min: "0",
                    value: "{max_missing}",
                    oninput: move |e| max_missing.set(e.value()),
                }
            }
            label { "Staples I always have (comma separated)"
                input { value: "{staples}", oninput: move |e| staples.set(e.value()) }
            }
        }

        section { class: "card form",
            h2 { "Online recipes" }
            label { "Provider"
                select { onchange: move |e| {
                        provider.set(if e.value() == "spoonacular" {
                            RecipeProvider::Spoonacular
                        } else {
                            RecipeProvider::TheMealDb
                        });
                    },
                    option {
                        value: "themealdb",
                        selected: provider() == RecipeProvider::TheMealDb,
                        "TheMealDB (free, no key)"
                    }
                    option {
                        value: "spoonacular",
                        selected: provider() == RecipeProvider::Spoonacular,
                        "Spoonacular (your own API key)"
                    }
                }
            }
            if provider() == RecipeProvider::Spoonacular {
                label { "Spoonacular API key"
                    input {
                        r#type: "password",
                        value: "{key}",
                        oninput: move |e| key.set(e.value()),
                    }
                }
                p { class: "hint", "The key is stored on this device only. Without a key, TheMealDB is used." }
            }
        }

        button {
            class: "primary wide",
            onclick: move |_| {
                let (Ok(lead_days), Ok(missing)) =
                    (lead().trim().parse::<u32>(), max_missing().trim().parse::<usize>())
                else {
                    notice("Days and ingredient counts must be whole numbers");
                    return;
                };
                let saved = run(svc().settings.update(|s| {
                    s.profile = Some(DietProfile {
                        diet: diet(),
                        exclusions: exclusions(),
                    });
                    s.reminder_lead_days = lead_days;
                    s.max_missing = missing;
                    s.staples = staples()
                        .split(',')
                        .map(|x| x.trim().to_string())
                        .filter(|x| !x.is_empty())
                        .collect();
                    s.provider = provider();
                    s.spoonacular_key = Some(key().trim().to_string()).filter(|k| !k.is_empty());
                }));
                if saved.is_some() {
                    notice("Settings saved");
                }
            },
            "Save settings"
        }

        Household {}
    }
}

/// Account and household sync.
#[component]
fn Household() -> Element {
    let _ = REV();
    let session = svc().sync.session().ok().flatten();

    rsx! {
        section { class: "card form",
            h2 { "Household sync" }
            match session {
                None => rsx! { SignIn {} },
                Some(session) => rsx! { Connected { session } },
            }
        }
    }
}

/// A certificate fingerprint in groups of four, as the server prints it.
fn grouped(fingerprint: &str) -> String {
    fingerprint
        .as_bytes()
        .chunks(4)
        .map(|c| std::str::from_utf8(c).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A sign-in waiting for the user to confirm the server's certificate.
#[derive(Clone, PartialEq)]
struct Unconfirmed {
    url: String,
    fingerprint: String,
    register: bool,
}

#[component]
fn SignIn() -> Element {
    let mut url = use_signal(|| "https://".to_string());
    let mut username = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut unconfirmed = use_signal(|| None::<Unconfirmed>);

    let mut sign_in = move |url: String, fingerprint: Option<String>, register: bool| {
        busy.set(true);
        spawn(async move {
            match svc()
                .sync
                .sign_in(
                    &url,
                    fingerprint.as_deref(),
                    &username(),
                    &password(),
                    register,
                )
                .await
            {
                Ok(_) => {
                    password.set(String::new());
                    changed();
                    sync_in_background(true);
                }
                Err(e) => notice(e.to_string()),
            }
            busy.set(false);
        });
    };

    // First look at the certificate; nothing secret is sent until the user
    // has confirmed it (or a public authority vouches for it).
    let mut submit = move |register: bool| {
        if busy() {
            return;
        }
        busy.set(true);
        spawn(async move {
            match svc().sync.probe(&url()).await {
                Ok((url, Probe::Trusted)) => sign_in(url, None, register),
                Ok((url, Probe::Unverified { fingerprint })) => {
                    unconfirmed.set(Some(Unconfirmed {
                        url,
                        fingerprint,
                        register,
                    }));
                    busy.set(false);
                }
                Err(e) => {
                    notice(e.to_string());
                    busy.set(false);
                }
            }
        });
    };

    if let Some(pending) = unconfirmed() {
        let shown = grouped(&pending.fingerprint);
        return rsx! {
            h3 { "Check the server's certificate" }
            p { "This is the first connection to " strong { "{pending.url}" } ". Its certificate fingerprint is:" }
            p { code { class: "fingerprint", "{shown}" } }
            p { class: "hint",
                "Compare it with the line \"certificate fingerprint\" that the server prints when it starts (or run "
                code { "larder-server fingerprint" }
                "). Continue only if every group matches: otherwise someone may be intercepting the connection."
            }
            div { class: "actions",
                button {
                    class: "primary",
                    disabled: busy(),
                    onclick: move |_| {
                        let pending = pending.clone();
                        unconfirmed.set(None);
                        sign_in(pending.url, Some(pending.fingerprint), pending.register);
                    },
                    "Trust and continue"
                }
                button { class: "ghost", onclick: move |_| unconfirmed.set(None), "Cancel" }
            }
        };
    }

    rsx! {
        p { class: "hint", "Share the pantry, shopping list and saved recipes with the people you live with, through your own Larder server." }
        label { "Server address"
            input {
                value: "{url}",
                placeholder: "https://192.168.1.10:8080",
                oninput: move |e| url.set(e.value()),
            }
        }
        label { "Username"
            input { value: "{username}", oninput: move |e| username.set(e.value()) }
        }
        label { "Password"
            input {
                r#type: "password",
                value: "{password}",
                oninput: move |e| password.set(e.value()),
            }
        }
        div { class: "actions",
            button { class: "primary", disabled: busy(), onclick: move |_| submit(false), "Sign in" }
            button { class: "ghost", disabled: busy(), onclick: move |_| submit(true), "Create account" }
        }
    }
}

#[component]
fn Connected(session: Session) -> Element {
    let mut household_name = use_signal(String::new);
    let mut invite = use_signal(String::new);

    rsx! {
        p { "Signed in as " strong { "{session.username}" } " on {session.server_url}" }
        match &session.server_fingerprint {
            Some(pin) => rsx! {
                p { class: "hint", "Certificate fingerprint: " code { class: "fingerprint", {grouped(pin)} } }
            },
            None => rsx! {
                p { class: "hint", "Certificate issued by a public authority." }
            },
        }
        match &session.household {
            Some(name) => rsx! {
                p { "Household: " strong { "{name}" } }
                if let Some(code) = &session.invite_code {
                    p { "Invite code: " code { "{code}" } }
                    p { class: "hint", "Give this code to the people you live with so they can join." }
                }
                div { class: "actions",
                    button { class: "primary", onclick: move |_| sync_in_background(true), "Sync now" }
                }
            },
            None => rsx! {
                label { "Create a household"
                    input {
                        value: "{household_name}",
                        placeholder: "Name, e.g. Home",
                        oninput: move |e| household_name.set(e.value()),
                    }
                }
                button {
                    class: "primary",
                    onclick: move |_| {
                        spawn(async move {
                            match svc().sync.create_household(&household_name()).await {
                                Ok(_) => {
                                    changed();
                                    sync_in_background(true);
                                }
                                Err(e) => notice(e.to_string()),
                            }
                        });
                    },
                    "Create"
                }
                label { "Or join one with an invite code"
                    input { value: "{invite}", oninput: move |e| invite.set(e.value()) }
                }
                button {
                    class: "primary",
                    onclick: move |_| {
                        spawn(async move {
                            match svc().sync.join_household(&invite()).await {
                                Ok(_) => {
                                    changed();
                                    sync_in_background(true);
                                }
                                Err(e) => notice(e.to_string()),
                            }
                        });
                    },
                    "Join"
                }
            },
        }
        div { class: "actions",
            button {
                class: "ghost danger-text",
                onclick: move |_| {
                    spawn(async move {
                        run(svc().sync.sign_out().await);
                    });
                },
                "Sign out"
            }
            button {
                class: "ghost danger-text",
                onclick: move |_| {
                    spawn(async move {
                        if run(svc().sync.sign_out_everywhere().await).is_some() {
                            notice("Signed out on every device");
                        }
                    });
                },
                "Sign out all devices"
            }
        }
    }
}
