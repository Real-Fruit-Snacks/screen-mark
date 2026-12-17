//! One size budget for the whole app, tested at each limit's last pixel.

use image::ImageFormat::{Bmp, Jpeg, Png, WebP};
use screen_mark::budget::{self, check, format_holds, ReadError, MAX_AREA, MAX_BYTES, MAX_SIDE};

#[test]
fn the_longest_side_is_taken_up_to_its_last_pixel() {
    assert!(check(MAX_SIDE, 1).is_ok());
    assert!(check(1, MAX_SIDE).is_ok());
    let err = check(MAX_SIDE + 1, 1).unwrap_err();
    assert!(
        err.starts_with("65536 \u{00d7} 1") && err.contains("65,535 pixels a side"),
        "{err}"
    );
    assert!(check(1, MAX_SIDE + 1).is_err());
}

#[test]
fn the_largest_area_is_taken_up_to_its_last_pixel() {
    assert_eq!(MAX_AREA, 16_384 * 8_192);
    assert!(check(16_384, 8_192).is_ok());
    let err = check(16_384, 8_193).unwrap_err();
    assert!(err.contains("134 million pixels"), "{err}");
    // As tall as the longest side allows, the area decides the width.
    assert!(check(2_048, MAX_SIDE).is_ok());
    assert!(check(2_049, MAX_SIDE).is_err());
    // A page 1,920 wide stops at the longest side, not the area.
    assert!(check(1_920, MAX_SIDE).is_ok());
    assert!(check(0, 10).is_err());
    assert!(check(10, 0).is_err());
}

#[test]
fn the_tallest_image_at_a_width_is_the_last_one_the_budget_takes() {
    use budget::max_height;
    assert_eq!(max_height(1_920), MAX_SIDE);
    assert_eq!(max_height(2_048), MAX_SIDE);
    assert_eq!(max_height(2_049), 65_504);
    assert_eq!(max_height(16_384), 8_192);
    assert_eq!(max_height(MAX_SIDE), 2_048);
    for w in [1, 800, 1_920, 2_048, 2_049, 3_840, 16_384, 40_000, MAX_SIDE] {
        let h = max_height(w);
        assert!(check(w, h).is_ok(), "{w} x {h}");
        assert!(check(w, h + 1).is_err(), "{w} x {}", h + 1);
    }
    assert_eq!(max_height(0), 0);
    assert_eq!(max_height(MAX_SIDE + 1), 0);
}

#[test]
fn an_image_at_the_budget_fits_the_image_crates_own_decode_limit() {
    // One RGBA copy at the largest area is exactly the memory budget,
    // which is what the image crate decodes by default.
    assert_eq!(MAX_AREA * 4, MAX_BYTES);
    assert_eq!(image::Limits::default().max_alloc, Some(MAX_BYTES));
    let mut limits = budget::decode_limits();
    assert!(limits.reserve(MAX_BYTES).is_ok());
    assert!(limits.reserve(1).is_err());
    // Byte offsets into the largest RGBA buffer stay far below 4 GiB, where
    // the u32 arithmetic in export::crop_and_flatten would wrap.
    const { assert!(MAX_BYTES * 8 <= 1 << 32) };
}

#[test]
fn each_format_holds_up_to_its_own_limit() {
    for (format, side) in [(Jpeg, 65_535u32), (WebP, 16_383)] {
        assert!(format_holds(format, side, 1).is_ok(), "{format:?}");
        assert!(format_holds(format, 1, side).is_ok(), "{format:?}");
        let err = format_holds(format, side + 1, 1).unwrap_err();
        assert!(err.contains("Save it as PNG instead"), "{err}");
        assert!(format_holds(format, 1, side + 1).is_err(), "{format:?}");
    }
    let err = format_holds(WebP, 20_000, 1_080).unwrap_err();
    assert!(
        err.starts_with("WebP holds at most 16,383 pixels a side")
            && err.contains("20000 \u{00d7} 1080"),
        "{err}"
    );
    // PNG stores each side as a signed 32-bit number.
    assert!(format_holds(Png, i32::MAX as u32, 1).is_ok());
    assert!(format_holds(Png, i32::MAX as u32 + 1, 1).is_err());
    // A 32-bit BMP stores its file size in 32 bits: 122 bytes of headers
    // and 4 a pixel.
    assert!(format_holds(Bmp, 32_768, 32_767).is_ok());
    let err = format_holds(Bmp, 32_768, 32_768).unwrap_err();
    assert!(err.contains("4 GB") && err.contains("PNG instead"), "{err}");
}

#[test]
fn every_image_in_the_budget_saves_as_png_jpeg_or_bmp() {
    for (w, h) in [(MAX_SIDE, 2_048), (2_048, MAX_SIDE), (16_384, 8_192)] {
        for format in [Png, Jpeg, Bmp] {
            assert!(format_holds(format, w, h).is_ok(), "{format:?} {w}x{h}");
        }
    }
}

// ───────────── reading files ─────────────

