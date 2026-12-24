//! Colours, fonts and icons.

use crate::model::Rgb;
use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, RichText, Stroke};
use std::sync::Arc;

#[derive(Copy, Clone)]
pub struct Theme {
    pub dark: bool,
    /// Toolbars, headers and tabs.
    pub chrome: Color32,
    pub sheet: Color32,
    pub grid: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub header_on: Color32,
}

const fn c(n: u32) -> Color32 {
    Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

pub const LIGHT: Theme = Theme {
    dark: false,
    chrome: c(0xF2F4F6),
    sheet: c(0xFFFFFF),
    grid: c(0xE1E5E9),
    line: c(0xCBD1D8),
    text: c(0x191919),
    muted: c(0x5C6670),
    accent: c(0xA85F00),
    header_on: c(0xF7DFB8),
};

pub const DARK: Theme = Theme {
    dark: true,
    chrome: c(0x24282D),
    sheet: c(0x191919),
    grid: c(0x303438),
    line: c(0x444A51),
    text: c(0xEFEFEF),
    muted: c(0xA3ABB3),
    accent: c(0xF0A93A),
    header_on: c(0x574018),
};

pub fn get(ctx: &egui::Context) -> Theme {
    if ctx.global_style().visuals.dark_mode { DARK } else { LIGHT }
}

pub fn rgb(c: Rgb) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn luminance(c: Color32) -> f32 {
    let f = |v: u8| (v as f32 / 255.0).powf(2.2);
    0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
}

fn contrast(a: Color32, b: Color32) -> f32 {
    let (x, y) = (luminance(a) + 0.05, luminance(b) + 0.05);
    x.max(y) / x.min(y)
}

/// The wanted text colour, moved toward black or white if it cannot be read.
pub fn readable(want: Option<Rgb>, on: Color32, theme: &Theme) -> Color32 {
    let ink = if luminance(on) > 0.3 { LIGHT.text } else { DARK.text };
    match want {
        None if contrast(theme.text, on) > 4.0 => theme.text,
        None => ink,
        // Leave chosen colours alone on light sheets, as other programs do.
        Some(w) if !theme.dark || contrast(rgb(w), on) >= 3.0 => rgb(w),
        Some(w) => rgb(w).lerp_to_gamma(ink, 0.55),
    }
}

pub fn family(bold: bool, italic: bool) -> FontFamily {
    match (bold, italic) {
        (false, false) => FontFamily::Proportional,
        (true, false) => FontFamily::Name("bold".into()),
        (false, true) => FontFamily::Name("italic".into()),
        (true, true) => FontFamily::Name("bolditalic".into()),
    }
}

/// Shows an icon by its code in the Windows icon font.
pub fn icon(code: char) -> RichText {
    let code = if cfg!(windows) { code } else { bundled_icon(code) };
    RichText::new(code).font(FontId::new(15.0, FontFamily::Name("icons".into())))
}

/// The same picture in the bundled Phosphor font, for other systems.
fn bundled_icon(code: char) -> char {
    match code {
        '\u{E70D}' => '\u{E136}', // caret down
        '\u{E710}' => '\u{E3D4}', // plus
        '\u{E711}' => '\u{E4F6}', // x
        '\u{E71C}' => '\u{E266}', // funnel
        '\u{E721}' => '\u{E30C}', // magnifying glass
        '\u{E738}' => '\u{E32A}', // minus
        '\u{E73E}' => '\u{E182}', // check
        '\u{E749}' => '\u{E3DC}', // printer
        '\u{E74E}' => '\u{E248}', // floppy disk
        '\u{E771}' => '\u{E6F0}', // paint brush
        '\u{E77F}' => '\u{E196}', // clipboard
        '\u{E7A6}' => '\u{E08C}', // arrow right
        '\u{E7A7}' => '\u{E08A}', // arrow left
        '\u{E7E6}' => '\u{EC76}', // highlighter
        '\u{E838}' => '\u{E256}', // folder
        '\u{E8C6}' => '\u{EAE0}', // scissors
        '\u{E8C8}' => '\u{E1CA}', // copy
        '\u{E8CB}' => '\u{E098}', // arrows down and up
        '\u{E8D3}' => '\u{ED34}', // underlined A
        '\u{E8DB}' => '\u{E5C0}', // italic
        '\u{E8DC}' => '\u{E5C4}', // underline
        '\u{E8DD}' => '\u{E5BE}', // bold
        '\u{E8E2}' => '\u{E486}', // align right
        '\u{E8E3}' => '\u{E480}', // align centre
        '\u{E8E4}' => '\u{E484}', // align left
        c => c,
    }
}

/// Shortcut names as this system writes them.
pub fn keys(t: &str) -> String {
    if cfg!(target_os = "macos") { t.replace("Ctrl", "Cmd").replace("Alt+F4", "Cmd+Q").replace("Alt", "Option") } else { t.to_string() }
}

/// Font files in the order regular, bold, italic, bold italic, icons.
#[cfg(windows)]
fn font_files() -> [Option<FontData>; 5] {
    let dir = std::env::var("WINDIR").unwrap_or("C:\\Windows".into()) + "\\Fonts\\";
    let icons = if std::path::Path::new(&format!("{dir}SegoeIcons.ttf")).exists() { "SegoeIcons.ttf" } else { "segmdl2.ttf" };
    ["segoeui.ttf", "segoeuib.ttf", "segoeuii.ttf", "segoeuiz.ttf", icons]
        .map(|f| std::fs::read(format!("{dir}{f}")).ok().map(FontData::from_owned))
}

#[cfg(not(windows))]
fn font_files() -> [Option<FontData>; 5] {
    [
        &include_bytes!("../../assets/fonts/LiberationSans-Regular.ttf")[..],
        &include_bytes!("../../assets/fonts/LiberationSans-Bold.ttf")[..],
        &include_bytes!("../../assets/fonts/LiberationSans-Italic.ttf")[..],
        &include_bytes!("../../assets/fonts/LiberationSans-BoldItalic.ttf")[..],
        &include_bytes!("../../assets/fonts/Phosphor.ttf")[..],
    ]
    .map(|b| Some(FontData::from_static(b)))
}

pub fn setup(ctx: &egui::Context) {
    let mut f = FontDefinitions::default();
    let base = f.families[&FontFamily::Proportional].clone();
    for (name, data) in ["regular", "bold", "italic", "bolditalic", "icons"].into_iter().zip(font_files()) {
        let mut list = base.clone();
        if let Some(d) = data {
            f.font_data.insert(name.into(), Arc::new(d));
            list.insert(0, name.into());
        }
        let fam = if name == "regular" { FontFamily::Proportional } else { FontFamily::Name(name.into()) };
        f.families.insert(fam, list);
    }
    ctx.set_fonts(f);
    for (theme, t) in [(egui::Theme::Light, LIGHT), (egui::Theme::Dark, DARK)] {
        ctx.style_mut_of(theme, |s| {
            let v = &mut s.visuals;
            v.panel_fill = t.chrome;
            v.window_fill = if t.dark { c(0x2B3036) } else { t.sheet };
            v.extreme_bg_color = t.sheet;
            v.window_stroke = Stroke::new(1.0, t.line);
            v.window_corner_radius = CornerRadius::same(8);
            v.menu_corner_radius = CornerRadius::same(6);
            v.hyperlink_color = t.accent;
            v.selection.bg_fill = t.header_on;
            v.selection.stroke = Stroke::new(1.0, t.text);
            v.override_text_color = None;
            for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
                w.corner_radius = CornerRadius::same(4);
                w.expansion = 0.0;
                w.fg_stroke = Stroke::new(1.0, t.text);
            }
            v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, t.line);
            v.widgets.inactive.bg_stroke = Stroke::new(1.0, t.line);
            v.widgets.inactive.weak_bg_fill = if t.dark { c(0x363C43) } else { c(0xE4E8EC) };
            v.widgets.inactive.bg_fill = v.widgets.inactive.weak_bg_fill;
            let hover = if t.dark { c(0x424951) } else { c(0xD8DDE3) };
            for w in [&mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
                w.weak_bg_fill = hover;
                w.bg_fill = hover;
                w.bg_stroke = Stroke::NONE;
            }
            s.spacing.button_padding = egui::vec2(7.0, 4.0);
            s.spacing.item_spacing = egui::vec2(6.0, 6.0);
            s.spacing.interact_size.y = 26.0;
            for (_, id) in s.text_styles.iter_mut() {
                id.size = id.size.max(13.0);
            }
        });
    }
}

/// Names a control for screen readers.
pub trait Named {
    fn named(self, name: &str) -> Self;
}

impl Named for egui::Response {
    fn named(self, name: &str) -> Self {
        self.ctx.accesskit_node_builder(self.id, |n| n.set_label(name));
        self
    }
}
