use screen_mark::config::Config;
use screen_mark::geometry::Color;
use screen_mark::keys::KeyId;

#[test]
fn default_config_has_correct_values() {
    let cfg = Config::default();
    assert_eq!(cfg.general.default_color, "red");
    assert_eq!(cfg.general.default_thickness, 3.0);
    assert_eq!(cfg.general.save_directory, "");
    assert_eq!(cfg.hotkey.region, "Ctrl+Shift+S");
}

#[test]
fn parse_color_valid() {
    let mut cfg = Config::default();
    cfg.general.default_color = "blue".to_string();
    assert_eq!(cfg.default_color(), Color::blue());

    cfg.general.default_color = "green".to_string();
    assert_eq!(cfg.default_color(), Color::green());

    cfg.general.default_color = "yellow".to_string();
    assert_eq!(cfg.default_color(), Color::yellow());

    cfg.general.default_color = "white".to_string();
    assert_eq!(cfg.default_color(), Color::white());

    cfg.general.default_color = "red".to_string();
    assert_eq!(cfg.default_color(), Color::red());

    for (name, color) in [
        ("mauve", Color::mauve()),
        ("peach", Color::peach()),
        ("teal", Color::teal()),
        ("sky", Color::sky()),
        ("lavender", Color::lavender()),
    ] {
        cfg.general.default_color = name.to_string();
        assert_eq!(cfg.default_color(), color, "{name}");
    }
}

#[test]
fn parse_color_invalid_falls_back_to_red() {
    let mut cfg = Config::default();
    cfg.general.default_color = "magenta".to_string();
    assert_eq!(cfg.default_color(), Color::red());

    cfg.general.default_color = "".to_string();
    assert_eq!(cfg.default_color(), Color::red());
}

#[test]
fn serialize_roundtrip_via_toml() {
    let cfg = Config::default();
    let serialized = toml::to_string(&cfg).expect("serialize");
    let deserialized: Config = toml::from_str(&serialized).expect("deserialize");
    assert_eq!(
        deserialized.general.default_color,
        cfg.general.default_color
    );
    assert_eq!(
        deserialized.general.default_thickness,
        cfg.general.default_thickness
    );
    assert_eq!(
        deserialized.general.save_directory,
        cfg.general.save_directory
    );
    assert_eq!(deserialized.hotkey.region, cfg.hotkey.region);
}

#[test]
fn partial_config_parses_with_defaults() {
    // A config missing keys/sections (older version, hand-edited) must parse
    // instead of silently resetting everything to defaults.
    let toml_src = r#"
[general]
default_color = "blue"

[shortcuts]
arrow = "q"
"#;
    let cfg: Config = toml::from_str(toml_src).expect("partial config should parse");
    assert_eq!(cfg.general.default_color, "blue");
    assert_eq!(cfg.general.default_thickness, 3.0); // default filled in
    assert!(cfg.general.history_enabled); // default filled in
    assert_eq!(cfg.hotkey.region, "Ctrl+Shift+S"); // whole section defaulted
    assert_eq!(cfg.shortcuts.arrow, "q");
    assert_eq!(cfg.shortcuts.rectangle, "r"); // sibling key defaulted
    assert!(cfg.toolbar.select);
}

#[test]
fn empty_config_parses_as_defaults() {
    let cfg: Config = toml::from_str("").expect("empty config should parse");
    assert_eq!(cfg.general.default_color, "red");
    assert_eq!(cfg.hotkey.region, "Ctrl+Shift+S");
}

#[test]
fn parse_color_hex() {
    let mut cfg = Config::default();
    cfg.general.default_color = "#74b8e8".to_string();
    let c = cfg.default_color();
    assert!((c.r - 0x74 as f32 / 255.0).abs() < 0.001);
    assert!((c.g - 0xb8 as f32 / 255.0).abs() < 0.001);
    assert!((c.b - 0xe8 as f32 / 255.0).abs() < 0.001);

    // Malformed hex falls back to red
    cfg.general.default_color = "#zzzzzz".to_string();
    assert_eq!(cfg.default_color(), Color::red());
    cfg.general.default_color = "#fff".to_string();
    assert_eq!(cfg.default_color(), Color::red());
}

#[test]
fn thickness_clamping() {
    let mut cfg = Config::default();

    cfg.general.default_thickness = 100.0;
    assert_eq!(cfg.clamped_thickness(), 20.0);

    cfg.general.default_thickness = -5.0;
    assert_eq!(cfg.clamped_thickness(), 1.0);

    cfg.general.default_thickness = 10.0;
    assert_eq!(cfg.clamped_thickness(), 10.0);
}

