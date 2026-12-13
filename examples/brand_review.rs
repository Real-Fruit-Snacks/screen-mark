//! Render both themes without capturing the desktop or reading real history.
//! Run from the project root with `cargo run --example brand_review`.
use screen_mark::{
    capture::CapturedScreen,
    config::Config,
    history_ui::HistoryView,
    overlay::selection::Selection,
    renderer,
    settings_ui::{SettingsView, Tab},
    state::OverlayState,
    theme::{self, ThemeMode},
    toast,
    tools::ToolKind,
};
fn main() {
    let home = std::env::current_dir().unwrap().join("target/review-home");
    std::fs::create_dir_all(home.join("history")).unwrap();
    std::env::set_var("SCREEN_MARK_HOME", &home);
    for (i, mode) in [ThemeMode::Dark, ThemeMode::Light].into_iter().enumerate() {
        let name = if i == 0 { "dark" } else { "light" };
        let mut cfg = Config::default();
        cfg.general.theme = name.to_string();
        theme::set_mode(mode);
        let mut settings = SettingsView::new(cfg, Default::default());
        for tab in [Tab::General, Tab::Capture, Tab::Keys, Tab::Toolbar] {
            settings.tab = tab;
            settings
                .render()
                .save_png(format!("target/review-{name}-{tab:?}.png"))
                .unwrap();
        }
        let path = format!("docs/assets/afterglow-{name}-static.png");
        std::fs::copy(
            &path,
            home.join(format!("history/screen-mark_2026-12-13_12000{i}.png")),
        )
        .unwrap();
        HistoryView::new()
            .render()
            .save_png(format!("target/review-{name}-history.png"))
            .unwrap();
        let img = image::open(path)
            .unwrap()
            .resize_exact(1140, 420, image::imageops::FilterType::Triangle)
            .into_rgba8();
        let mut state = OverlayState::new(
            CapturedScreen {
                pixels: img.into_raw(),
                width: 1140,
                height: 420,
                x_offset: 0,
                y_offset: 0,
                scale_factor: 1.0,
            },
            &Config::default(),
        );
        state.selection = Some(Selection {
            x: 336.,
            y: 56.,
            width: 494.,
            height: 252.,
        });
        state.active_tool = ToolKind::Arrow;
        let mut p = tiny_skia::Pixmap::new(1140, 420).unwrap();
        renderer::render_overlay(&mut state, &mut p);
        p.save_png(format!("target/review-{name}-overlay.png"))
            .unwrap();
        let spec = toast::Spec::new(
            toast::Kind::Success,
            "Copied to clipboard",
            "screen-mark_2026-12-13_120000.png",
        );
        toast::render(&spec, 1.)
            .save_png(format!("target/review-{name}-toast.png"))
            .unwrap();
    }
}
