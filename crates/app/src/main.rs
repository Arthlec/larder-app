//! Larder UI (Dioxus) and composition root.
//!
//! This is the only place that knows every layer: it builds the adapters,
//! hands them to the use cases, and starts the UI.

#[cfg(target_os = "android")]
mod android;
mod services;
mod ui;

fn main() {
    match services::Services::build() {
        Ok(services) => {
            services::install(services);
            launch(ui::App);
        }
        Err(e) => {
            // Without storage the app cannot do anything useful. Said in a
            // window: started from a launcher or on a phone, nobody reads
            // the standard error.
            eprintln!("larder: cannot open the database: {e}");
            ui::fail_to_start(e.to_string());
            launch(ui::StartupFailure);
        }
    }
}

#[cfg(feature = "desktop")]
fn launch(app: fn() -> dioxus::prelude::Element) {
    use dioxus::desktop::{Config, LogicalSize, WindowBuilder};
    // A phone-shaped window, without the default application menu.
    let window = WindowBuilder::new()
        .with_title("Larder")
        .with_inner_size(LogicalSize::new(420.0, 800.0));
    dioxus::LaunchBuilder::new()
        .with_cfg(Config::new().with_window(window).with_menu(None))
        .launch(app);
}

#[cfg(not(feature = "desktop"))]
fn launch(app: fn() -> dioxus::prelude::Element) {
    dioxus::launch(app);
}
