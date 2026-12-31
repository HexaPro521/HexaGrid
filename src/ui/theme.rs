//! Colours, fonts and icons.

use crate::model::Rgb;
use eframe::egui::{self, Color32, FontData, FontFamily, FontId, RichText};
use hexa_ui::{GRID, Palette};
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

/// The colours all Hexa apps share, under the names used here.
const fn theme(p: Palette, grid: u8) -> Theme {
    Theme {
        dark: p.dark,
        chrome: p.panel,
        sheet: p.bg,
        grid: Color32::from_gray(grid),
        line: p.line,
        text: p.text,
        muted: p.dim,
        accent: p.accent,
        header_on: p.select,
    }
}
/// Tiny charts in cells, for Excel. In the window they have the accent colour.
pub const SPARK: Rgb = [0x2E, 0x8B, 0x57];
pub const LIGHT: Theme = theme(Palette::light(&GRID), 0xE2);
pub const DARK: Theme = theme(Palette::dark(&GRID), 0x32);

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

/// The fonts of cells. Outside Windows they are as wide as Arial, so that columns fit as in other programs.
pub fn cell_family(bold: bool, italic: bool) -> FontFamily {
    match (bold, italic) {
        (false, false) => FontFamily::Name("cell".into()),
        (true, false) => FontFamily::Name("cellbold".into()),
        _ => family(bold, italic),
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

pub fn on_mac() -> bool {
    #[cfg(target_arch = "wasm32")]
    return super::web::on_mac();
    #[cfg(not(target_arch = "wasm32"))]
    cfg!(target_os = "macos")
}

/// Shortcut names as this system writes them.
pub fn keys(t: &str) -> String {
    if on_mac() { t.replace("Ctrl", "Cmd").replace("Alt+F4", "Cmd+Q").replace("Alt", "Option") } else { t.to_string() }
}

/// Font files for cells in the order regular, bold, italic, bold italic, and for icons.
#[cfg(windows)]
fn font_files() -> [Option<FontData>; 5] {
    let dir = std::env::var("WINDIR").unwrap_or("C:\\Windows".into()) + "\\Fonts\\";
    let read = |f| std::fs::read(format!("{dir}{f}")).ok().map(FontData::from_owned);
    // The others are those of the interface.
    [None, None, read("segoeuii.ttf"), read("segoeuiz.ttf"), None]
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
    let mut f = hexa_ui::fonts();
    let bold = FontFamily::Name(hexa_ui::BOLD.into());
    let names = [("cell", FontFamily::Proportional), ("cellbold", bold.clone()), ("italic", FontFamily::Proportional), ("bolditalic", bold), (hexa_ui::ICONS, FontFamily::Name(hexa_ui::ICONS.into()))];
    for ((name, base), data) in names.into_iter().zip(font_files()) {
        let mut list = f.families[&base].clone();
        if let Some(d) = data {
            let key = format!("grid-{name}");
            f.font_data.insert(key.clone(), Arc::new(d));
            list.insert(0, key);
        }
        f.families.insert(FontFamily::Name(name.into()), list);
    }
    ctx.set_fonts(f);
    hexa_ui::install(ctx, &GRID);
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
