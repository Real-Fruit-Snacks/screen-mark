//! RFS Cyclorama Dawn v3.3.0 palette (LX 263 dark / LX 512 light, accent Beacon Orange) and the
//! process-global active mode. Source of truth: Real-Fruit-Snacks/rfs-brand.
//! Every rendered surface reads its colors through these accessors so a
//! single `set_mode` call re-themes the whole app.

use std::sync::atomic::{AtomicU8, Ordering};

type Rgb = (u8, u8, u8);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThemeMode {
    Dark,
    Light,
}

static ACTIVE: AtomicU8 = AtomicU8::new(0); // 0 = Dark, 1 = Light

pub fn set_mode(mode: ThemeMode) {
    let v = match mode {
        ThemeMode::Dark => 0,
        ThemeMode::Light => 1,
    };
    ACTIVE.store(v, Ordering::Relaxed);
}

pub fn mode() -> ThemeMode {
    if ACTIVE.load(Ordering::Relaxed) == 1 {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    }
}

struct Palette {
    bg_0: Rgb,
    bg_1: Rgb,
    bg_2: Rgb,
    bg_3: Rgb,
    bg_4: Rgb,
    border: Rgb,
    border_strong: Rgb,
    text_normal: Rgb,
    text_soft: Rgb,
    text_muted: Rgb,
    text_faint: Rgb,
    text_on_accent: Rgb,
    accent: Rgb,
    accent_alt: Rgb,
    selection: Rgb,
    signal: Rgb,
    steel: Rgb,
    beacon: Rgb,
    beacon_fill: Rgb,
    warm: Rgb,
    red: Rgb,
    orange: Rgb,
    violet: Rgb,
}

// Cyclorama Dawn LX 263 Dark (default). bg_3/bg_4 are one-step derivations
// of the rfs-brand v3.3.0 surface ramp; everything else is verbatim.
const DARK: Palette = Palette {
    bg_0: (0x05, 0x05, 0x07),
    bg_1: (0x0c, 0x0c, 0x10),
    bg_2: (0x14, 0x14, 0x1a),
    bg_3: (0x1e, 0x1e, 0x25),
    bg_4: (0x29, 0x29, 0x32),
    border: (0x27, 0x27, 0x2e),
    border_strong: (0x62, 0x64, 0x6d),
    text_normal: (0xf4, 0xf5, 0xf8),
    text_soft: (0xd3, 0xd4, 0xdb),
    text_muted: (0xb3, 0xb5, 0xc0),
    text_faint: (0x90, 0x92, 0x9f),
    text_on_accent: (0x05, 0x05, 0x07),
    accent: (0xff, 0x92, 0x54),
    accent_alt: (0xff, 0xc2, 0x47),
    selection: (0x74, 0xb8, 0xe8),
    signal: (0x3d, 0xdc, 0x97),
    steel: (0x1f, 0x54, 0x7a),
    beacon: (0xf0, 0x6e, 0x2b),
    beacon_fill: (0xbd, 0x48, 0x11),
    warm: (0xff, 0xc2, 0x47),
    red: (0xff, 0x5c, 0x6c),
    orange: (0xff, 0xc2, 0x47),
    violet: (0xb7, 0x8c, 0xff),
};

// Cyclorama Dawn LX 512 Light.
const LIGHT: Palette = Palette {
    bg_0: (0xf5, 0xf7, 0xf9),
    bg_1: (0xff, 0xff, 0xff),
    bg_2: (0xe3, 0xe8, 0xee),
    bg_3: (0xdb, 0xe1, 0xe8),
    bg_4: (0xcf, 0xd6, 0xdf),
    border: (0xcf, 0xd5, 0xdc),
    border_strong: (0x6e, 0x76, 0x82),
    text_normal: (0x0d, 0x10, 0x16),
    text_soft: (0x30, 0x35, 0x3e),
    text_muted: (0x47, 0x4d, 0x59),
    text_faint: (0x60, 0x68, 0x75),
    text_on_accent: (0xff, 0xff, 0xff),
    accent: (0xad, 0x3d, 0x0a),
    accent_alt: (0x88, 0x58, 0x00),
    selection: (0x16, 0x46, 0x69),
    signal: (0x12, 0x72, 0x47),
    steel: (0x16, 0x46, 0x69),
    beacon: (0xad, 0x3d, 0x0a),
    beacon_fill: (0xad, 0x3d, 0x0a),
    warm: (0x88, 0x58, 0x00),
    red: (0xb9, 0x1c, 0x2e),
    orange: (0x88, 0x58, 0x00),
    violet: (0x73, 0x57, 0xb8),
};

