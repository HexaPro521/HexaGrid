// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use hexagrid::ui::{Gui, app::App};
use std::path::PathBuf;

fn main() -> eframe::Result {
    let data = data_dir();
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
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions { viewport: view, centered: true, ..Default::default() };
    // The standard Quit command would close the app without asking to save.
    // Without that menu, Cmd+Q reaches the app like any other shortcut.
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        options.event_loop_builder = Some(Box::new(|b| {
            b.with_default_menu(false);
        }));
    }
    eframe::run_native("HexaGrid", options, Box::new(|cc| Ok(Box::new(Gui::new(&cc.egui_ctx, app)))))
}

/// Folder for settings and recovery files.
fn data_dir() -> Option<PathBuf> {
    let var = |n| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("APPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))
    };
    Some(base?.join("HexaGrid"))
}
