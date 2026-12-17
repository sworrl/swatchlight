#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;

mod app;
mod camera;
mod color;
mod config;
mod dev;
mod hotkey;
mod platform;
mod scan;
mod sensor;
mod sound;
mod ui;

fn main() -> eframe::Result<()> {
    platform::become_dpi_aware();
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
