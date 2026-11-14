//! Larder UI (Dioxus) and composition root.
//!
//! This is the only place that knows every layer: it builds the adapters,
//! hands them to the use cases, and starts the UI.

mod services;
mod ui;

fn main() {
    match services::Services::build() {
        Ok(services) => {
            services::install(services);
            dioxus::launch(ui::App);
        }
        Err(e) => {
            // Without storage the app cannot do anything useful.
            eprintln!("larder: cannot open the database: {e}");
            std::process::exit(1);
        }
    }
}