fn scratch(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("sm-budget-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A PNG that says it is `w` x `h` but holds no real pixels: enough to
/// check what is refused from the header alone, without the memory a real
/// one would take.
fn png_header(w: u32, h: u32, depth: u8, color: u8) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&crc.sum().to_be_bytes());
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[depth, color, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    // An empty zlib stream: not one row.
    chunk(
        &mut out,
        b"IDAT",
        &[0x78, 0x9c, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01],
    );
    chunk(&mut out, b"IEND", &[]);
    out
}

fn too_big(result: Result<image::RgbaImage, ReadError>) -> String {
    match result {
        Err(ReadError::TooBig(why)) => why,
        Err(e) => panic!("expected too big, got {e:?}"),
        Ok(i) => panic!("expected too big, got {}x{}", i.width(), i.height()),
    }
}

#[test]
fn a_file_past_the_budget_is_refused_from_its_header() {
    let dir = scratch("header");
    let at = |name: &str, bytes: Vec<u8>| {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    };

    // RGBA, 8 bits.
    let why = too_big(budget::open(&at("wide.png", png_header(65_536, 1, 8, 6))));
    assert!(why.starts_with("65536 \u{00d7} 1"), "{why}");
    let why = too_big(budget::open(&at("tall.png", png_header(1, 65_536, 8, 6))));
    assert!(why.starts_with("1 \u{00d7} 65536"), "{why}");
    // Grey, 8 bits: the area counts, not the bytes.
    let why = too_big(budget::open(&at(
        "area.png",
        png_header(16_384, 8_193, 8, 0),
    )));
    assert!(why.contains("134 million"), "{why}");
    // RGBA, 16 bits: within the area, but 8 bytes a pixel is more memory
    // than the budget, one pixel row past it.
    let why = too_big(budget::open(&at(
        "deep.png",
        png_header(8_192, 8_193, 16, 6),
    )));
    assert!(why.contains("512 MB"), "{why}");
    // Exactly the budget's memory gets past the checks, and only then
    // fails on the missing pixels.
    match budget::open(&at("deep-at.png", png_header(8_192, 8_192, 16, 6))) {
        Err(ReadError::Decode(_)) => {}
        other => panic!("expected a decode error, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_at_the_longest_side_opens() {
    let dir = scratch("side");
    for (w, h) in [(MAX_SIDE, 1), (1, MAX_SIDE)] {
        let pixels: Vec<u8> = (0..w * h).flat_map(|i| [i as u8, 7, 9, 255]).collect();
        let path = dir.join(format!("{w}x{h}.png"));
        image::RgbaImage::from_raw(w, h, pixels.clone())
            .unwrap()
            .save(&path)
            .unwrap();
        let back = budget::open(&path).unwrap();
        assert_eq!(back.dimensions(), (w, h));
        assert_eq!(back.into_raw(), pixels);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn what_is_not_an_image_says_so() {
    let dir = scratch("format");
    // No picture in it, and a name that doesn't say what it is.
    let path = dir.join("notes.txt");
    std::fs::write(&path, b"plain text, not a picture").unwrap();
    assert!(matches!(budget::open(&path), Err(ReadError::Format)));
    // Named like a PNG: read as one, and found damaged.
    let path = dir.join("notes.png");
    std::fs::write(&path, b"plain text, not a picture").unwrap();
    assert!(matches!(budget::open(&path), Err(ReadError::Decode(_))));
    assert!(matches!(
        budget::open(&dir.join("missing.png")),
        Err(ReadError::Io(_))
    ));
    assert!(matches!(
        budget::decode_bytes(b"\x89PNG\r\n\x1a\nbroken"),
        Err(ReadError::Decode(_) | ReadError::Io(_))
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_editor_refuses_a_file_past_the_budget_in_words() {
    let dir = scratch("editor");
    // 2.5.1 let this through its own check (268 million pixels), and then
    // the image crate refused to decode it.
    let path = dir.join("huge.png");
    std::fs::write(&path, png_header(16_384, 8_193, 8, 6)).unwrap();
    let e = screen_mark::editor::open_file(&path).unwrap_err();
    assert!(
        e.contains("huge.png is too big to mark up (16384 \u{00d7} 8193"),
        "{e}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Open, flatten, encode and read back an image at the budget, and say how
/// long each step takes. Needs about 3 GB of memory; run it by hand:
/// `cargo test --release --test budget_tests -- --ignored --nocapture`.
#[test]
#[ignore]
fn an_image_at_the_budget_opens_flattens_and_saves() {
    use std::time::Instant;
    let dir = scratch("full");
    let (w, h) = (2_048u32, MAX_SIDE);
    let pixels: Vec<u8> = (0..w as u64 * h as u64)
        .flat_map(|i| [(i % 251) as u8, (i / 2048 % 253) as u8, 90, 255])
        .collect();
    let path = dir.join("budget.png");
    let t = Instant::now();
    screen_mark::export::write_image(&path, &pixels, w, h, None).unwrap();
    println!("save as PNG: {:?}", t.elapsed());
    let t = Instant::now();
    let back = budget::open(&path).unwrap();
    println!("open: {:?}", t.elapsed());
    assert_eq!(back.dimensions(), (w, h));
    drop(back);
    let t = Instant::now();
    let flat = screen_mark::export::flatten_annotations(&pixels, w, h, &[]);
    println!("flatten: {:?}", t.elapsed());
    assert_eq!(flat.len(), pixels.len());
    drop(flat);
    let t = Instant::now();
    let thumb = screen_mark::history_ui::thumbnail_of(&path);
    println!("History thumbnail: {:?}", t.elapsed());
    assert!(thumb.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}
