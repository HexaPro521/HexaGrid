//! The desktop user interface.

pub mod app;
pub mod charts;
pub mod dialogs;
pub mod editor;
#[cfg(not(target_arch = "wasm32"))]
pub mod gpu;
pub mod grid;
pub mod keys;
pub mod motion;
pub mod panels;
#[cfg(not(target_arch = "wasm32"))]
pub mod recovery;
pub mod theme;
#[cfg(target_arch = "wasm32")]
pub mod web;

use app::{App, Next};
use eframe::egui::{self, Frame, Id, Margin, Panel, ViewportCommand};

pub struct Gui {
    pub app: App,
    title: String,
    dark: Option<Option<bool>>,
}

impl Gui {
    pub fn new(ctx: &egui::Context, app: App) -> Gui {
        theme::setup(ctx);
        hexa_ui::motion(ctx, app.animated());
        // The sheet has its own zoom, so the window does not scale with it.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        Gui { app, title: String::new(), dark: None }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let app = &mut self.app;
        app.now = ctx.input(|i| i.time);
        let on = app.animated();
        // Menus, tooltips and hover effects follow the same switch.
        if (ctx.global_style().animation_time > 0.0) != on {
            hexa_ui::motion(&ctx, on);
        }
        app.motion.begin(on, ctx.input(|i| i.stable_dt) as f64, app.active);
        if self.dark != Some(app.settings.dark) {
            self.dark = Some(app.settings.dark);
            ctx.set_theme(match app.settings.dark {
                None => egui::ThemePreference::System,
                Some(true) => egui::ThemePreference::Dark,
                Some(false) => egui::ThemePreference::Light,
            });
        }
        if ctx.input(|i| i.viewport().close_requested()) && !app.quit {
            if app.dirty() || app.edit.is_some() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                app.guard(Next::Quit);
            } else {
                app.quit = true;
            }
        }
        #[cfg(target_arch = "wasm32")]
        web::update(app, &ctx);
        #[cfg(not(target_arch = "wasm32"))]
        let files = ctx.input(|i| i.raw.dropped_files.clone());
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(f) = files.first() {
            app.guard(Next::Open(Some(f.path().to_path_buf())));
        }
        if let Some((_, end)) = &app.toast {
            if app.now > *end {
                app.toast = None;
            } else {
                let left = (*end - app.now) as f32;
                ctx.request_repaint_after_secs(if left > 0.25 && app.motion.on { left - 0.25 } else { left + 0.05 });
            }
        }
        app.autosave();
        if app.dirty() && app.recovery.is_some() {
            ctx.request_repaint_after_secs(10.0);
        }

        let own = [Id::unique("grid"), Id::unique(("editor", false)), Id::unique(("editor", true))];
        let free = ctx.memory(|m| m.focused()).is_none_or(|f| own.contains(&f));
        let popup = egui::Popup::is_any_open(&ctx);
        if free && !popup && app.dialog.is_none() && app.rename.is_none() {
            if app.edit.is_some() {
                editor::keys(app, &ctx);
            }
            if app.edit.is_none() && app.dialog.is_none() {
                keys::shift_space(app, &ctx);
                keys::run(app, &ctx);
            }
        }

        let bar = |x: i8, y: i8| Frame::new().inner_margin(Margin::symmetric(x, y)).fill(theme::get(&ctx).chrome);
        hexa_ui::follow_touch(&ctx);
        hexa_ui::strip(ui, &hexa_ui::GRID);
        Panel::top("menu").frame(bar(6, 2)).show(ui, |ui| hexa_ui::swipe(ui, "menu", |ui| panels::menu(app, ui)));
        if hexa_ui::narrow(&ctx) {
            Panel::top("tools").frame(bar(6, 3)).show(ui, |ui| hexa_ui::swipe(ui, "tools", |ui| panels::toolbar(app, ui, false)));
        } else {
            Panel::top("tools").frame(bar(6, 3)).show(ui, |ui| panels::toolbar(app, ui, true));
        }
        let h = panels::formula_height(app, ui);
        Panel::top("formula").frame(bar(0, 0)).exact_size(h).show(ui, |ui| panels::formula_bar(app, ui));
        Panel::bottom("status").frame(bar(8, 0)).exact_size(28.0).show(ui, |ui| panels::status(app, ui));
        Panel::bottom("tabs").frame(bar(4, 0)).exact_size(32.0).show(ui, |ui| panels::tabs(app, ui));
        egui::CentralPanel::no_frame().show(ui, |ui| grid::show(app, ui));
        dialogs::show(app, &ctx);
        #[cfg(target_arch = "wasm32")]
        web::can_go_back(!app.dialog.is_none() || app.edit.is_some() || egui::Popup::is_any_open(&ctx));
        #[cfg(target_arch = "wasm32")]
        if std::mem::take(&mut app.pick) {
            web::pick(&ctx);
        }

        // An open entry gets the keyboard back when nothing else has it.
        if let Some(e) = &mut app.edit
            && app.dialog.is_none()
            && !popup
            && ctx.memory(|m| m.focused()).is_none_or(|f| f == own[0])
        {
            e.focus = true;
            e.set_caret = Some(e.caret);
            ctx.request_repaint();
        }
        let t = app.title();
        if t != self.title {
            #[cfg(target_arch = "wasm32")]
            web::state(&t, app.dirty());
            ctx.send_viewport_cmd(ViewportCommand::Title(t.clone()));
            self.title = t;
        }
        if app.motion.busy {
            ctx.request_repaint();
        }
        if app.quit {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

impl eframe::App for Gui {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}
