//! PulseDeck — binario principale.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // niente console in release

mod app;
mod theme;
mod widgets;

fn main() -> eframe::Result {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info,wgpu_hal=off,wgpu_core=warn,egui_wgpu=warn")).init();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("PulseDeck")
            .with_inner_size([1100.0, 640.0])
            .with_min_inner_size([720.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native("PulseDeck", options, Box::new(|cc| Ok(Box::new(app::PulseDeckApp::new(cc)))))
}