#[test]
fn theme_defaults_to_dark() {
    let cfg = screen_mark::config::Config::default();
    assert_eq!(cfg.general.theme, "dark");
    assert_eq!(cfg.theme_mode(), screen_mark::theme::ThemeMode::Dark);
}

#[test]
fn theme_mode_parses_light_case_insensitively() {
    let mut cfg = screen_mark::config::Config::default();
    cfg.general.theme = "Light".to_string();
    assert_eq!(cfg.theme_mode(), screen_mark::theme::ThemeMode::Light);
    cfg.general.theme = "garbage".to_string();
    assert_eq!(cfg.theme_mode(), screen_mark::theme::ThemeMode::Dark);
}

#[test]
fn updates_are_off_and_from_github_unless_set() {
    let cfg = Config::default();
    assert!(!cfg.updates.auto_check);
    assert_eq!(cfg.updates.url, "");
    // A config written before there was an [updates] section.
    let old: Config = toml::from_str("[general]\ntheme = \"light\"\n").unwrap();
    assert!(!old.updates.auto_check);
    assert_eq!(old.updates.url, "");

    let set: Config = toml::from_str(
        "[updates]\nauto_check = true\nurl = \"https://intranet.example/screen-mark/downloads\"\n",
    )
    .unwrap();
    assert!(set.updates.auto_check);
    let again: Config = toml::from_str(&toml::to_string(&set).unwrap()).unwrap();
    assert!(again.updates.auto_check);
    assert_eq!(again.updates.url, set.updates.url);

    // The proxy follows the system unless it is set.
    assert_eq!(cfg.updates.proxy, "");
    assert_eq!(old.updates.proxy, "");
    let proxied: Config =
        toml::from_str("[updates]\nproxy = \"http://proxy.corp:8080\"\n").unwrap();
    assert_eq!(proxied.updates.proxy, "http://proxy.corp:8080");
    let again: Config = toml::from_str(&toml::to_string(&proxied).unwrap()).unwrap();
    assert_eq!(again.updates.proxy, proxied.updates.proxy);
}

#[test]
fn signing_is_off_unless_switched_on() {
    assert!(!Config::default().general.sign_saved_captures);
    // A 2.5.1 config has no such key.
    let old: Config = toml::from_str("[general]\ndefault_color = \"blue\"\n").unwrap();
    assert!(!old.general.sign_saved_captures);
    let on: Config = toml::from_str("[general]\nsign_saved_captures = true\n").unwrap();
    assert!(on.general.sign_saved_captures);
    let written = toml::to_string(&on).unwrap();
    assert!(written.contains("sign_saved_captures = true"), "{written}");
}

#[test]
fn recording_ui_elements_is_off_unless_switched_on() {
    assert!(!Config::default().general.record_ui_elements);
    // A 2.5.1 config has no such key.
    let old: Config = toml::from_str("[general]\ndefault_color = \"blue\"\n").unwrap();
    assert!(!old.general.record_ui_elements);
    let on: Config = toml::from_str("[general]\nrecord_ui_elements = true\n").unwrap();
    assert!(on.general.record_ui_elements);
    let written = toml::to_string(&on).unwrap();
    assert!(written.contains("record_ui_elements = true"), "{written}");
    // Windows only in 3.0: switched on elsewhere, nothing records.
    assert!(!Config::default().records_ui_elements());
    assert_eq!(on.records_ui_elements(), cfg!(target_os = "windows"));
}

#[test]
fn zoom_to_fit_and_to_100_percent_have_their_own_keys() {
    use screen_mark::keys::KeyId;
    let cfg = Config::default();
    assert_eq!(cfg.keys.zoom_fit, "Ctrl+0");
    assert_eq!(cfg.keys.zoom_100, "Ctrl+1");
    assert_eq!(cfg.binding(KeyId::ZoomFit), "Ctrl+0");
    assert_eq!(cfg.binding(KeyId::Zoom100), "Ctrl+1");
    assert!(cfg.key_report().is_ok());
    // An older config.toml without them gets them.
    let old = Config::parse("[keys]\ncopy = \"Ctrl+C\"\n").unwrap();
    assert_eq!(old.keys.zoom_fit, "Ctrl+0");
    assert_eq!(old.keys.zoom_100, "Ctrl+1");
    // They are written out with the rest, and read back.
    let text = toml::to_string(&cfg).unwrap();
    assert!(text.contains("zoom_fit = \"Ctrl+0\""), "{text}");
    let mut set = Config::default();
    set.set_binding(KeyId::Zoom100, "Ctrl+Shift+1".into());
    let back = Config::parse(&toml::to_string(&set).unwrap()).unwrap();
    assert_eq!(back.keys.zoom_100, "Ctrl+Shift+1");
}