fn active() -> &'static Palette {
    match mode() {
        ThemeMode::Dark => &DARK,
        ThemeMode::Light => &LIGHT,
    }
}

macro_rules! token {
    ($name:ident) => {
        pub fn $name() -> Rgb {
            active().$name
        }
    };
}
token!(bg_0);
token!(bg_1);
token!(bg_2);
token!(bg_3);
token!(bg_4);
token!(border);
token!(border_strong);
token!(text_normal);
token!(text_soft);
token!(text_muted);
token!(text_faint);
token!(text_on_accent);
token!(accent);
token!(accent_alt);
token!(selection);
token!(signal);

/// Selected labels use the same ink as primary actions in both themes.
pub fn on_selection() -> Rgb {
    text_on_accent()
}
token!(steel);
token!(beacon);
token!(beacon_fill);
token!(warm);
token!(red);
token!(orange);
token!(violet);

/// Ink colour for white-on-gradient primary CTAs (WCAG AA+ on both `steel()`
/// and `beacon_fill()` in Dark and Light modes).
pub const CTA_INK: Rgb = (0xff, 0xff, 0xff);

// Tiny-skia mixes stops in RGB. Sample the straight Oklab segment every
// eighth of its length so the native horizon follows the web palette.
fn horizon_samples() -> [Rgb; 7] {
    match mode() {
        ThemeMode::Dark => [
            (66, 91, 117),
            (94, 96, 112),
            (119, 101, 106),
            (143, 105, 99),
            (168, 108, 90),
            (192, 109, 79),
            (216, 110, 65),
        ],
        ThemeMode::Light => [
            (51, 72, 98),
            (72, 74, 91),
            (90, 75, 83),
            (107, 74, 74),
            (124, 73, 65),
            (141, 71, 53),
            (157, 67, 38),
        ],
    }
}

/// Draw the 2px Cyclorama Dawn horizon rule (Steel 0%..35% -> Beacon 100%).
pub fn draw_horizon_rule(pixmap: &mut tiny_skia::Pixmap, x: f32, y: f32, w: f32, h: f32) {
    let Some(rect) = tiny_skia::Rect::from_xywh(x, y, w, h) else {
        return;
    };
    let mut stops = Vec::with_capacity(10);
    stops.push(tiny_skia::GradientStop::new(0., skia(steel(), 1.)));
    stops.push(tiny_skia::GradientStop::new(0.35, skia(steel(), 1.)));
    for (i, rgb) in horizon_samples().into_iter().enumerate() {
        let offset = 0.35 + 0.65 * (i + 1) as f32 / 8.;
        stops.push(tiny_skia::GradientStop::new(offset, skia(rgb, 1.)));
    }
    stops.push(tiny_skia::GradientStop::new(1., skia(beacon(), 1.)));
    let Some(shader) = tiny_skia::LinearGradient::new(
        tiny_skia::Point::from_xy(x, y),
        tiny_skia::Point::from_xy(x + w, y),
        stops,
        tiny_skia::SpreadMode::Pad,
        tiny_skia::Transform::identity(),
    ) else {
        return;
    };
    let paint = tiny_skia::Paint {
        shader,
        anti_alias: false,
        ..tiny_skia::Paint::default()
    };
    pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
}

