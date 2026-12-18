//! What History keeps of a capture: nothing a Redact box hides, and nothing
//! the crop cut away, in the markup that keeps it editable.

use screen_mark::capture::CapturedScreen;
use screen_mark::config::Config;
use screen_mark::geometry::{Color, Point, Size};
use screen_mark::history::{load_editable, markup_path, write_markup, Editable};
use screen_mark::overlay::selection::Selection;
use screen_mark::state::OverlayState;
use screen_mark::tools::{Annotation, ShapeStyle};

const W: u32 = 80;
const H: u32 = 60;
const BLACK: [u8; 4] = [0, 0, 0, 255];

/// A capture where every pixel is different, seeded so two captures can
/// differ in a chosen area only.
fn noise(seed: u32, w: u32, h: u32) -> Vec<u8> {
    let mut state = seed.wrapping_mul(2654435761).max(1);
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..w * h {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        out.extend_from_slice(&[state as u8, (state >> 8) as u8, (state >> 16) as u8, 255]);
    }
    out
}

/// `base` (`w` wide) with the pixels inside (x0..x1, y0..y1) taken from
/// `secret`.
fn with_secret(
    base: &[u8],
    secret: &[u8],
    w: u32,
    (x0, y0, x1, y1): (u32, u32, u32, u32),
) -> Vec<u8> {
    let mut out = base.to_vec();
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y * w + x) * 4) as usize;
            out[i..i + 4].copy_from_slice(&secret[i..i + 4]);
        }
    }
    out
}

fn pixel(image: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [image[i], image[i + 1], image[i + 2], image[i + 3]]
}

fn redact(x: f32, y: f32, w: f32, h: f32) -> Annotation {
    Annotation::Redact {
        top_left: Point::new(x, y),
        size: Size::new(w, h),
        color: Color::new(0.0, 0.0, 0.0, 1.0),
    }
}

fn text(x: f32, y: f32, s: &str) -> Annotation {
    Annotation::Text {
        position: Point::new(x, y),
        text: s.to_string(),
        color: Color::red(),
        font_size: 12.0,
    }
}

fn arrow(from: (f32, f32), to: (f32, f32)) -> Annotation {
    Annotation::Arrow {
        start: Point::new(from.0, from.1),
        end: Point::new(to.0, to.1),
        color: Color::red(),
        thickness: 3.0,
        style: ShapeStyle::Outline,
    }
}

fn rectangle(x: f32, y: f32, w: f32, h: f32) -> Annotation {
    Annotation::Rectangle {
        top_left: Point::new(x, y),
        size: Size::new(w, h),
        color: Color::red(),
        thickness: 2.0,
        style: ShapeStyle::Outline,
    }
}

fn pixelate(x: f32, y: f32, w: f32, h: f32) -> Annotation {
    Annotation::Pixelate {
        top_left: Point::new(x, y),
        size: Size::new(w, h),
        block_size: 8,
    }
}

fn spotlight(x: f32, y: f32, w: f32, h: f32) -> Annotation {
    Annotation::Spotlight {
        top_left: Point::new(x, y),
        size: Size::new(w, h),
    }
}

fn editable(pixels: Vec<u8>, annotations: Vec<Annotation>) -> Editable {
    Editable {
        pixels,
        width: W,
        height: H,
        anchors: None,
        annotations,
    }
}

