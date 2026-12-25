//! Animations. All of them are short, and none delays input: the app's state
//! changes at once, and only the picture catches up.

use super::charts::Data;
use crate::model::{Range, SheetId};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

/// Time in which a glide covers most of its way.
const GLIDE: f64 = 0.035;
const CHART: f64 = 0.4;
const DIALOG: f64 = 0.16;
const TOAST: f64 = 0.25;

#[derive(Default)]
pub struct Motion {
    /// Animations are on.
    pub on: bool,
    /// Something still moves, so another picture is needed.
    pub busy: bool,
    selection: Option<(SheetId, Range)>,
    /// How far the drawn outline is behind: left, top, right, bottom, unzoomed.
    pub outline: [f64; 4],
    /// How far the drawn sheet is behind the scroll position.
    pub scroll: (f64, f64),
    sheet: Option<SheetId>,
    dialog: Option<(usize, f64)>,
    charts: HashMap<(SheetId, u64), ChartMotion>,
}

struct ChartMotion {
    from: Vec<Vec<Option<f64>>>,
    to: Vec<Vec<Option<f64>>>,
    start: f64,
    first: bool,
}

/// Fast at first, then slowing down.
pub fn ease(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

impl Motion {
    /// Starts a picture. `dt` is the time since the last one.
    pub fn begin(&mut self, on: bool, dt: f64, sheet: SheetId) {
        self.on = on;
        // After a pause, the first step is as long as any other.
        let keep = if on { (-dt.min(0.05) / GLIDE).exp() } else { 0.0 };
        if self.sheet != Some(sheet) {
            self.sheet = Some(sheet);
            (self.outline, self.scroll) = ([0.0; 4], (0.0, 0.0));
        }
        let mut busy = false;
        for v in self.outline.iter_mut().chain([&mut self.scroll.0, &mut self.scroll.1]) {
            *v *= keep;
            if v.abs() < 0.4 {
                *v = 0.0;
            }
            busy |= *v != 0.0;
        }
        self.busy = busy;
    }

    /// The sheet jumped from one scroll position to another. Long jumps only
    /// glide over their last part.
    pub fn scrolled(&mut self, from: (f64, f64), to: (f64, f64), view: (f64, f64)) {
        if !self.on {
            return;
        }
        let part = |lag: f64, d: f64, view: f64| (lag + d).clamp(-view * 0.4, view * 0.4);
        self.scroll = (part(self.scroll.0, from.0 - to.0, view.0), part(self.scroll.1, from.1 - to.1, view.1));
        self.busy |= self.scroll != (0.0, 0.0);
    }

    /// Lets the outline glide when another range is selected.
    pub fn select(&mut self, sheet: SheetId, sel: Range, place: impl Fn(Range) -> [f64; 4]) {
        let old = self.selection.replace((sheet, sel));
        let Some((s, old)) = old.filter(|o| *o != (sheet, sel) && self.on) else { return };
        if s != sheet {
            return;
        }
        let (a, b) = (place(old), place(sel));
        for i in 0..4 {
            let d = self.outline[i] + a[i] - b[i];
            // Edges that come from far away, or whole rows and columns, just appear.
            self.outline[i] = if d.abs() < 1500.0 { d } else { 0.0 };
        }
        self.busy = true;
    }

    /// How far a dialog has opened, from 0 to 1. `None` when none is open.
    pub fn dialog(&mut self, kind: Option<usize>, now: f64) -> f32 {
        let Some(k) = kind else {
            self.dialog = None;
            return 1.0;
        };
        if self.dialog.is_none_or(|d| d.0 != k) {
            self.dialog = Some((k, now));
        }
        let t = (now - self.dialog.map_or(now, |d| d.1)) / DIALOG;
        if !self.on || t >= 1.0 {
            return 1.0;
        }
        self.busy = true;
        ease(t) as f32
    }

    /// Visibility of the message in the status bar that ends at `end`.
    pub fn toast(&mut self, now: f64, end: f64, length: f64) -> f32 {
        if !self.on {
            return 1.0;
        }
        let t = ((now - (end - length)) / TOAST).min((end - now) / TOAST).clamp(0.0, 1.0);
        self.busy |= t < 1.0;
        t as f32
    }

    /// Lets a chart grow in, and lets its marks move when values change.
    pub fn chart(&mut self, key: (SheetId, u64), d: &mut Data, now: f64) {
        let to: Vec<Vec<Option<f64>>> = d.series.iter().map(|s| s.1.clone()).collect();
        let m = self.charts.entry(key).or_insert_with(|| ChartMotion {
            from: vec![],
            to: to.clone(),
            start: if self.on { now } else { f64::MIN },
            first: true,
        });
        if m.to != to {
            m.from = m.at(now);
            m.to = to;
            m.start = now;
            m.first = false;
        }
        if !self.on {
            m.start = f64::MIN;
        }
        if now - m.start < CHART {
            d.drawn = m.at(now);
            d.grown = if m.first { ease((now - m.start) / CHART) as f32 } else { 1.0 };
            self.busy = true;
        }
    }

    /// Another workbook is open.
    pub fn reset(&mut self) {
        *self = Motion { on: self.on, ..Default::default() };
    }
}

impl ChartMotion {
    /// The values between the old and the new ones. New marks start at zero.
    fn at(&self, now: f64) -> Vec<Vec<Option<f64>>> {
        let t = ease((now - self.start) / CHART);
        let old = |k: usize, i: usize| self.from.get(k).and_then(|s| s.get(i).copied().flatten()).unwrap_or(0.0);
        let mix = |k: usize, i: usize, v: f64| if t >= 1.0 { v } else { old(k, i) + (v - old(k, i)) * t };
        self.to.iter().enumerate().map(|(k, s)| s.iter().enumerate().map(|(i, v)| v.map(|v| mix(k, i, v))).collect()).collect()
    }
}

static REDUCED: AtomicBool = AtomicBool::new(false);

/// The system asks for less motion.
pub fn reduced() -> bool {
    REDUCED.load(Ordering::Relaxed)
}

/// Reads the system's setting once, when the program starts.
pub fn detect() {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn SystemParametersInfoW(action: u32, param: u32, value: *mut std::ffi::c_void, flags: u32) -> i32;
        }
        const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
        let mut on = 1i32;
        // SAFETY: this action writes one BOOL, which is an i32.
        let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
        REDUCED.store(ok != 0 && on == 0, Ordering::Relaxed);
    }
    #[cfg(target_arch = "wasm32")]
    REDUCED.store(super::web::less_motion(), Ordering::Relaxed);
    // These ask another program, which must not hold up the start.
    #[cfg(not(any(windows, target_arch = "wasm32")))]
    std::thread::spawn(|| {
        let (cmd, args, yes): (&str, &[&str], &str) = if cfg!(target_os = "macos") {
            ("defaults", &["read", "com.apple.universalaccess", "reduceMotion"], "1")
        } else {
            ("gsettings", &["get", "org.gnome.desktop.interface", "enable-animations"], "false")
        };
        if let Ok(o) = std::process::Command::new(cmd).args(args).output() {
            REDUCED.store(String::from_utf8_lossy(&o.stdout).trim() == yes, Ordering::Relaxed);
        }
    });
}
