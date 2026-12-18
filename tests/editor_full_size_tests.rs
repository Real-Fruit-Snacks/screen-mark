//! Marking up an image keeps it at its own size, whatever the screen. The
//! overlay shows it through a view the user zooms (Ctrl+wheel, Ctrl+0,
//! Ctrl+1) and moves about (Space+drag, the middle button), and every
//! position the overlay reads goes through that view: the pointer is in
//! window pixels, the image and its marks in image pixels.

use screen_mark::capture::CapturedScreen;
use screen_mark::config::Config;
use screen_mark::editor;
use screen_mark::geometry::{Color, Point, Size};
use screen_mark::history::Editable;
use screen_mark::keys::{KeyMap, Mods, Named};
use screen_mark::overlay::input::{KeyInput, Outcome};
use screen_mark::overlay::selection::Selection;
use screen_mark::overlay::toolbar::Toolbar;
use screen_mark::renderer::render_overlay;
use screen_mark::state::{OverlayState, Pan};
use screen_mark::tools::{Annotation, ShapeStyle, ToolKind};
use screen_mark::view::View;
use tiny_skia::Pixmap;
use winit::window::CursorIcon;

const BACKDROP: (u8, u8, u8) = (90, 90, 90);

/// Image pixel (x, y): no two neighbours alike.
fn colour(x: u32, y: u32) -> [u8; 4] {
    [(x % 251) as u8, (y % 241) as u8, ((x ^ y) % 239) as u8, 255]
}

fn image(w: u32, h: u32) -> Editable {
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            pixels.extend_from_slice(&colour(x, y));
        }
    }
    Editable {
        pixels,
        width: w,
        height: h,
        anchors: None,
        annotations: Vec::new(),
    }
}

fn arrow() -> Annotation {
    Annotation::Arrow {
        start: Point::new(100.0, 100.0),
        end: Point::new(3000.0, 2000.0),
        color: Color::red(),
        thickness: 6.0,
        style: ShapeStyle::Outline,
    }
}

/// The overlay marking up a `w` x `h` image on a `screen_w` x
/// `screen_h` screen.
fn open(w: u32, h: u32, screen_w: u32, screen_h: u32) -> OverlayState {
    editor::open(
        image(w, h),
        screen_w,
        screen_h,
        BACKDROP,
        &Config::default(),
    )
}

fn keymap() -> KeyMap {
    KeyMap::from_report(&Config::default().key_report())
}

fn at(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * width + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
}

fn drag(o: &mut OverlayState, from: (f32, f32), to: (f32, f32)) -> Outcome {
    o.on_cursor_moved(Point::new(from.0, from.1));
    o.on_mouse_down();
    o.on_cursor_moved(Point::new(to.0, to.1));
    o.on_mouse_up()
}

fn ctrl(key: &str) -> KeyInput {
    KeyInput::typed(key).with(Mods::CTRL)
}

fn space() -> KeyInput {
    KeyInput::named(Named::Space)
}

fn render(o: &mut OverlayState, name: &str) -> Pixmap {
    let mut pixmap = Pixmap::new(o.window.0, o.window.1).unwrap();
    render_overlay(o, &mut pixmap);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    let _ = std::fs::create_dir_all(&dir);
    let _ = pixmap.save_png(dir.join(format!("editor-{name}.png")));
    pixmap
}

// ───────────── the image keeps its size ─────────────

#[test]
fn a_4k_image_edited_on_a_1080p_screen_saves_at_4k() {
    let mut img = image(3840, 2160);
    img.annotations = vec![arrow()];
    let o = editor::open(img, 1920, 1080, BACKDROP, &Config::default());
    assert_eq!(o.window, (1920, 1080), "the window is the screen's size");
    assert_eq!(o.view.zoom, 0.5, "shown at half size");

    // Copy, save, pin, upload, send and History all take this.
    let (pixels, w, h) = o.flattened_selection().unwrap();
    assert_eq!((w, h), (3840, 2160));
    // Not resampled: away from the arrow, every pixel is the image's own.
    assert_eq!(at(&pixels, w, 3001, 7), colour(3001, 7));
    assert_eq!(at(&pixels, w, 3839, 2159), colour(3839, 2159));
    assert_eq!(at(&pixels, w, 1, 2000), colour(1, 2000));

    let (raw, rw, rh) = o.raw_selection().unwrap();
    assert_eq!((rw, rh), (3840, 2160));
    assert_eq!(raw, image(3840, 2160).pixels);
    let (_, ow, oh) = o.redacted_selection().unwrap();
    assert_eq!((ow, oh), (3840, 2160), "what OCR reads");
    let kept = o.editable_selection().unwrap();
    assert_eq!(
        (kept.width, kept.height),
        (3840, 2160),
        "what History keeps"
    );
    assert_eq!(kept.annotations, vec![arrow()]);
}

