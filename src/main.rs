//! Argus: a desktop app for monitoring remote hosts over SSH.

// Release builds on Windows are GUI apps: no console window alongside.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    gpui_kit::application()
        .with_assets(argus::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            argus::app::init(cx);
            if let Err(error) = argus::app::open_main_window(cx) {
                log::error!("Cannot open the main window: {error}");
                cx.quit();
            }
        });
}
