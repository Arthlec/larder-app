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
            launch();
        }
        Err(e) => {
            // Without storage the app cannot do anything useful.
            eprintln!("larder: cannot open the database: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(feature = "desktop")]
fn launch() {
    use dioxus::desktop::{Config, LogicalSize, WindowBuilder};
    // A phone-shaped window, without the default application menu.
    let window = WindowBuilder::new()
        .with_title("Larder")
        .with_inner_size(LogicalSize::new(420.0, 800.0));
    dioxus::LaunchBuilder::new()
        .with_cfg(Config::new().with_window(window).with_menu(None))
        .launch(ui::App);
}

#[cfg(not(feature = "desktop"))]
fn launch() {
    dioxus::launch(ui::App);
}