#[test]
fn shrinking_the_selection_zoomed_out_crops_the_full_image() {
    let mut o = open(3840, 2160, 1920, 1080);
    // The right edge of the image is at window x 1920, just past the
    // last column the pointer reaches; dragging it 400 window pixels left
    // takes 800 image pixels off.
    drag(&mut o, (1919.0, 540.0), (1519.0, 540.0));
    assert_eq!(
        o.selection,
        Some(Selection {
            x: 0.0,
            y: 0.0,
            width: 3040.0,
            height: 2160.0
        })
    );
    // And a top edge dragged 100 window pixels down: 200 image pixels.
    drag(&mut o, (900.0, 0.0), (900.0, 100.0));
    let (pixels, w, h) = o.flattened_selection().unwrap();
    assert_eq!((w, h), (3040, 1960));
    assert_eq!(at(&pixels, w, 0, 0), colour(0, 200));
}

#[test]
fn a_region_dragged_out_zoomed_in_takes_whole_image_pixels() {
    let mut o = open(400, 300, 1920, 1080);
    o.view = View {
        zoom: 3.0,
        x: 100.0,
        y: 50.0,
    };
    // From beside the image (window x 60 is image x -13) to window
    // (250, 200), image (50, 50): cut to the image, on whole pixels.
    drag(&mut o, (60.0, 20.0), (250.0, 200.0));
    assert_eq!(
        o.selection,
        Some(Selection {
            x: 0.0,
            y: 0.0,
            width: 50.0,
            height: 50.0
        })
    );
    // A third of a pixel short of the next edge rounds to it.
    drag(&mut o, (60.0, 20.0), (252.0, 201.0));
    assert_eq!(o.selection.map(|s| (s.width, s.height)), Some((51.0, 50.0)));
}

#[test]
fn an_image_smaller_than_the_screen_is_shown_1_to_1_in_the_middle() {
    let o = open(200, 150, 480, 360);
    assert_eq!(
        o.view,
        View {
            zoom: 1.0,
            x: 140.0,
            y: 105.0
        }
    );
    assert_eq!((o.screenshot.width, o.screenshot.height), (200, 150));
}

// ───────────── zoom ─────────────

#[test]
fn ctrl_wheel_zooms_about_the_pointer_and_the_plain_wheel_still_sizes_tools() {
    let mut o = open(3840, 2160, 1920, 1080);
    o.on_cursor_moved(Point::new(700.0, 400.0));
    let under = o.pointer();
    assert_eq!(under, Point::new(1400.0, 800.0));
    let thickness = o.current_thickness;

    o.set_modifiers(Mods::CTRL);
    assert_eq!(o.on_scroll(1.0), Outcome::Redraw);
    assert_eq!(o.view.zoom, 2.0 / 3.0);
    // The image point under the pointer stays there (the offset is kept to
    // whole window pixels, so within one).
    let now = o.pointer();
    assert!(
        (now.x - under.x).abs() <= 1.5 && (now.y - under.y).abs() <= 1.5,
        "{now:?}"
    );
    assert_eq!(o.current_thickness, thickness, "no tool got bigger");
    assert_eq!(o.toast_message.as_deref(), Some("Zoom 67%"));

    o.on_scroll(-2.0);
    assert_eq!(o.view.zoom, 1.0 / 3.0, "two levels out");

    o.set_modifiers(Mods::NONE);
    o.on_scroll(1.0);
    assert_eq!(o.view.zoom, 1.0 / 3.0, "the plain wheel doesn't zoom");
    assert_eq!(o.current_thickness, thickness + 1.0);
}

