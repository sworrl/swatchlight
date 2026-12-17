#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;

mod app;
mod camera;
mod color;
mod config;
mod dev;
mod hotkey;
mod infrared;
mod platform;
mod scan;
mod sensor;
mod sound;
mod ui;

fn main() -> eframe::Result<()> {
    platform::become_dpi_aware();
    match platform::acquire_single_instance() {
        platform::SingleInstance::Owner(handle) => {
            // Kept for the lifetime of the process; Windows releases it on exit.
            let _instance_handle = handle;
        }
        platform::SingleInstance::AlreadyRunning => {
            // A second launch (Start Menu, pinned shortcut, etc.) just reveals
            // the running instance instead of opening another camera/hotkey.
            platform::signal_existing_instance();
            return Ok(());
        }
    }
    let state = config::AppState::load();
    let icon = platform::load_icon();

    let viewport = egui::ViewportBuilder::default()
        .with_title("Swatchlight")
        .with_decorations(false)
        .with_fullscreen(true)
        .with_icon(icon)
        .with_min_inner_size([760.0, 560.0]);

    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        vsync: true,
        ..Default::default()
    };

    eframe::run_native(
        "Swatchlight",
        options,
        Box::new(move |cc| Ok(Box::new(app::SwatchlightApp::new(cc, state)))),
    )
}
