//! Compares graphics systems: set WGPU_BACKEND to dx12, vulkan, metal or gl.
//! Shows a window for a few seconds while it scrolls a full sheet.

use eframe::{egui, wgpu};
use hexagrid::model::*;
use hexagrid::ui::{Gui, app::App, gpu};
use std::time::Instant;

const FRAMES: u32 = 1500;

struct Bench {
    gui: Gui,
    start: Instant,
    name: String,
    n: u32,
    first: f64,
    run: Instant,
}

impl eframe::App for Bench {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        if self.n == 1 {
            self.first = self.start.elapsed().as_secs_f64() * 1e3;
        }
        // The first frames fill caches.
        if self.n == 100 {
            self.run = Instant::now();
        }
        if self.n == FRAMES {
            let ms = self.run.elapsed().as_secs_f64() * 1e3 / (FRAMES - 100) as f64;
            println!("{}: first picture {:.0} ms, {ms:.2} ms per frame", self.name, self.first);
            self.gui.app.quit = true;
        }
        self.n += 1;
        let id = self.gui.app.active;
        self.gui.app.views.entry(id).or_default().scroll.1 = (self.n * 7) as f64;
        self.gui.show(ui);
        ui.ctx().request_repaint();
    }
}

fn main() -> eframe::Result {
    let start = Instant::now();
    let mut app = App::new(None);
    app.on_sheet(|s| {
        for r in 0..2000 {
            for c in 0..20 {
                s.set_content(Pos::new(r, c), Content::Value(Value::Num((r * 31 + c) as f64)));
            }
        }
    });
    app.saved_rev = app.rev;
    let mut wgpu_options = gpu::config(gpu::attempts()[0], true);
    // Without waiting for the screen, to see the real speed.
    wgpu_options.surface.present_mode = wgpu::PresentMode::AutoNoVsync;
    let viewport = egui::ViewportBuilder::default().with_inner_size([1600.0, 900.0]);
    let o = eframe::NativeOptions { viewport, wgpu_options, ..Default::default() };
    eframe::run_native(
        "HexaGrid benchmark",
        o,
        Box::new(move |cc| {
            let name = gpu::describe(&cc.wgpu_render_state.as_ref().unwrap().adapter.get_info());
            Ok(Box::new(Bench { gui: Gui::new(&cc.egui_ctx, app), start, name, n: 0, first: 0.0, run: start }))
        }),
    )
}