#[test]
fn a_touchpad_zooms_once_its_small_turns_add_up_to_a_notch() {
    let mut o = open(3840, 2160, 1920, 1080);
    o.set_modifiers(Mods::CTRL);
    assert_eq!(o.on_scroll(0.4), Outcome::Nothing);
    assert_eq!(o.on_scroll(0.4), Outcome::Nothing);
    assert_eq!(o.on_scroll(0.4), Outcome::Redraw);
    assert_eq!(o.view.zoom, 2.0 / 3.0);
    // Turning back starts over rather than undoing what is left.
    assert_eq!(o.on_scroll(-0.5), Outcome::Nothing);
    assert_eq!(o.on_scroll(-0.5), Outcome::Redraw);
    assert_eq!(o.view.zoom, 0.5);
}

#[test]
fn zoom_stops_at_sixteen_times_and_at_the_whole_image() {
    let mut o = open(3840, 2160, 1920, 1080);
    o.set_modifiers(Mods::CTRL);
    for _ in 0..40 {
        o.on_scroll(1.0);
    }
    assert_eq!(o.view.zoom, 16.0);
    for _ in 0..40 {
        o.on_scroll(-1.0);
    }
    assert_eq!(o.view.zoom, 1.0 / 16.0);

    // An image too big to fit even at 1/16 goes down to where it fits.
    let mut wide = open(9000, 700, 480, 360);
    let fit = wide.view.zoom;
    assert!(fit < 1.0 / 16.0, "{fit}");
    wide.set_modifiers(Mods::CTRL);
    wide.on_scroll(1.0);
    assert_eq!(wide.view.zoom, 1.0 / 16.0);
    wide.on_scroll(-3.0);
    assert_eq!(wide.view.zoom, fit);
}

#[test]
fn ctrl_0_fits_the_image_and_ctrl_1_shows_it_at_its_own_size() {
    let mut o = open(3840, 2160, 1920, 1080);
    let fit = o.view;
    let middle = Point::new(960.0, 540.0);
    let shown = o.view.to_image(middle);
    assert_eq!(o.on_key(&ctrl("1"), &keymap()), Outcome::Redraw);
    assert_eq!(o.view.zoom, 1.0);
    assert_eq!(o.view.to_image(middle), shown, "the middle stays");
    assert_eq!(o.toast_message.as_deref(), Some("Zoom 100%"));
    assert_eq!(o.on_key(&ctrl("1"), &keymap()), Outcome::Nothing);

    assert_eq!(o.on_key(&ctrl("0"), &keymap()), Outcome::Redraw);
    assert_eq!(o.view, fit, "as it opened");
    assert_eq!(o.on_key(&ctrl("0"), &keymap()), Outcome::Nothing);
}

#[test]
fn fit_and_100_percent_can_be_bound_to_other_keys() {
    let mut config = Config::default();
    config.keys.zoom_fit = "Ctrl+Shift+F".into();
    config.keys.zoom_100 = String::new();
    assert!(config.key_report().is_ok());
    let keys = KeyMap::from_report(&config.key_report());
    let mut o = editor::open(image(3840, 2160), 1920, 1080, BACKDROP, &config);
    o.on_key(&ctrl("1"), &keys);
    assert_eq!(o.view.zoom, 0.5, "Ctrl+1 is unbound");
    o.view = View {
        zoom: 2.0,
        x: -10.0,
        y: -10.0,
    };
    o.on_key(&ctrl("f").with(Mods::CTRL | Mods::SHIFT), &keys);
    assert_eq!(o.view.zoom, 0.5);
}

// ───────────── moving the image about ─────────────

#[test]
fn space_and_a_drag_move_the_image() {
    let mut o = open(3840, 2160, 1920, 1080);
    o.on_cursor_moved(Point::new(500.0, 500.0));
    assert_eq!(o.on_key(&space(), &keymap()), Outcome::Redraw);
    assert!(o.space_held);
    assert_eq!(o.cursor_icon(), CursorIcon::Grab);
    // Held down, the key repeats: nothing new.
    assert_eq!(o.on_key(&space(), &keymap()), Outcome::Nothing);

    assert_eq!(o.on_mouse_down(), Outcome::Redraw);
    assert_eq!(o.panning, Some(Pan::Left));
    assert_eq!(o.cursor_icon(), CursorIcon::Grabbing);
    o.on_cursor_moved(Point::new(470.0, 480.0));
    assert_eq!((o.view.x, o.view.y), (-30.0, -20.0));

    // Letting go of Space mid-drag: the move goes on until the button
    // comes up.
    assert_eq!(o.on_key_up(&space()), Outcome::Redraw);
    assert!(!o.space_held);
    o.on_cursor_moved(Point::new(460.0, 480.0));
    assert_eq!(o.view.x, -40.0);
    assert_eq!(o.on_mouse_up(), Outcome::Redraw);
    assert_eq!(o.panning, None);

    // Nothing was drawn or selected along the way.
    assert!(o.annotations.is_empty());
    assert_eq!(o.selection, o.canvas);
    // And the next drag draws again.
    drag(&mut o, (300.0, 300.0), (400.0, 380.0));
    assert_eq!(o.annotations.len(), 1);
}

