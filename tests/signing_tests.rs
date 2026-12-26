//! Signed captures: what a saved file's signature holds, that it catches
//! every kind of tampering, and that it keeps nothing a Redact box hides.

use std::path::{Path, PathBuf};

use base64::Engine;
use screen_mark::capture::CapturedScreen;
use screen_mark::config::Config;
use screen_mark::export::write_image;
use screen_mark::geometry::{Color, Point, Size};
use screen_mark::history::Editable;
use screen_mark::overlay::selection::Selection;
use screen_mark::signing::{
    self, Crop, Envelope, Request, Signed, SigningKey, Source, Verdict, PNG_KEYWORD,
};
use screen_mark::state::OverlayState;
use screen_mark::tools::{Annotation, ShapeStyle};

const SECRET: &str = "hunter2-under-the-box";

/// Every test in this file signs with the key in one scratch folder, never
/// the real one.
fn home() -> PathBuf {
    static HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("sm-signing-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("SCREEN_MARK_HOME", &dir);
        dir
    })
    .clone()
}

fn scratch(name: &str) -> PathBuf {
    home();
    let dir = std::env::temp_dir().join(format!("sm-signing-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A capture where neighbouring pixels differ, with a few transparent ones
/// that still carry colour (straight alpha must survive the round trip).
fn noise(seed: u32, w: u32, h: u32) -> Vec<u8> {
    let mut state = seed.wrapping_mul(2654435761).max(1);
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for i in 0..w * h {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let alpha = match i % 37 {
            0 => 0,
            1 => 128,
            _ => 255,
        };
        out.extend_from_slice(&[state as u8, (state >> 8) as u8, (state >> 16) as u8, alpha]);
    }
    out
}

fn opaque(seed: u32, w: u32, h: u32) -> Vec<u8> {
    let mut p = noise(seed, w, h);
    for alpha in p.iter_mut().skip(3).step_by(4) {
        *alpha = 255;
    }
    p
}

fn arrow() -> Annotation {
    Annotation::Arrow {
        start: Point::new(2.0, 2.0),
        end: Point::new(20.0, 12.0),
        color: Color::red(),
        thickness: 3.0,
        style: ShapeStyle::Outline,
    }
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

fn marked_request(w: u32, h: u32) -> Request {
    let markup = Editable {
        pixels: opaque(1, w, h),
        width: w,
        height: h,
        // The box first: an arrow drawn before it and under it would be drawn
        // into the picture and left out of the list.
        anchors: None,
        annotations: vec![redact(10.0, 10.0, 8.0, 6.0), arrow()],
    };
    let crop = Crop {
        x: 5,
        y: 7,
        width: w,
        height: h,
        source_width: 200,
        source_height: 100,
    };
    Request::marked(Source::Screen, crop, Some(&markup))
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

/// Write a PNG of `pixels` carrying `chunks` as iTXt chunks with our
/// keyword: what someone editing a signed file by hand could produce.
fn png_with(path: &Path, pixels: &[u8], w: u32, h: u32, chunks: &[&str]) {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        for chunk in chunks {
            encoder
                .add_itxt_chunk(PNG_KEYWORD.to_string(), chunk.to_string())
                .unwrap();
        }
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(pixels).unwrap();
        writer.finish().unwrap();
    }
    std::fs::write(path, out).unwrap();
}

fn envelope_of(path: &Path) -> Envelope {
    let found = signing::png_signatures(&std::fs::read(path).unwrap());
    assert_eq!(found.len(), 1, "one signature in {}", path.display());
    serde_json::from_str(&found[0]).unwrap()
}

fn decoded(path: &Path) -> (Vec<u8>, u32, u32) {
    let img = image::open(path).unwrap().to_rgba8();
    let (w, h) = img.dimensions();
    (img.into_raw(), w, h)
}

fn verify(path: &Path) -> Verdict {
    signing::verify_file(path, &[]).unwrap()
}

fn is_invalid(v: &Verdict) -> bool {
    matches!(v, Verdict::Invalid { .. })
}

// ───────────── signed files check, in every lossless format ─────────────

#[test]
fn a_signed_png_verifies_and_names_the_key_that_signed_it() {
    let dir = scratch("png");
    let (w, h) = (24, 16);
    let pixels = noise(2, w, h);
    let path = dir.join("shot.png");
    let signed = write_image(&path, &pixels, w, h, Some(&marked_request(w, h))).unwrap();
    assert_eq!(signed, Signed::Signed);
    // The pixels are exactly the ones given, transparent ones included.
    assert_eq!(decoded(&path).0, pixels);

    let own = signing::own_fingerprint().expect("the key was made on first use");
    let Verdict::Valid {
        fingerprint,
        known,
        manifest,
    } = verify(&path)
    else {
        panic!("{:?}", verify(&path));
    };
    assert_eq!(fingerprint, own);
    assert!(!known, "no key is known until it is marked");
    assert_eq!(manifest.format, signing::MANIFEST_FORMAT);
    assert_eq!(manifest.app_version, env!("CARGO_PKG_VERSION"));
    assert_eq!((manifest.image.width, manifest.image.height), (w, h));
    assert_eq!(manifest.image.sha256, signing::pixel_digest(&pixels));
    assert_eq!(manifest.source, "screen");
    assert_eq!(manifest.crop.unwrap().source_width, 200);
    assert_eq!(manifest.marks.as_ref().unwrap().len(), 2);
    assert!(manifest.time.ends_with('Z'), "UTC: {}", manifest.time);

    // Marked as known, the same file is valid from a known key.
    let Verdict::Valid { known, .. } =
        signing::verify_file(&path, std::slice::from_ref(&own)).unwrap()
    else {
        panic!("still valid");
    };
    assert!(known);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn webp_and_bmp_carry_their_signature_in_a_file_beside_them() {
    let dir = scratch("beside");
    let (w, h) = (20, 12);
    let pixels = noise(3, w, h);
    for name in ["shot.webp", "shot.bmp"] {
        let path = dir.join(name);
        let signed = write_image(&path, &pixels, w, h, Some(&marked_request(w, h))).unwrap();
        assert_eq!(signed, Signed::Signed, "{name}");
        let beside = signing::sidecar_path(&path);
        assert_eq!(
            beside.file_name().unwrap().to_string_lossy(),
            format!("{name}.screen-mark-signature.json")
        );
        assert!(beside.is_file(), "{name}");
        assert_eq!(decoded(&path).0, pixels, "{name} keeps every pixel");
        assert!(
            matches!(verify(&path), Verdict::Valid { .. }),
            "{name}: {:?}",
            verify(&path)
        );
        // Without the file beside it, it's unsigned.
        std::fs::remove_file(&beside).unwrap();
        assert!(matches!(verify(&path), Verdict::Unsigned(_)), "{name}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn jpeg_saves_unsigned_and_says_so() {
    let dir = scratch("jpeg");
    let (w, h) = (16, 16);
    let path = dir.join("shot.jpg");
    let signed = write_image(&path, &opaque(4, w, h), w, h, Some(&marked_request(w, h))).unwrap();
    assert_eq!(signed, Signed::Unsigned(signing::JPEG_UNSIGNED.to_string()));
    assert!(path.is_file(), "the JPEG is still saved");
    assert!(!signing::sidecar_path(&path).exists());
    let Verdict::Unsigned(why) = verify(&path) else {
        panic!("{:?}", verify(&path));
    };
    assert!(why.contains("JPEG"), "{why}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nothing_is_signed_unless_the_caller_asks() {
    let dir = scratch("unasked");
    let (w, h) = (8, 8);
    let pixels = opaque(5, w, h);
    let png = dir.join("shot.png");
    assert_eq!(
        write_image(&png, &pixels, w, h, None).unwrap(),
        Signed::NotAsked
    );
    assert!(matches!(verify(&png), Verdict::Unsigned(_)));
    let (path, signed) =
        screen_mark::export::save_capture(&pixels, w, h, &dir.join("folder"), None).unwrap();
    assert_eq!(signed, Signed::NotAsked);
    assert!(matches!(verify(&path), Verdict::Unsigned(_)));
    // encode_png (History's clean image, Upload, Send) never signs.
    let bytes = screen_mark::export::encode_png(&pixels, w, h).unwrap();
    assert!(signing::png_signatures(&bytes).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unsigned_save_over_a_signed_webp_removes_the_old_signature() {
    let dir = scratch("stale");
    let (w, h) = (8, 8);
    let path = dir.join("shot.webp");
    write_image(&path, &opaque(6, w, h), w, h, Some(&marked_request(w, h))).unwrap();
    assert!(signing::sidecar_path(&path).is_file());
    write_image(&path, &opaque(7, w, h), w, h, None).unwrap();
    assert!(!signing::sidecar_path(&path).exists());
    assert!(matches!(verify(&path), Verdict::Unsigned(_)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_save_folder_on_finish_signs_when_asked() {
    let dir = scratch("finish");
    let (w, h) = (30, 20);
    let pixels = opaque(8, w, h);
    let request = Request::whole(Source::Screen, w, h);
    let (spec, _) = screen_mark::actions::finish_capture(
        &pixels,
        w,
        h,
        Some(&dir),
        false,
        false,
        Some(&request),
    );
    assert_eq!(spec.title, "Saved");
    let screen_mark::toast::Click::ShowFile(path) = spec.click.clone() else {
        panic!("{spec:?}");
    };
    let Verdict::Valid { manifest, .. } = verify(&path) else {
        panic!("{:?}", verify(&path));
    };
    assert_eq!(manifest.marks, Some(vec![]));
    let crop = manifest.crop.unwrap();
    assert_eq!((crop.x, crop.y, crop.width, crop.height), (0, 0, w, h));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_save_that_could_not_be_signed_says_so_in_its_popup() {
    let spec = screen_mark::toast::Spec::new(screen_mark::toast::Kind::Success, "Saved", "a.jpg");
    let spec = screen_mark::actions::note_signature(
        spec,
        &Signed::Unsigned(signing::JPEG_UNSIGNED.to_string()),
    );
    assert_eq!(spec.title, "Saved, not signed");
    assert_eq!(spec.detail, signing::JPEG_UNSIGNED);
    // An error stays the error it was.
    let failed =
        screen_mark::toast::Spec::new(screen_mark::toast::Kind::Error, "Couldn't save", "x");
    let failed = screen_mark::actions::note_signature(failed, &Signed::Unsigned("y".into()));
    assert_eq!(failed.title, "Couldn't save");
}

// ───────────── tampering ─────────────

/// A signed PNG of `w` x `h` and its pixels.
fn signed_png(dir: &Path, name: &str) -> (PathBuf, Vec<u8>, u32, u32) {
    let (w, h) = (24, 16);
    let pixels = noise(9, w, h);
    let path = dir.join(name);
    write_image(&path, &pixels, w, h, Some(&marked_request(w, h))).unwrap();
    assert!(matches!(verify(&path), Verdict::Valid { .. }));
    (path, pixels, w, h)
}

#[test]
fn edited_pixels_break_the_signature() {
    let dir = scratch("pixels");
    let (path, mut pixels, w, h) = signed_png(&dir, "shot.png");
    let envelope = signing::png_signatures(&std::fs::read(&path).unwrap()).remove(0);
    pixels[4 * 50] ^= 1; // one bit of one pixel
    png_with(&path, &pixels, w, h, &[&envelope]);
    let v = verify(&path);
    assert!(is_invalid(&v), "{v:?}");
    let Verdict::Invalid { fingerprint, why } = v else {
        unreachable!()
    };
    assert_eq!(fingerprint, signing::own_fingerprint());
    assert!(why.contains("pixels"), "{why}");

    // A WebP edited behind its signature's back.
    let webp = dir.join("shot.webp");
    write_image(&webp, &pixels, w, h, Some(&marked_request(w, h))).unwrap();
    pixels[4 * 51] ^= 1;
    image::RgbaImage::from_raw(w, h, pixels)
        .unwrap()
        .save_with_format(&webp, image::ImageFormat::WebP)
        .unwrap();
    assert!(is_invalid(&verify(&webp)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_edited_manifest_breaks_the_signature() {
    let dir = scratch("manifest");
    let (path, pixels, w, h) = signed_png(&dir, "shot.png");
    let mut envelope = envelope_of(&path);
    // Moved back an hour: still a well-formed manifest.
    let time = envelope.manifest.split("\"time\":\"").nth(1).unwrap()[..20].to_string();
    envelope.manifest = envelope.manifest.replace(&time, "2020-01-01T00:00:00Z");
    png_with(
        &path,
        &pixels,
        w,
        h,
        &[&serde_json::to_string(&envelope).unwrap()],
    );
    let v = verify(&path);
    assert!(is_invalid(&v), "{v:?}");

    // The crop moved.
    let (path, pixels, w, h) = signed_png(&dir, "crop.png");
    let mut envelope = envelope_of(&path);
    envelope.manifest = envelope.manifest.replace("\"x\":5", "\"x\":6");
    png_with(
        &path,
        &pixels,
        w,
        h,
        &[&serde_json::to_string(&envelope).unwrap()],
    );
    assert!(is_invalid(&verify(&path)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn removing_a_mark_from_the_manifest_breaks_the_signature() {
    let dir = scratch("marks");
    let (path, pixels, w, h) = signed_png(&dir, "shot.png");
    let mut envelope = envelope_of(&path);
    let mut manifest: serde_json::Value = serde_json::from_str(&envelope.manifest).unwrap();
    let marks = manifest["marks"].as_array_mut().unwrap();
    assert_eq!(marks.len(), 2);
    marks.retain(|m| m["kind"] != "redact");
    envelope.manifest = serde_json::to_string(&manifest).unwrap();
    png_with(
        &path,
        &pixels,
        w,
        h,
        &[&serde_json::to_string(&envelope).unwrap()],
    );
    let v = verify(&path);
    assert!(is_invalid(&v), "{v:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_swapped_key_is_caught() {
    let dir = scratch("key");
    let (path, pixels, w, h) = signed_png(&dir, "shot.png");
    let own = signing::own_fingerprint().unwrap();
    let (other, _) = SigningKey::generate().unwrap();
    let b64 = base64::engine::general_purpose::STANDARD;

    // Someone else's public key on this signature: it doesn't check.
    let mut envelope = envelope_of(&path);
    envelope.public_key = b64.encode(other.public_key());
    png_with(
        &path,
        &pixels,
        w,
        h,
        &[&serde_json::to_string(&envelope).unwrap()],
    );
    let Verdict::Invalid { fingerprint, .. } = verify(&path) else {
        panic!("{:?}", verify(&path));
    };
    assert_eq!(fingerprint, Some(other.fingerprint()));

    // Re-signed with their own key: valid, but from their key, which is
    // not the one marked as known.
    let resigned = signing::sign_with(
        &other,
        &pixels,
        w,
        h,
        &marked_request(w, h),
        "2026-12-16T12:00:00Z",
    )
    .unwrap();
    png_with(&path, &pixels, w, h, &[&resigned]);
    let Verdict::Valid {
        fingerprint, known, ..
    } = signing::verify_file(&path, std::slice::from_ref(&own)).unwrap()
    else {
        panic!("re-signed by another key");
    };
    assert_ne!(fingerprint, own);
    assert!(!known);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_stripped_manifest_reads_as_unsigned() {
    let dir = scratch("stripped");
    let (path, pixels, w, h) = signed_png(&dir, "shot.png");
    png_with(&path, &pixels, w, h, &[]);
    assert!(matches!(verify(&path), Verdict::Unsigned(_)));
    // A second signature added beside the first is refused, not guessed at.
    let (path, pixels, w, h) = signed_png(&dir, "twice.png");
    let envelope = signing::png_signatures(&std::fs::read(&path).unwrap()).remove(0);
    png_with(&path, &pixels, w, h, &[&envelope, &envelope]);
    assert!(is_invalid(&verify(&path)));
    // Garbage where the signature was.
    png_with(&path, &pixels, w, h, &["not a signature"]);
    assert!(is_invalid(&verify(&path)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_signature_recompressed_by_another_program_still_checks() {
    use std::io::Write;
    let dir = scratch("ztxt");
    let (path, pixels, w, h) = signed_png(&dir, "shot.png");
    let envelope = signing::png_signatures(&std::fs::read(&path).unwrap()).remove(0);
    let mut zipped = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    zipped.write_all(envelope.as_bytes()).unwrap();
    let zipped = zipped.finish().unwrap();
    // An iTXt chunk with the compression flag set, written by hand.
    let mut data = Vec::new();
    data.extend_from_slice(PNG_KEYWORD.as_bytes());
    data.extend_from_slice(&[0, 1, 0, 0, 0]);
    data.extend_from_slice(&zipped);
    let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
    chunk.extend_from_slice(b"iTXt");
    chunk.extend_from_slice(&data);
    chunk.extend_from_slice(&[0, 0, 0, 0]); // the CRC isn't what is checked
    png_with(&path, &pixels, w, h, &[]);
    let mut bytes = std::fs::read(&path).unwrap();
    let iend = bytes.len() - 12;
    bytes.splice(iend..iend, chunk);
    std::fs::write(&path, bytes).unwrap();
    assert!(
        matches!(verify(&path), Verdict::Valid { .. }),
        "{:?}",
        verify(&path)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ───────────── what a manifest may hold ─────────────

/// An overlay on a 120 x 90 capture whose pixels under the Redact box come
/// from `secret`, with a Text mark under the box (drawn first) holding the
/// secret string.
fn overlay(secret: u32) -> OverlayState {
    let (sw, sh) = (120u32, 90u32);
    let mut pixels = opaque(20, sw, sh);
    let hidden = opaque(secret, sw, sh);
    for y in 30..46 {
        for x in 40..70 {
            let i = ((y * sw + x) * 4) as usize;
            pixels[i..i + 4].copy_from_slice(&hidden[i..i + 4]);
        }
    }
    let screen = CapturedScreen {
        pixels,
        width: sw,
        height: sh,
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
        text(42.0, 32.0, SECRET),
        redact(40.0, 30.0, 30.0, 16.0),
        Annotation::Arrow {
            start: Point::new(32.0, 55.0),
            end: Point::new(45.0, 40.0),
            color: Color::red(),
            thickness: 3.0,
            style: ShapeStyle::Outline,
        },
    ];
    o
}

/// Save the overlay's selection signed, as the save dialog does, to `path`.
fn save_signed(o: &OverlayState, path: &Path) -> Request {
    let (pixels, w, h) = o.flattened_selection().unwrap();
    let markup = o.editable_selection();
    let request = Request::of_overlay(o, markup.as_ref()).unwrap();
    let signed = write_image(path, &pixels, w, h, Some(&request)).unwrap();
    assert_eq!(signed, Signed::Signed);
    request
}

#[test]
fn a_secret_under_a_redact_box_is_in_no_signed_output() {
    let dir = scratch("secret");
    for ext in ["png", "webp", "bmp"] {
        let one = dir.join(format!("one.{ext}"));
        let two = dir.join(format!("two.{ext}"));
        let request = save_signed(&overlay(21), &one);
        save_signed(&overlay(22), &two);

        // The Text mark under the box is drawn in, not listed; the box and
        // the arrow drawn after it are.
        let marks = request.marks.as_ref().unwrap();
        assert_eq!(marks.len(), 2, "{marks:?}");
        assert!(marks.iter().all(|m| !matches!(m, Annotation::Text { .. })));
        assert_eq!(request.unlisted_marks, 1);
        let crop = request.crop.unwrap();
        assert_eq!(
            (crop.x, crop.y, crop.width, crop.height, crop.source_width),
            (30, 20, 60, 40, 120)
        );

        // Neither the file nor its signature holds the string.
        for file in [one.clone(), signing::sidecar_path(&one)] {
            if let Ok(bytes) = std::fs::read(&file) {
                assert!(!contains(&bytes, SECRET), "{}", file.display());
            }
        }
        // Two captures that differ only under the box give the same pixels
        // and the same manifest, apart from when they were signed.
        assert_eq!(decoded(&one), decoded(&two), "{ext}");
        let manifest = |path: &Path| match verify(path) {
            Verdict::Valid { manifest, .. } => (manifest.image, manifest.crop, manifest.marks),
            other => panic!("{ext}: {other:?}"),
        };
        assert_eq!(manifest(&one), manifest(&two), "{ext}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_manifest_lists_exactly_what_history_keeps() {
    let o = overlay(23);
    let markup = o.editable_selection().unwrap();
    let request = Request::of_overlay(&o, Some(&markup)).unwrap();
    assert_eq!(request.marks.unwrap(), markup.scrubbed().annotations);
    assert_eq!(request.source, Source::Screen);
}

#[test]
fn a_one_press_screenshot_records_where_it_lies_in_the_desktop() {
    use screen_mark::display::Rect;
    // The right of two monitors, and a last region on a monitor left of
    // the main one, where the desktop starts at a negative x.
    let right = Crop::within(Rect::new(1920, 0, 1920, 1080), Rect::new(0, 0, 3840, 1080));
    assert_eq!(
        (right.x, right.y, right.width, right.height),
        (1920, 0, 1920, 1080)
    );
    assert_eq!((right.source_width, right.source_height), (3840, 1080));
    let region = Crop::within(
        Rect::new(-1000, 200, 300, 100),
        Rect::new(-1280, 0, 3200, 1080),
    );
    assert_eq!(
        (region.x, region.y, region.width, region.height),
        (280, 200, 300, 100)
    );
    assert_eq!((region.source_width, region.source_height), (3200, 1080));
    let whole = Crop::within(Rect::new(0, 0, 800, 600), Rect::new(0, 0, 800, 600));
    assert_eq!(Some(whole), Request::whole(Source::Screen, 800, 600).crop);
}

#[test]
fn an_image_opened_in_the_editor_says_so_and_crops_relative_to_it() {
    let mut o = overlay(24);
    o.canvas = Some(Selection {
        x: 10.0,
        y: 5.0,
        width: 100.0,
        height: 80.0,
    });
    let request = Request::of_overlay(&o, None).unwrap();
    assert_eq!(request.source, Source::Image);
    assert_eq!(
        request.crop,
        Some(Crop {
            x: 20,
            y: 15,
            width: 60,
            height: 40,
            source_width: 100,
            source_height: 80,
        })
    );
    assert_eq!(request.marks, Some(vec![]));
}

#[test]
fn history_save_as_signs_only_the_pixels_and_says_the_marks_were_not_recorded() {
    let dir = scratch("history");
    let (w, h) = (16, 12);
    let path = dir.join("copy.png");
    write_image(
        &path,
        &opaque(25, w, h),
        w,
        h,
        Some(&Request::from_history()),
    )
    .unwrap();
    let verdict = verify(&path);
    let Verdict::Valid { manifest, .. } = &verdict else {
        panic!("{verdict:?}");
    };
    assert_eq!(manifest.source, "history");
    assert_eq!(manifest.marks, None);
    assert_eq!(manifest.crop, None);
    let (_, lines) = signing::report(&verdict, None);
    let text = lines.join("\n");
    assert!(text.contains("Marks: not recorded"), "{text}");
    assert!(text.contains("Crop: not recorded"), "{text}");
    assert!(text.contains("saved from History"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

// ───────────── the key ─────────────

#[test]
fn the_key_is_made_once_even_when_several_copies_ask_at_the_same_moment() {
    let dir = scratch("race");
    let keys: Vec<String> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..12)
            .map(|_| s.spawn(|| signing::load_or_create_key(&dir).unwrap().fingerprint()))
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(keys.iter().all(|k| *k == keys[0]), "{keys:?}");
    // One key file and nothing left over.
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["signing-key.pk8".to_string()]);
    // And the same key next time.
    assert_eq!(
        signing::load_or_create_key(&dir).unwrap().fingerprint(),
        keys[0]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_damaged_key_is_reported_not_replaced() {
    let dir = scratch("damaged");
    std::fs::write(signing::key_path(&dir), b"not a key").unwrap();
    let err = signing::load_or_create_key(&dir).err().expect("refused");
    assert!(err.contains("damaged"), "{err}");
    assert_eq!(
        std::fs::read(signing::key_path(&dir)).unwrap(),
        b"not a key"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_key_lives_in_the_local_data_folder_beside_nothing_that_roams() {
    let home = home();
    assert_eq!(signing::data_dir(), Some(home.clone()));
    assert_eq!(signing::trust_path(), Some(home.join("trusted-keys.txt")));
    assert_eq!(signing::key_path(&home), home.join("signing-key.pk8"));
}

#[cfg(unix)]
#[test]
fn the_key_is_readable_by_its_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("private");
    signing::load_or_create_key(&dir).unwrap();
    let mode = std::fs::metadata(signing::key_path(&dir))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn the_key_is_readable_by_its_owner_only() {
    use windows::core::{HSTRING, PWSTR};
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{
        GetFileSecurityW, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    };

    let dir = scratch("private");
    signing::load_or_create_key(&dir).unwrap();
    let path = HSTRING::from(signing::key_path(&dir).as_os_str());
    // SAFETY: `buf` has the size Windows asked for, and the text it returns is freed once.
    let sddl = unsafe {
        let mut needed = 0u32;
        let _ = GetFileSecurityW(&path, DACL_SECURITY_INFORMATION.0, None, 0, &mut needed);
        let mut buf = vec![0u8; needed as usize];
        let sd = PSECURITY_DESCRIPTOR(buf.as_mut_ptr().cast());
        assert!(GetFileSecurityW(
            &path,
            DACL_SECURITY_INFORMATION.0,
            Some(sd),
            needed,
            &mut needed
        )
        .as_bool());
        let mut text = PWSTR::null();
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            sd,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut text,
            None,
        )
        .unwrap();
        let s = text.to_string().unwrap();
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        s
    };
    // Protected from inheriting the folder's entries; one entry, for the
    // file's owner.
    assert_eq!(sddl, "D:P(A;;FA;;;OW)");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_updaters_keys_are_not_the_signing_key() {
    let own = signing::load_or_create_key(&home()).unwrap();
    for key in screen_mark::update::keys::trusted() {
        assert_ne!(signing::fingerprint(key.as_ref()), own.fingerprint());
    }
}

// ───────────── keys marked as known ─────────────

#[test]
fn keys_are_marked_as_known_and_forgotten_by_fingerprint() {
    home();
    let (key, _) = SigningKey::generate().unwrap();
    let fp = key.fingerprint();
    // As people type it: in groups, in capitals.
    let typed: String = fp
        .to_uppercase()
        .as_bytes()
        .chunks(4)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(signing::trust(&typed), Ok(true));
    assert_eq!(signing::trust(&fp), Ok(false), "already known");
    assert!(signing::trusted_keys().contains(&fp));
    assert_eq!(signing::untrust(&fp), Ok(true));
    assert!(!signing::trusted_keys().contains(&fp));
    assert_eq!(signing::untrust(&fp), Ok(false));
    assert!(signing::trust("abc").is_err());
    assert!(signing::trust(&"g".repeat(64)).is_err());
}

#[test]
fn the_list_of_known_keys_skips_comments_and_junk() {
    let fp = "a".repeat(64);
    let text = format!("# comment\n\n{fp}  my phone\nnot-a-key\n#{fp}\n");
    assert_eq!(signing::parse_trusted(&text), vec![fp]);
}

// ───────────── what `screen-mark verify` prints ─────────────

#[test]
fn verify_says_one_of_four_things_and_shows_the_fingerprint() {
    let fp = "b".repeat(64);
    let dir = scratch("report");
    let (path, ..) = signed_png(&dir, "shot.png");
    let Verdict::Valid { manifest, .. } = verify(&path) else {
        panic!()
    };
    let cases = [
        (
            Verdict::Unsigned("the file has no Screen Mark signature".into()),
            5,
            "[i] Unsigned",
        ),
        (
            Verdict::Invalid {
                fingerprint: Some(fp.clone()),
                why: "the pixels have changed since it was signed".into(),
            },
            3,
            "[x] Signature invalid",
        ),
        (
            Verdict::Valid {
                fingerprint: fp.clone(),
                known: false,
                manifest: manifest.clone(),
            },
            4,
            "[!] Valid, from an unknown key",
        ),
        (
            Verdict::Valid {
                fingerprint: fp.clone(),
                known: true,
                manifest,
            },
            0,
            "[ok] Valid, from a key you marked as known",
        ),
    ];
    for (verdict, code, first) in cases {
        let (got, lines) = signing::report(&verdict, Some(&fp));
        assert_eq!(got, code, "{lines:?}");
        assert!(lines[0].starts_with(first), "{lines:?}");
        if !matches!(verdict, Verdict::Unsigned(_)) {
            let text = lines.join("\n");
            assert!(text.contains(&format!("Key fingerprint: {fp}")), "{text}");
            assert!(text.contains("on this computer"), "{text}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_manifest_lists_its_marks_by_kind_and_counts_the_ones_drawn_in() {
    let dir = scratch("listing");
    let path = dir.join("shot.png");
    save_signed(&overlay(26), &path);
    let verdict = verify(&path);
    let (_, lines) = signing::report(&verdict, None);
    let text = lines.join("\n");
    assert!(text.contains("Marks: 2 (1 redact, 1 arrow)"), "{text}");
    assert!(text.contains("Plus 1 drawn into the picture"), "{text}");
    assert!(
        text.contains("Crop: 60 x 40 at 30, 20 of 120 x 90"),
        "{text}"
    );
    assert!(!text.contains(SECRET));
    let _ = std::fs::remove_dir_all(&dir);
}
