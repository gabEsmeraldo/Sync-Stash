#![cfg_attr(windows, windows_subsystem = "windows")]

mod core;
mod i18n;
mod ui;

use gpui::Application;

fn main() {
    let background = std::env::args().any(|a| a == "--background");
    if !core::instance::claim(!background) {
        return;
    }
    tracing_subscriber::fmt().with_env_filter("stash=info").init();
    let settings = core::config::Settings::load();
    i18n::init(&settings.language);

    let engine = match core::engine::start(settings.clone()) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("Stash failed to start: {e:#}");
            std::process::exit(1);
        }
    };

    let app = Application::new();
    app.on_reopen(ui::app::reopen);
    app.run(move |cx| {
        ui::text_input::bind_keys(cx);
        ui::app::run_app(cx, engine, settings, background);
    });
}