/// Fill a primary CTA rectangle with the Cyclorama Dawn Steel -> Beacon
/// gradient (`steel()` -> `beacon_fill()`).
pub fn fill_cta_gradient(pixmap: &mut tiny_skia::Pixmap, x: f32, y: f32, w: f32, h: f32) {
    let Some(rect) = tiny_skia::Rect::from_xywh(x, y, w, h) else {
        return;
    };
    let stops = vec![
        tiny_skia::GradientStop::new(0.0, skia(steel(), 1.0)),
        tiny_skia::GradientStop::new(1.0, skia(beacon_fill(), 1.0)),
    ];
    let Some(shader) = tiny_skia::LinearGradient::new(
        tiny_skia::Point::from_xy(x, y),
        tiny_skia::Point::from_xy(x + w, y),
        stops,
        tiny_skia::SpreadMode::Pad,
        tiny_skia::Transform::identity(),
    ) else {
        return;
    };
    let paint = tiny_skia::Paint {
        shader,
        anti_alias: false,
        ..tiny_skia::Paint::default()
    };
    pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
}

/// Sync the OS titlebar / frame chrome with the active Cyclorama Dawn mode.
/// On Windows 11 (and dark mode on Windows 10 1903+), this updates the DWM
/// immersive dark mode flag plus caption, title text, and frame border colours.
#[cfg(target_os = "windows")]
pub fn apply_window_chrome(window: &winit::window::Window) {
    use windows::core::BOOL;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
    };
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    fn colorref((r, g, b): Rgb) -> u32 {
        (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
    }

    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(win32.hwnd.get() as *mut core::ffi::c_void);
    let dark = BOOL::from(mode() == ThemeMode::Dark);
    let caption = colorref(bg_0());
    let text = colorref(text_normal());
    let border_col = colorref(border());

    // SAFETY: `window` is alive, so its handle is too. Each value lives until its call returns and
    // is as large as the call is told.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const BOOL as *const _,
            std::mem::size_of::<BOOL>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            &caption as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR,
            &text as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border_col as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

#[cfg(not(target_os = "windows"))]
pub fn apply_window_chrome(_window: &winit::window::Window) {}

/// Convert a token to a `tiny_skia::Color` at the given alpha (0.0..=1.0).
pub fn skia(rgb: Rgb, alpha: f32) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba(
        rgb.0 as f32 / 255.0,
        rgb.1 as f32 / 255.0,
        rgb.2 as f32 / 255.0,
        alpha,
    )
    .unwrap_or(tiny_skia::Color::WHITE)
}

/// Convert a token to the crate's own `geometry::Color` at the given alpha.
pub fn gcolor(rgb: Rgb, alpha: f32) -> crate::geometry::Color {
    crate::geometry::Color::new(
        rgb.0 as f32 / 255.0,
        rgb.1 as f32 / 255.0,
        rgb.2 as f32 / 255.0,
        alpha,
    )
}

/// Lowercase `#rrggbb` string (for the SVG icon renderer).
pub fn hex(rgb: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb.0, rgb.1, rgb.2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_and_light_differ_and_match_spec() {
        set_mode(ThemeMode::Dark);
        assert_eq!(accent(), (0xff, 0x92, 0x54));
        assert_eq!(bg_0(), (0x05, 0x05, 0x07));
        assert_eq!(text_normal(), (0xf4, 0xf5, 0xf8));

        set_mode(ThemeMode::Light);
        assert_eq!(accent(), (0xad, 0x3d, 0x0a));
        assert_eq!(bg_0(), (0xf5, 0xf7, 0xf9));
        assert_eq!(text_normal(), (0x0d, 0x10, 0x16));

        set_mode(ThemeMode::Dark);
    }

    #[test]
    fn hex_formats_lowercase_six_digits() {
        assert_eq!(hex((0xff, 0x92, 0x54)), "#ff9254");
    }

    #[test]
    fn skia_applies_alpha() {
        let c = skia((0xff, 0x00, 0x00), 0.5);
        assert!((c.red() - 1.0).abs() < 0.01);
        assert!((c.alpha() - 0.5).abs() < 0.01);
    }
}