#[test]
fn a_new_zoom_key_starts_unbound_when_an_older_config_uses_its_keys() {
    // Ctrl+1 already pins, and the region hotkey is Ctrl+0: those keep
    // working, and the zoom keys that would take them start unbound.
    let old = Config::parse("[hotkey]\nregion = \"Ctrl+0\"\n[keys]\npin = \"Ctrl+1\"\n").unwrap();
    assert_eq!(old.keys.pin, "Ctrl+1");
    assert_eq!(old.hotkey.region, "Ctrl+0");
    assert_eq!(old.keys.zoom_fit, "");
    assert_eq!(old.keys.zoom_100, "");
    assert!(old.key_report().is_ok());
    // Only the one that collides.
    let one = Config::parse("[keys]\nsave = \"Ctrl+1\"\n").unwrap();
    assert_eq!(one.keys.zoom_fit, "Ctrl+0");
    assert_eq!(one.keys.zoom_100, "");
    // Set on purpose, a clash is the user's to see and settle.
    let both = Config::parse("[keys]\nsave = \"Ctrl+1\"\nzoom_100 = \"Ctrl+1\"\n").unwrap();
    assert_eq!(both.keys.zoom_100, "Ctrl+1");
    assert!(!both.key_report().is_ok());
}

#[test]
fn scrolling_capture_keys_are_read_and_written() {
    use screen_mark::keys::KeyId;
    let cfg = Config::default();
    assert_eq!(cfg.hotkey.scroll_capture, "");
    assert_eq!(cfg.hotkey.scroll_finish, "Ctrl+Alt+Enter");
    assert_eq!(cfg.hotkey.scroll_cancel, "Ctrl+Alt+Esc");
    assert_eq!(cfg.keys.scroll, "PageDown");
    assert_eq!(cfg.binding(KeyId::ScrollFinish), "Ctrl+Alt+Enter");
    assert!(cfg.key_report().is_ok());
    // An older config.toml without them gets them.
    let old = Config::parse("[hotkey]\nregion = \"Ctrl+Shift+S\"\n").unwrap();
    assert_eq!(old.hotkey.scroll_finish, "Ctrl+Alt+Enter");
    assert_eq!(old.keys.scroll, "PageDown");
    let mut set = Config::default();
    set.set_binding(KeyId::ScrollCapture, "Ctrl+Shift+D".into());
    set.set_binding(KeyId::Scroll, "Ctrl+Shift+D".into());
    let text = toml::to_string(&set).unwrap();
    assert!(text.contains("scroll_capture = \"Ctrl+Shift+D\""), "{text}");
    let back = Config::parse(&text).unwrap();
    assert_eq!(back.binding(KeyId::ScrollCapture), "Ctrl+Shift+D");
    assert_eq!(back.binding(KeyId::Scroll), "Ctrl+Shift+D");
}

#[test]
fn a_new_scrolling_capture_key_starts_unbound_when_an_older_config_uses_its_keys() {
    let old = Config::parse("[hotkey]\nregion = \"Ctrl+Alt+Enter\"\n[keys]\npin = \"PageDown\"\n")
        .unwrap();
    assert_eq!(old.hotkey.region, "Ctrl+Alt+Enter");
    assert_eq!(old.keys.pin, "PageDown");
    assert_eq!(old.hotkey.scroll_finish, "");
    assert_eq!(old.keys.scroll, "");
    assert_eq!(old.hotkey.scroll_cancel, "Ctrl+Alt+Esc");
    assert!(old.key_report().is_ok());
}