#[test]
fn the_middle_button_moves_the_image_and_it_stays_in_the_window() {
    let mut o = open(3840, 2160, 1920, 1080);
    o.on_cursor_moved(Point::new(100.0, 100.0));
    assert_eq!(o.on_middle_down(), Outcome::Redraw);
    assert_eq!(o.panning, Some(Pan::Middle));
    // Pushed far right and down: the image's corner stops a little past
    // the window's.
    o.on_cursor_moved(Point::new(1900.0, 1000.0));
    assert_eq!((o.view.x, o.view.y), (48.0, 48.0));
    o.on_cursor_moved(Point::new(-5000.0, -5000.0));
    assert_eq!((o.view.x, o.view.y), (-48.0, -48.0));
    assert_eq!(o.on_middle_up(), Outcome::Redraw);
    assert_eq!(o.panning, None);
    assert_eq!(o.on_middle_up(), Outcome::Nothing);

    // Zoomed in, it moves as far as its far side.
    o.on_key(&ctrl("1"), &keymap());
    o.on_middle_down();
    o.on_cursor_moved(Point::new(-90_000.0, -90_000.0));
    assert_eq!(
        (o.view.x, o.view.y),
        (1920.0 - 3840.0 - 48.0, 1080.0 - 2160.0 - 48.0)
    );
    o.on_middle_up();

    // A small image stays inside, give or take the margin.
    let mut small = open(200, 150, 480, 360);
    small.on_middle_down();
    small.on_cursor_moved(Point::new(5000.0, 5000.0));
    assert_eq!((small.view.x, small.view.y), (280.0 + 48.0, 210.0 + 48.0));
}

#[test]
fn moving_the_image_is_off_while_typing() {
    let mut o = open(3840, 2160, 1920, 1080);
    o.active_tool = ToolKind::Text;
    o.on_cursor_moved(Point::new(400.0, 300.0));
    o.on_mouse_down();
    o.on_mouse_up();
    assert!(o.text_input_active);
    // Space types a space.
    o.on_key(&space(), &keymap());
    assert!(!o.space_held);
    assert_eq!(o.text_input_buffer, " ");
    // The middle button does nothing.
    assert_eq!(o.on_middle_down(), Outcome::Nothing);
    assert_eq!(o.panning, None);
}

#[test]
fn ctrl_space_is_free_for_an_action_and_never_moves_the_image() {
    // Bound: it runs the action.
    let mut config = Config::default();
    config.keys.pin = "Ctrl+Space".into();
    assert!(config.key_report().is_ok(), "{:?}", config.key_report());
    let keys = KeyMap::from_report(&config.key_report());
    let mut o = editor::open(image(400, 300), 1920, 1080, BACKDROP, &config);
    assert_eq!(o.on_key(&space().with(Mods::CTRL), &keys), Outcome::Pin);
    assert!(!o.space_held);
    // Unbound: nothing.
    let mut o = open(400, 300, 1920, 1080);
    assert_eq!(
        o.on_key(&space().with(Mods::CTRL), &keymap()),
        Outcome::Nothing
    );
    assert!(!o.space_held);
}

#[test]
fn losing_focus_ends_a_move_and_lets_go_of_space() {
    let mut o = open(3840, 2160, 1920, 1080);
    o.on_cursor_moved(Point::new(500.0, 500.0));
    o.on_key(&space(), &keymap());
    o.on_mouse_down();
    assert_eq!(o.on_focus_lost(), Outcome::Redraw);
    assert!(!o.space_held);
    assert_eq!(o.panning, None);
    let view = o.view;
    o.on_cursor_moved(Point::new(300.0, 300.0));
    assert_eq!(o.view, view, "the image doesn't follow the pointer");
    assert_eq!(o.on_focus_lost(), Outcome::Nothing);
}

