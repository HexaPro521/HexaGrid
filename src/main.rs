// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use hexagrid::ui::{Gui, app::App};
use std::path::PathBuf;

fn main() -> eframe::Result {
    let data = std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("HexaGrid"));
    let mut app = App::new(data);
    if let Some(f) = std::env::args_os().nth(1) {
        app.open(&PathBuf::from(f));
    }
    let mut view = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([760.0, 480.0])
        .with_title("HexaGrid")
        .with_drag_and_drop(true);
    if let Ok(i) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")) {
        view = view.with_icon(i);
    }
    let options = eframe::NativeOptions { viewport: view, centered: true, ..Default::default() };
    eframe::run_native("HexaGrid", options, Box::new(|cc| Ok(Box::new(Gui::new(&cc.egui_ctx, app)))))
}