/// Where the tests below keep config.toml: SCREEN_MARK_HOME points at a new
/// folder, never at the real settings. Hold the guard while using it.
fn own_home(name: &str) -> (std::sync::MutexGuard<'static, ()>, std::path::PathBuf) {
    static HOME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let guard = HOME.lock().unwrap_or_else(|e| e.into_inner());
    let home = std::env::temp_dir().join(format!("sm-config-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::env::set_var("SCREEN_MARK_HOME", &home);
    (guard, home)
}

#[test]
fn the_first_start_writes_the_defaults() {
    let (_guard, home) = own_home("first");
    let file = home.join("config.toml");
    assert_eq!(Config::config_path(), Some(file.clone()));
    let started = toml::to_string(&Config::load()).unwrap();
    assert_eq!(started, toml::to_string(&Config::default()).unwrap());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), started);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn saved_settings_come_back_and_replace_the_ones_before() {
    let (_guard, home) = own_home("save");
    let mut cfg = Config::load();
    cfg.general.default_color = "teal".into();
    cfg.general.save_directory = "D:\\Bilder \"neu\"\\\u{30b9}".into();
    cfg.set_binding(KeyId::Upload, "Ctrl+Alt+U".into());
    cfg.set_binding(KeyId::Copy, String::new());
    cfg.toolbar.pencil = false;
    cfg.save().unwrap();
    let back = Config::load();
    assert_eq!(
        toml::to_string(&back).unwrap(),
        toml::to_string(&cfg).unwrap()
    );
    assert_eq!(back.general.save_directory, cfg.general.save_directory);
    assert_eq!(back.binding(KeyId::Copy), "", "unbound stays unbound");
    // Only config.toml is left: no half-written copy beside it.
    let files: Vec<_> = std::fs::read_dir(&home)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(files, ["config.toml"]);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_file_that_cant_be_read_is_left_as_it_is() {
    let (_guard, home) = own_home("unreadable");
    std::fs::create_dir_all(&home).unwrap();
    let file = home.join("config.toml");
    // UTF-16, as some editors save it.
    let bytes = b"\xff\xfe[\0g\0e\0n\0e\0r\0a\0l\0]\0";
    std::fs::write(&file, bytes).unwrap();
    assert_eq!(
        toml::to_string(&Config::load()).unwrap(),
        toml::to_string(&Config::default()).unwrap()
    );
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn settings_that_cant_be_saved_say_so() {
    let (_guard, home) = own_home("blocked");
    // A file where the folder should be.
    std::fs::write(&home, "in the way").unwrap();
    let error = Config::default().save().unwrap_err();
    assert!(error.contains("config directory"), "{error}");
    assert_eq!(std::fs::read_to_string(&home).unwrap(), "in the way");
    std::fs::remove_file(&home).unwrap();

    // The settings before stay when the new ones can't take their place.
    std::fs::create_dir_all(home.join("config.toml")).unwrap();
    let error = Config::default().save().unwrap_err();
    assert!(error.contains("rename"), "{error}");
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn text_that_isnt_settings_is_an_error() {
    for bad in [
        "general",
        "[general",
        "[general]\ndefault_thickness = \"thick\"",
        "[general]\ntheme = \"dark\"\ntheme = \"light\"",
        "[toolbar]\narrow = 1",
        "keys = 3",
    ] {
        assert!(Config::parse(bad).is_err(), "{bad}");
    }
    // What a later version adds is no error.
    let cfg = Config::parse("[later]\nx = 1\n[general]\ntheme = \"light\"\ny = 2").unwrap();
    assert_eq!(cfg.general.theme, "light");
}

#[test]
fn every_binding_is_kept_under_its_own_name() {
    let ids = KeyId::all();
    let mut cfg = Config::default();
    for (n, id) in ids.iter().enumerate() {
        cfg.set_binding(*id, format!("key {n}"));
    }
    let back: Config = toml::from_str(&toml::to_string(&cfg).unwrap()).unwrap();
    for (n, id) in ids.iter().enumerate() {
        assert_eq!(back.binding(*id), format!("key {n}"), "{id:?}");
    }
    cfg.reset_bindings();
    for id in ids {
        assert_eq!(cfg.binding(id), id.default_binding(), "{id:?}");
    }
}

#[test]
fn switching_a_tool_off_hides_that_tool_only() {
    let tools = Config::default().toolbar.entries().len();
    for i in 0..tools {
        let mut toolbar = Config::default().toolbar;
        toolbar.toggle_by_index(i);
        for (n, (_, label, on)) in toolbar.entries().into_iter().enumerate() {
            assert_eq!(on, n != i, "{label} after switching {i}");
        }
        assert!(!toolbar.visible_button_indices().contains(&i));
        toolbar.toggle_by_index(i);
        assert!(toolbar.visible_button_indices().contains(&i));
    }
}