#[test]
fn a_capture_is_never_zoomed_or_moved() {
    let shot = image(1920, 1080);
    let mut o = OverlayState::new(
        CapturedScreen {
            pixels: shot.pixels,
            width: 1920,
            height: 1080,
            x_offset: 0,
            y_offset: 0,
            scale_factor: 1.0,
        },
        &Config::default(),
    );
    o.on_cursor_moved(Point::new(500.0, 400.0));
    o.set_modifiers(Mods::CTRL);
    let thickness = o.current_thickness;
    o.on_scroll(1.0);
    assert!(o.view.is_identity());
    assert_eq!(o.current_thickness, thickness + 1.0, "as before");
    o.set_modifiers(Mods::NONE);
    assert_eq!(o.on_key(&ctrl("0"), &keymap()), Outcome::Nothing);
    assert_eq!(o.on_key(&ctrl("1"), &keymap()), Outcome::Nothing);
    assert_eq!(o.on_key(&space(), &keymap()), Outcome::Nothing);
    assert!(!o.space_held);
    assert_eq!(o.on_middle_down(), Outcome::Nothing);
    assert!(o.view.is_identity());
    // A drag still selects, in screen pixels.
    drag(&mut o, (100.0, 100.0), (300.0, 250.0));
    assert_eq!(
        o.selection,
        Some(Selection {
            x: 100.0,
            y: 100.0,
            width: 200.0,
            height: 150.0
        })
    );
}

// ───────────── every position goes through the view ─────────────

