mod onboarding;
mod pantry;
mod recipes;
mod settings;
mod shopping;

use std::sync::OnceLock;

use dioxus::prelude::*;
use larder_application::error::{AppError, AppResult};

use crate::services::svc;

const CSS: &str = include_str!("../../assets/main.css");

/// Bumped after every change to stored data, so screens re-read it.
pub static REV: GlobalSignal<u32> = Signal::global(|| 0);
/// Message shown at the bottom of the screen until dismissed.
pub static NOTICE: GlobalSignal<Option<String>> = Signal::global(|| None);

pub fn changed() {
    *REV.write() += 1;
}

pub fn notice(message: impl Into<String>) {
    *NOTICE.write() = Some(message.into());
}

/// Runs a use case from an event handler: refreshes the screens on success,
/// shows the error otherwise. Returns the value on success.
pub fn run<T>(result: AppResult<T>) -> Option<T> {
    match result {
        Ok(value) => {
            changed();
            Some(value)
        }
        Err(e) => {
            notice(e.to_string());
            None
        }
    }
}

/// Syncs with the household server if this device is set up for it.
pub fn sync_in_background(report: bool) {
    let ready = svc()
        .sync
        .session()
        .ok()
        .flatten()
        .is_some_and(|s| s.household.is_some());
    if !ready {
        return;
    }
    spawn(async move {
        match svc().sync.sync().await {
            Ok(result) => {
                if result.pulled > 0 {
                    changed();
                }
                if report {
                    notice(format!(
                        "Synced: {} sent, {} received",
                        result.pushed, result.pulled
                    ));
                }
            }
            // Shown even for a background sync: the user has to act.
            Err(e @ (AppError::SessionExpired | AppError::CertificateChanged)) => {
                changed();
                notice(e.to_string());
            }
            Err(e) => {
                if report {
                    notice(format!("Sync failed: {e}"));
                }
            }
        }
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Pantry,
    Shopping,
    Recipes,
    Settings,
}

/// Development aid: `LARDER_START_TAB=shopping|recipes|saved|settings` opens
/// the app on that screen ("saved" is the saved-recipes view).
pub fn start_tab() -> String {
    std::env::var("LARDER_START_TAB").unwrap_or_default()
}

/// Why the app could not start, for [`StartupFailure`].
static STARTUP_FAILURE: OnceLock<String> = OnceLock::new();

pub fn fail_to_start(reason: String) {
    let _ = STARTUP_FAILURE.set(reason);
}

/// Shown instead of the app when its storage cannot be opened. It uses no
/// service: there is none.
#[component]
pub fn StartupFailure() -> Element {
    let reason = STARTUP_FAILURE.get().cloned().unwrap_or_default();
    rsx! {
        style { {CSS} }
        main { class: "screen",
            Failure { title: "Larder cannot start", reason }
        }
    }
}

#[component]
fn Failure(title: String, reason: String) -> Element {
    rsx! {
        section { class: "card alert",
            h2 { "{title}" }
            p { "{reason}" }
            p { class: "sub", "Nothing was changed. Close Larder and start it again." }
        }
    }
}

#[component]
pub fn App() -> Element {
    let _ = REV();
    use_hook(|| {
        if let Some(message) = &svc().startup_notice {
            notice(message.clone());
        }
    });
    // A diet that cannot be read is not "no diet": going on would suggest
    // dishes as if the user ate everything.
    let onboarding = svc().settings.needs_onboarding();

    rsx! {
        style { {CSS} }
        match onboarding {
            Ok(true) => rsx! { onboarding::Onboarding {} },
            Ok(false) => rsx! { Shell {} },
            Err(e) => rsx! {
                main { class: "screen",
                    Failure { title: "Larder cannot read its settings", reason: e.to_string() }
                }
            },
        }
        if let Some(message) = NOTICE() {
            div { class: "notice", onclick: move |_| *NOTICE.write() = None,
                span { "{message}" }
                span { class: "notice-close", "✕" }
            }
        }
    }
}

#[component]
fn Shell() -> Element {
    let mut tab = use_signal(|| match start_tab().as_str() {
        "shopping" => Tab::Shopping,
        "recipes" | "saved" => Tab::Recipes,
        "settings" => Tab::Settings,
        _ => Tab::Pantry,
    });

    // Once per launch: today's expiry reminder, and a first sync.
    use_hook(|| {
        // A failed system notification is not worth interrupting the user:
        // the same information is on the Pantry tab.
        #[cfg(target_os = "android")]
        let _ = crate::android::request_permission();
        let _ = svc().reminders.check_and_notify();
        sync_in_background(false);
    });

    // Re-plan background reminders whenever the data changes (edits and
    // syncs bump REV). Without background delivery this does nothing.
    use_effect(|| {
        let _ = REV();
        let _ = svc().reminders.reschedule();
    });

    let _ = REV();
    let lead = svc()
        .settings
        .get()
        .map(|s| s.reminder_lead_days)
        .unwrap_or(3);
    let urgent = svc()
        .pantry
        .needing_attention(lead)
        .map(|v| v.len())
        .unwrap_or(0);

    let tabs = [
        (Tab::Pantry, "Pantry"),
        (Tab::Shopping, "Shopping"),
        (Tab::Recipes, "Recipes"),
        (Tab::Settings, "Settings"),
    ];

    rsx! {
        main { class: "screen",
            match tab() {
                Tab::Pantry => rsx! { pantry::PantryScreen {} },
                Tab::Shopping => rsx! { shopping::ShoppingScreen {} },
                Tab::Recipes => rsx! { recipes::RecipesScreen {} },
                Tab::Settings => rsx! { settings::SettingsScreen {} },
            }
        }
        nav { class: "tabs",
            for (target, label) in tabs {
                button {
                    class: if tab() == target { "tab active" } else { "tab" },
                    onclick: move |_| tab.set(target),
                    "{label}"
                    if target == Tab::Pantry && urgent > 0 {
                        span { class: "badge", "{urgent}" }
                    }
                }
            }
        }
    }
}