/// A fresh folder for one test's History files.
fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "screen-mark-redact-history-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Write `e` as History's markup for a capture in `dir`, and return the
/// markup file's bytes (empty when none was kept).
fn kept_markup(dir: &std::path::Path, e: &Editable) -> Vec<u8> {
    let png = dir.join("capture.png");
    write_markup(&png, e).unwrap();
    std::fs::read(markup_path(&png)).unwrap_or_default()
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

#[test]
fn a_redact_box_blacks_out_the_whole_pixels_under_it_in_the_kept_image() {
    let clean = noise(1, W, H);
    // Edges inside pixels: the whole pixel under each edge goes.
    let kept = editable(clean.clone(), vec![redact(10.5, 8.5, 12.2, 6.3)]).scrubbed();
    for y in 0..H {
        for x in 0..W {
            let inside = (10..23).contains(&x) && (8..15).contains(&y);
            let want = if inside {
                BLACK
            } else {
                pixel(&clean, W, x, y)
            };
            assert_eq!(pixel(&kept.pixels, W, x, y), want, "at ({x}, {y})");
        }
    }
    assert_eq!(kept.annotations, vec![redact(10.5, 8.5, 12.2, 6.3)]);
}

#[test]
fn what_is_kept_does_not_depend_on_what_a_redact_box_hides() {
    let base = noise(2, W, H);
    let hidden = (20, 20, 40, 36);
    let one = with_secret(&base, &noise(3, W, H), W, hidden);
    let two = with_secret(&base, &noise(4, W, H), W, hidden);
    // A Text mark and a Pixelate drawn before the box, the Pixelate's cells
    // across its edge, and an arrow drawn after it.
    let marks = vec![
        text(22.0, 22.0, "hunter2"),
        pixelate(12.0, 16.0, 16.0, 16.0),
        redact(20.0, 20.0, 20.0, 16.0),
        arrow((10.0, 50.0), (30.0, 28.0)),
    ];
    let a = editable(one, marks.clone()).scrubbed();
    let b = editable(two, marks).scrubbed();
    assert_eq!(a, b);
    assert_eq!(
        kept_markup(
            &scratch("depend-a"),
            &editable(a.pixels.clone(), a.annotations.clone())
        ),
        kept_markup(&scratch("depend-b"), &editable(b.pixels, b.annotations)),
    );
}

#[test]
fn a_pixelate_across_a_box_edge_averages_the_box_not_what_it_hides() {
    let base = noise(5, W, H);
    let hidden = (20, 20, 40, 36);
    let one = with_secret(&base, &noise(6, W, H), W, hidden);
    let two = with_secret(&base, &noise(7, W, H), W, hidden);
    // Drawn before the box, so it is burned in; its cells reach into the box.
    let marks = vec![
        pixelate(12.0, 16.0, 16.0, 16.0),
        redact(20.0, 20.0, 20.0, 16.0),
    ];
    let a = editable(one, marks.clone()).scrubbed();
    let b = editable(two, marks).scrubbed();
    assert_eq!(a.pixels, b.pixels);
    assert_eq!(a.annotations, vec![redact(20.0, 20.0, 20.0, 16.0)]);
}

#[test]
fn a_text_mark_under_a_redact_box_is_burned_in_and_dropped() {
    let dir = scratch("text-under");
    let e = editable(
        noise(8, W, H),
        vec![text(22.0, 22.0, "hunter2"), redact(20.0, 20.0, 40.0, 16.0)],
    );
    let kept = e.scrubbed();
    assert_eq!(kept.annotations, vec![redact(20.0, 20.0, 40.0, 16.0)]);
    // Drawn in first, then blacked out: nothing of it shows once the box
    // moves.
    for y in 20..36 {
        for x in 20..60 {
            assert_eq!(pixel(&kept.pixels, W, x, y), BLACK, "at ({x}, {y})");
        }
    }
    let file = kept_markup(&dir, &e);
    assert!(!file.is_empty(), "the box is still editable");
    assert!(!contains(&file, "hunter2"));
}

#[test]
fn a_mark_drawn_over_a_redact_box_stays_editable() {
    let marks = vec![
        redact(20.0, 20.0, 20.0, 16.0),
        arrow((10.0, 50.0), (30.0, 28.0)),
    ];
    let kept = editable(noise(9, W, H), marks.clone()).scrubbed();
    assert_eq!(kept.annotations, marks);
}

#[test]
fn marks_away_from_redact_boxes_and_the_edges_stay_editable() {
    let clean = noise(10, W, H);
    let marks = vec![rectangle(5.0, 5.0, 20.0, 10.0), text(40.0, 40.0, "ok")];
    let kept = editable(clean.clone(), marks.clone()).scrubbed();
    assert_eq!(kept.annotations, marks);
    assert_eq!(kept.pixels, clean, "nothing is drawn into the clean image");
}

#[test]
fn a_mark_the_crop_cuts_is_burned_in_and_dropped() {
    let dir = scratch("cut");
    let clean = noise(11, W, H);
    // Only "pw:" or so fits inside the image.
    let e = editable(
        clean.clone(),
        vec![text(W as f32 - 14.0, 20.0, "pw: hunter2")],
    );
    let kept = e.scrubbed();
    assert!(kept.annotations.is_empty(), "{:?}", kept.annotations);
    assert_ne!(kept.pixels, clean, "what shows of it is burned in");
    assert!(!contains(&kept_markup(&dir, &e), "hunter2"));
}

#[test]
fn a_mark_entirely_outside_the_image_is_not_kept() {
    let clean = noise(12, W, H);
    let kept = editable(
        clean.clone(),
        vec![
            text(W as f32 + 10.0, 20.0, "hunter2"),
            rectangle(5.0, 5.0, 10.0, 10.0),
        ],
    )
    .scrubbed();
    assert_eq!(kept.annotations, vec![rectangle(5.0, 5.0, 10.0, 10.0)]);
    assert_eq!(kept.pixels, clean);
}

#[test]
fn a_redact_box_the_crop_cuts_stays_a_box_cut_to_the_image() {
    let kept = editable(noise(13, W, H), vec![redact(-5.0, -4.0, 20.0, 14.0)]).scrubbed();
    assert_eq!(kept.annotations, vec![redact(0.0, 0.0, 15.0, 10.0)]);
    assert_eq!(pixel(&kept.pixels, W, 0, 0), BLACK);
    assert_eq!(pixel(&kept.pixels, W, 14, 9), BLACK);
}

#[test]
fn a_redact_box_entirely_outside_the_image_is_not_kept() {
    let clean = noise(14, W, H);
    let kept = editable(clean.clone(), vec![redact(-30.0, 5.0, 20.0, 10.0)]).scrubbed();
    assert!(kept.annotations.is_empty());
    assert_eq!(kept.pixels, clean);
}

#[test]
fn overlapping_redact_boxes_both_stay_boxes() {
    let marks = vec![
        redact(10.0, 10.0, 20.0, 10.0),
        redact(25.0, 12.0, 20.0, 10.0),
    ];
    let kept = editable(noise(15, W, H), marks.clone()).scrubbed();
    assert_eq!(kept.annotations, marks);
}

#[test]
fn spotlights_stay_even_when_cut_or_outside_the_image() {
    let clean = noise(16, W, H);
    let marks = vec![
        spotlight(-10.0, 10.0, 30.0, 20.0),
        spotlight(W as f32 + 5.0, 5.0, 10.0, 10.0),
    ];
    let kept = editable(clean.clone(), marks.clone()).scrubbed();
    assert_eq!(kept.annotations, marks);
    assert_eq!(kept.pixels, clean, "a Spotlight is never burned in");
}

#[test]
fn with_every_mark_burned_in_no_markup_is_kept() {
    let dir = scratch("all-burned");
    let e = editable(
        noise(17, W, H),
        vec![text(W as f32 - 14.0, 20.0, "pw: hunter2")],
    );
    assert!(kept_markup(&dir, &e).is_empty());
    assert!(!markup_path(&dir.join("capture.png")).exists());
}

#[test]
fn scrubbing_again_changes_nothing() {
    let marks = vec![
        text(22.0, 22.0, "hunter2"),
        pixelate(12.0, 16.0, 16.0, 16.0),
        redact(20.0, 20.0, 20.0, 16.0),
        arrow((10.0, 50.0), (30.0, 28.0)),
        text(W as f32 - 14.0, 40.0, "pw: hunter2"),
        redact(-5.0, -4.0, 20.0, 14.0),
    ];
    let once = editable(noise(18, W, H), marks).scrubbed();
    assert_eq!(once.scrubbed(), once);
}

// ───────────── through the overlay: History, its picture, OCR ─────────────

/// An overlay on a `SW` x `SH` capture whose pixels under (40..70, 30..46)
/// come from `secret`, with a Text mark and a Redact box over them and a
/// selection around them.
const SW: u32 = 120;
const SH: u32 = 90;
const HIDDEN: (u32, u32, u32, u32) = (40, 30, 70, 46);

fn overlay(secret: u32) -> OverlayState {
    let base = noise(20, SW, SH);
    let pixels = with_secret(&base, &noise(secret, SW, SH), SW, HIDDEN);
    let screen = CapturedScreen {
        pixels,
        width: SW,
        height: SH,
        x_offset: 0,
        y_offset: 0,
        scale_factor: 1.0,
    };
    let mut o = OverlayState::new(screen, &Config::default());
    o.selection = Some(Selection {
        x: 30.0,
        y: 20.0,
        width: 60.0,
        height: 40.0,
    });
    o.annotations = vec![
        text(42.0, 32.0, "hunter2"),
        redact(40.0, 30.0, 30.0, 16.0),
        arrow((32.0, 55.0), (45.0, 40.0)),
    ];
    o
}

#[test]
fn history_keeps_nothing_of_a_secret_under_a_redact_box() {
    let dir = scratch("overlay");
    let (one, two) = (overlay(21), overlay(22));
    // The History picture.
    assert_eq!(one.flattened_selection(), two.flattened_selection());
    // The markup that keeps it editable.
    let file = kept_markup(&dir, &one.editable_selection().unwrap());
    assert!(!contains(&file, "hunter2"));
    let png = dir.join("capture.png");
    let reopened = load_editable(&png).unwrap();
    let other = scratch("overlay-two");
    kept_markup(&other, &two.editable_selection().unwrap());
    assert_eq!(reopened, load_editable(&other.join("capture.png")).unwrap());
}

#[test]
fn ocr_reads_the_selection_with_redact_boxes_applied() {
    let (one, two) = (overlay(23), overlay(24));
    let (a, w, h) = one.redacted_selection().unwrap();
    assert_eq!((w, h), (60, 40));
    assert_eq!(Some((a.clone(), w, h)), two.redacted_selection());
    // Only the boxes are drawn: the rest is the capture as it was.
    let (raw, _, _) = one.raw_selection().unwrap();
    assert_eq!(pixel(&a, w, 2, 2), pixel(&raw, w, 2, 2));
    assert_eq!(pixel(&a, w, 15, 15), BLACK);
}

/// Marking up a 3840 x 2160 image on a 1920 x 1080 screen, shown at half
/// size: the pixels under (3000..3300, 1800..1900) come from `secret`, with
/// a Text mark and a Redact box over them.
fn large_image(secret: u32) -> OverlayState {
    let (w, h) = (3840, 2160);
    let hidden = (3000, 1800, 3300, 1900);
    let image = Editable {
        pixels: with_secret(&noise(30, w, h), &noise(secret, w, h), w, hidden),
        width: w,
        height: h,
        anchors: None,
        annotations: vec![
            text(3010.0, 1810.0, "hunter2"),
            redact(3000.0, 1800.0, 300.0, 100.0),
            arrow((2900.0, 2000.0), (3100.0, 1850.0)),
        ],
    };
    screen_mark::editor::open(image, 1920, 1080, (90, 90, 90), &Config::default())
}

#[test]
fn a_large_image_keeps_nothing_of_a_secret_under_a_redact_box_at_its_own_size() {
    let (one, two) = (large_image(31), large_image(32));
    assert_eq!(one.view.zoom, 0.5);
    // Copy, save and the History picture: full size, and the same.
    let (a, w, h) = one.flattened_selection().unwrap();
    assert_eq!((w, h), (3840, 2160));
    assert!(Some((a, w, h)) == two.flattened_selection());
    assert_eq!(
        pixel(&one.flattened_selection().unwrap().0, w, 3150, 1850),
        BLACK
    );
    // What OCR reads.
    let (r, rw, rh) = one.redacted_selection().unwrap();
    assert_eq!((rw, rh), (3840, 2160));
    assert!(Some((r, rw, rh)) == two.redacted_selection());
    // The markup that keeps it editable.
    let dir = scratch("large");
    let file = kept_markup(&dir, &one.editable_selection().unwrap());
    assert!(!contains(&file, "hunter2"));
    let reopened = load_editable(&dir.join("capture.png")).unwrap();
    assert_eq!((reopened.width, reopened.height), (3840, 2160));
    let other = scratch("large-two");
    kept_markup(&other, &two.editable_selection().unwrap());
    assert!(reopened == load_editable(&other.join("capture.png")).unwrap());
}

#[test]
fn a_large_image_cropped_while_zoomed_keeps_nothing_under_the_box_either() {
    let (mut one, mut two) = (large_image(33), large_image(34));
    for o in [&mut one, &mut two] {
        o.view = screen_mark::view::View {
            zoom: 3.0,
            x: -8900.0,
            y: -5300.0,
        };
        o.selection = Some(Selection {
            x: 2950.0,
            y: 1780.0,
            width: 300.0,
            height: 200.0,
        });
    }
    let (a, w, h) = one.flattened_selection().unwrap();
    assert_eq!((w, h), (300, 200));
    assert!(Some((a, w, h)) == two.flattened_selection());
    assert!(one.redacted_selection() == two.redacted_selection());
}

#[test]
fn saved_files_their_history_copies_and_pins_keep_nothing_under_a_redact_box() {
    use screen_mark::export::write_image;
    use screen_mark::history::save_to_history_from_file;
    let home = scratch("saved-home");
    std::env::set_var("SCREEN_MARK_HOME", &home);
    let (one, two) = (overlay(25), overlay(26));
    let (a, w, h) = one.flattened_selection().unwrap();
    let (b, _, _) = two.flattened_selection().unwrap();
    let (dir_a, dir_b) = (scratch("saved-a"), scratch("saved-b"));
    for ext in ["png", "jpg", "webp", "bmp"] {
        let (file_a, file_b) = (
            dir_a.join(format!("shot.{ext}")),
            dir_b.join(format!("shot.{ext}")),
        );
        write_image(&file_a, &a, w, h, None).unwrap();
        write_image(&file_b, &b, w, h, None).unwrap();
        assert_eq!(
            std::fs::read(&file_a).unwrap(),
            std::fs::read(&file_b).unwrap(),
            "the saved {ext}"
        );
        // History's copy: the file's bytes for a PNG, encoded from the
        // pixels for the rest.
        let kept_a = save_to_history_from_file(&file_a, &a, w, h).unwrap();
        let kept_b = save_to_history_from_file(&file_b, &b, w, h).unwrap();
        assert_eq!(
            std::fs::read(&kept_a).unwrap(),
            std::fs::read(&kept_b).unwrap(),
            "History's copy of the {ext}"
        );
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    // A pin, fit to a screen smaller than the capture, at every zoom.
    let monitor = screen_mark::display::Monitor {
        area: screen_mark::display::Rect::new(0, 0, 50, 30),
        work: screen_mark::display::Rect::new(0, 0, 50, 30),
    };
    let mut view = screen_mark::pin::PinView::open(w, h, &monitor);
    for _ in 0..4 {
        assert_eq!(view.render(&a, (1, 2, 3)), view.render(&b, (1, 2, 3)));
        view.zoom_by(0.8, (5.0, 5.0));
    }
    std::env::remove_var("SCREEN_MARK_HOME");
    for d in [home, dir_a, dir_b] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// A recorded snapshot of the 80 x 60 capture: an edit box named `name`
/// at (20, 10) 40 x 20, in a window filling the capture.
fn snapshot_naming(name: &str) -> screen_mark::anchors::Snapshot {
    use screen_mark::anchors::{Node, Private, Rect, Snapshot, WindowIdentity};
    let mut s = Snapshot::of_windows([Rect::new(0, 0, W as i32, H as i32)]);
    let node = |parent, control_type, bounds: Rect| Node {
        parent,
        control_type,
        bounds,
        offscreen: false,
        name: None,
        automation_id: None,
    };
    let mut field = node(Some(0), 50004, Rect::new(20, 10, 40, 20));
    field.name = Some(Private::new(name));
    field.automation_id = Some(Private::new(name));
    s.add_tree(
        0,
        WindowIdentity {
            process: "planted-app.exe".into(),
            class: "PlantedClass".into(),
            dpi: 96,
        },
        vec![
            node(None, 50032, Rect::new(0, 0, W as i32, H as i32)),
            field,
        ],
    );
    s
}

/// Every file History writes for `e`, the picture and the markup, as
/// bytes.
fn history_files(dir: &std::path::Path, e: &Editable) -> Vec<Vec<u8>> {
    let png = dir.join("capture.png");
    let flat =
        screen_mark::export::flatten_annotations(&e.pixels, e.width, e.height, &e.annotations);
    std::fs::write(
        &png,
        screen_mark::export::encode_png(&flat, e.width, e.height).unwrap(),
    )
    .unwrap();
    write_markup(&png, e).unwrap();
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|f| std::fs::read(f.path()).unwrap())
        .collect()
}

#[test]
fn an_element_name_under_a_redact_box_is_in_no_file_history_writes() {
    let dir = scratch("element-redact");
    let mut e = editable(
        noise(41, W, H),
        vec![
            rectangle(18.0, 8.0, 44.0, 24.0),
            redact(20.0, 10.0, 40.0, 20.0),
            arrow((70.0, 50.0), (50.0, 15.0)),
        ],
    );
    e.anchors = Some(snapshot_naming("hunter2"));
    let files = history_files(&dir, &e);
    assert_eq!(files.len(), 2, "the picture and its markup");
    for file in &files {
        for planted in ["hunter2", "planted-app.exe", "PlantedClass"] {
            assert!(!contains(file, planted), "{planted}");
        }
    }
}

#[test]
fn an_element_name_under_a_pixelate_box_is_in_no_file_history_writes() {
    let dir = scratch("element-pixelate");
    let mut e = editable(
        noise(42, W, H),
        vec![
            rectangle(18.0, 8.0, 44.0, 24.0),
            pixelate(20.0, 10.0, 40.0, 20.0),
        ],
    );
    e.anchors = Some(snapshot_naming("hunter2"));
    let files = history_files(&dir, &e);
    assert_eq!(files.len(), 2, "the picture and its markup");
    for file in &files {
        assert!(!contains(file, "hunter2"));
    }
    // The element is kept, by its type and place.
    let back = load_editable(&dir.join("capture.png")).unwrap();
    let kept = back.anchors.expect("anchored without its name");
    assert_eq!(kept.elements.len(), 1);
    assert_eq!(kept.elements[0].control_type, 50004);
}