#[test]
fn marks_drawn_zoomed_in_land_on_the_image_under_the_pointer() {
    let mut o = open(400, 300, 1920, 1080);
    o.view = View {
        zoom: 4.0,
        x: -100.0,
        y: -200.0,
    };
    o.active_tool = ToolKind::Rectangle;
    drag(&mut o, (300.0, 400.0), (500.0, 600.0));
    match &o.annotations[..] {
        [Annotation::Rectangle { top_left, size, .. }] => {
            assert_eq!(*top_left, Point::new(100.0, 150.0));
            assert_eq!(*size, Size::new(50.0, 50.0));
        }
        other => panic!("{other:?}"),
    }
    // A measurement says image pixels, not screen pixels.
    o.active_tool = ToolKind::Measurement;
    drag(&mut o, (300.0, 900.0), (700.0, 900.0));
    match o.annotations.last() {
        Some(Annotation::Measurement { start, end, .. }) => {
            assert_eq!(end.x - start.x, 100.0);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn grabbing_a_mark_takes_the_same_reach_on_screen_at_any_zoom() {
    let line = Annotation::Line {
        start: Point::new(100.0, 100.0),
        end: Point::new(300.0, 100.0),
        color: Color::red(),
        thickness: 2.0,
        style: ShapeStyle::Outline,
    };
    let pick = |zoom: f32, below: f32| {
        let mut o = open(400, 300, 1920, 1080);
        o.view = View {
            zoom,
            x: 0.0,
            y: 0.0,
        };
        o.annotations = vec![line.clone()];
        o.active_tool = ToolKind::Select;
        // `below` window pixels under the line, in the middle of it.
        o.on_cursor_moved(Point::new(200.0 * zoom, 100.0 * zoom + below));
        o.on_mouse_down();
        o.on_mouse_up();
        o.selected_index == Some(0)
    };
    // The reach is 8 window pixels, plus half the line.
    assert!(pick(0.5, 7.0), "7 px from it, zoomed out");
    assert!(!pick(0.5, 10.0), "10 px from it, zoomed out");
    assert!(pick(4.0, 9.0), "9 px from it, zoomed in");
    assert!(!pick(4.0, 14.0), "14 px from it, zoomed in");
}

#[test]
fn the_selection_edge_is_grabbed_where_it_is_shown() {
    let mut o = open(400, 300, 1920, 1080);
    o.view = View {
        zoom: 4.0,
        x: 0.0,
        y: 0.0,
    };
    o.selection = Some(Selection {
        x: 50.0,
        y: 50.0,
        width: 100.0,
        height: 100.0,
    });
    // The right edge is at window x 600; 6 window pixels off it is a
    // pixel and a half of image.
    o.on_cursor_moved(Point::new(606.0, 400.0));
    assert_eq!(o.cursor_icon(), CursorIcon::EwResize);
    // 20 window pixels off it is 5 image pixels: out of reach zoomed in.
    o.on_cursor_moved(Point::new(620.0, 400.0));
    assert_eq!(o.cursor_icon(), CursorIcon::Crosshair);
}

#[test]
fn the_eyedropper_reads_the_image_pixel_under_the_pointer() {
    let mut o = open(400, 300, 1920, 1080);
    o.view = View {
        zoom: 4.0,
        x: -100.0,
        y: -200.0,
    };
    o.active_tool = ToolKind::Eyedropper;
    o.on_cursor_moved(Point::new(301.0, 403.0));
    let c = colour(100, 150);
    let want = Color::new(
        c[0] as f32 / 255.0,
        c[1] as f32 / 255.0,
        c[2] as f32 / 255.0,
        1.0,
    );
    assert_eq!(o.eyedropper_preview, Some(want));
}

#[test]
fn an_arrow_key_moves_the_pointer_a_whole_image_pixel() {
    let mut o = open(400, 300, 1920, 1080);
    o.view = View {
        zoom: 4.0,
        x: -100.0,
        y: -200.0,
    };
    // Beside the image: a new region starts there.
    o.on_cursor_moved(Point::new(1600.0, 500.0));
    o.on_mouse_down();
    assert!(o.is_selecting);
    assert_eq!(
        o.on_key(&KeyInput::named(Named::Right), &keymap()),
        Outcome::MovePointer(Point::new(1604.0, 500.0))
    );
    assert_eq!(
        o.on_key(&KeyInput::named(Named::Up).with(Mods::SHIFT), &keymap()),
        Outcome::MovePointer(Point::new(1600.0, 460.0))
    );
    o.on_mouse_up();

    // Zoomed out, still a window pixel at least.
    o.view = View {
        zoom: 0.25,
        x: 0.0,
        y: 0.0,
    };
    o.on_cursor_moved(Point::new(1000.0, 500.0));
    o.on_mouse_down();
    assert_eq!(
        o.on_key(&KeyInput::named(Named::Right), &keymap()),
        Outcome::MovePointer(Point::new(1001.0, 500.0))
    );
}

#[test]
fn the_toolbar_and_what_a_screen_reader_is_told_follow_the_selection_on_screen() {
    let mut o = open(3840, 2160, 1920, 1080);
    o.selection = Some(Selection {
        x: 1000.0,
        y: 600.0,
        width: 800.0,
        height: 400.0,
    });
    let shown = Selection {
        x: 500.0,
        y: 300.0,
        width: 400.0,
        height: 200.0,
    };
    assert_eq!(o.selection_on_window(), Some(shown));
    let bar = o.toolbar().unwrap();
    let want = Toolbar::position_in(&shown, 1920.0, 1080.0, o.visible_buttons.len());
    assert_eq!(
        (bar.x, bar.y, bar.width, bar.height),
        (want.x, want.y, want.width, want.height)
    );
    // A click in a button's middle presses it.
    let (bx, by, bw, bh) = bar.button_rect(0);
    o.on_cursor_moved(Point::new(bx + bw / 2.0, by + bh / 2.0));
    assert_eq!(o.toolbar_hit(o.last_mouse_pos), Some(o.visible_buttons[0]));
    assert_eq!(o.cursor_icon(), CursorIcon::Pointer);

    let snap = o.snapshot();
    assert_eq!(snap.controls[0].rect, Some(bar.button_rect(0)));
    let status = snap.status.unwrap();
    assert!(
        status.contains("Selected 800 by 400 pixels, shown at 50%."),
        "{status}"
    );
}

#[test]
fn the_text_caret_and_the_input_method_window_are_where_the_text_is_shown() {
    let mut o = open(400, 300, 1920, 1080);
    o.view = View {
        zoom: 2.0,
        x: 10.0,
        y: 20.0,
    };
    o.active_tool = ToolKind::Text;
    o.on_cursor_moved(Point::new(210.0, 220.0));
    o.on_mouse_down();
    o.on_mouse_up();
    assert_eq!(o.text_input_position, Point::new(100.0, 100.0));
    o.insert_text("ab");
    let (x, y, h) = o.text_caret_rect().unwrap();
    assert_eq!(
        o.text_caret_on_window(),
        Some((x * 2.0 + 10.0, y * 2.0 + 20.0, h * 2.0))
    );
}

#[test]
fn a_pin_goes_where_the_selection_is_shown() {
    let mut o = open(3840, 2160, 1920, 1080);
    // The editor on a monitor left of the main one.
    o.screenshot.x_offset = -1920;
    o.screenshot.y_offset = 0;
    o.selection = Some(Selection {
        x: 1000.0,
        y: 600.0,
        width: 800.0,
        height: 400.0,
    });
    assert_eq!(o.pin_position(), Some((-1920 + 500, 300)));
    // And it shows the image at its own size.
    let (_, w, h) = o.flattened_selection().unwrap();
    assert_eq!((w, h), (800, 400));
}

// ───────────── drawing it ─────────────

#[test]
fn the_backdrop_shows_around_a_small_image_and_the_image_is_shown_as_it_is() {
    let mut o = open(200, 150, 800, 600);
    assert_eq!((o.view.x, o.view.y), (300.0, 225.0));
    o.last_mouse_pos = Point::new(5.0, 5.0);
    let p = render(&mut o, "small");
    // Around the image, outside the selection: the backdrop, dimmed.
    let around = at(p.data(), 800, 20, 20);
    assert!(
        around[0] == around[1] && around[1] == around[2],
        "{around:?}"
    );
    assert!(around[0] < BACKDROP.0, "{around:?}");
    // On it, selected: the image's own pixels.
    assert_eq!(at(p.data(), 800, 300 + 37, 225 + 61), colour(37, 61));
}

#[test]
fn zoomed_in_each_image_pixel_is_a_square_of_window_pixels() {
    let mut o = open(400, 300, 480, 360);
    o.view = View {
        zoom: 4.0,
        x: -40.0,
        y: -80.0,
    };
    o.last_mouse_pos = Point::new(470.0, 350.0);
    let p = render(&mut o, "zoomed-in");
    // Image pixel (30, 40) covers window x 80..84, y 80..84.
    for (x, y) in [(80, 80), (83, 80), (80, 83), (83, 83)] {
        assert_eq!(at(p.data(), 480, x, y), colour(30, 40), "({x}, {y})");
    }
    assert_eq!(at(p.data(), 480, 84, 80), colour(31, 40));
}

#[test]
fn zoomed_out_each_window_pixel_averages_the_image_pixels_it_stands_for() {
    // Two columns of black and white: at half size, grey.
    let mut img = image(200, 100);
    for (i, px) in img.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let v = if i % 2 == 0 { 0 } else { 254 };
        px.copy_from_slice(&[v, v, v, 255]);
    }
    let mut o = editor::open(img, 480, 360, BACKDROP, &Config::default());
    o.view = View {
        zoom: 0.5,
        x: 10.0,
        y: 10.0,
    };
    o.last_mouse_pos = Point::new(470.0, 350.0);
    let p = render(&mut o, "zoomed-out");
    assert_eq!(at(p.data(), 480, 50, 30), [127, 127, 127, 255]);
}

#[test]
fn the_magnifier_shows_the_image_pixel_under_the_pointer() {
    let mut img = image(400, 300);
    let marked = [255, 0, 255, 255];
    let i = (77 * 400 + 123) * 4;
    img.pixels[i..i + 4].copy_from_slice(&marked);
    let mut o = editor::open(img, 1920, 1080, BACKDROP, &Config::default());
    o.view = View {
        zoom: 0.5,
        x: 700.0,
        y: 400.0,
    };
    // Dragging out a region from beside the image, which is when the
    // magnifier is up, to the marked pixel.
    o.on_cursor_moved(Point::new(600.0, 300.0));
    o.on_mouse_down();
    o.on_cursor_moved(Point::new(761.5, 438.5));
    assert!(o.magnifier_visible());
    assert_eq!(o.pointer(), Point::new(123.0, 77.0));
    let p = render(&mut o, "magnifier");
    let shown = p
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| **px == marked)
        .count();
    // Enlarged eight times; zoomed out, the background only shows it
    // averaged with its neighbours.
    assert_eq!(shown, 64);
}
