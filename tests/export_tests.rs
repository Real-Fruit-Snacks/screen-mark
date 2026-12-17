use screen_mark::export::{crop_and_flatten, flatten_annotations};
use screen_mark::geometry::{Color, Point, Size};
use screen_mark::tools::Annotation;

#[test]
fn flatten_empty_annotations_preserves_pixels() {
    let width: u32 = 4;
    let height: u32 = 4;
    // Create a simple test image: all red pixels (straight RGBA)
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..(width * height) {
        pixels.push(255); // R
        pixels.push(0); // G
        pixels.push(0); // B
        pixels.push(255); // A
    }

    let annotations: Vec<Annotation> = vec![];
    let result = flatten_annotations(&pixels, width, height, &annotations);

    // With no annotations, the output should match the input
    assert_eq!(result.len(), pixels.len());
    for i in 0..pixels.len() {
        assert_eq!(
            result[i], pixels[i],
            "Pixel mismatch at byte index {}: expected {}, got {}",
            i, pixels[i], result[i]
        );
    }
}

#[test]
fn flatten_with_rectangle_modifies_pixels() {
    let width: u32 = 64;
    let height: u32 = 64;
    // Create a fully white image (straight RGBA)
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..(width * height) {
        pixels.push(255); // R
        pixels.push(255); // G
        pixels.push(255); // B
        pixels.push(255); // A
    }

    let annotations = vec![Annotation::Rectangle {
        style: Default::default(),
        top_left: Point::new(10.0, 10.0),
        size: Size::new(40.0, 40.0),
        color: Color::red(),
        thickness: 3.0,
    }];

    let result = flatten_annotations(&pixels, width, height, &annotations);

    assert_eq!(result.len(), pixels.len());

    // The result should differ from the input since a red rectangle was drawn
    let differs = result.iter().zip(pixels.iter()).any(|(a, b)| a != b);
    assert!(
        differs,
        "Expected pixel buffer to change after drawing rectangle annotation"
    );
}

#[test]
fn crop_and_flatten_crops_correctly() {
    let width: u32 = 10;
    let height: u32 = 10;
    // Create a gradient-like image so we can verify cropping
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            pixels.push(x as u8 * 25); // R varies by column
            pixels.push(y as u8 * 25); // G varies by row
            pixels.push(128); // B constant
            pixels.push(255); // A opaque
        }
    }

    let annotations: Vec<Annotation> = vec![];
    let result = crop_and_flatten(&pixels, width, 2, 3, 4, 4, &annotations);

    // Output should be 4x4 pixels = 64 bytes
    assert_eq!(result.len(), (4 * 4 * 4) as usize);

    // Check first pixel of cropped region corresponds to (2,3) in original
    assert_eq!(result[0], 2 * 25); // R = x=2 * 25
    assert_eq!(result[1], 3 * 25); // G = y=3 * 25
    assert_eq!(result[2], 128); // B
    assert_eq!(result[3], 255); // A
}

#[test]
fn flatten_non_opaque_input_does_not_panic_and_premultiplies() {
    // Regression test: pixels with component > alpha used to hit
    // `PremultipliedColorU8::from_rgba(...).unwrap()` and panic. A capture
    // backend returning alpha=0 (e.g. GDI's undefined alpha byte) must not
    // crash every export path.
    let width: u32 = 2;
    let height: u32 = 2;
    #[rustfmt::skip]
    let pixels: Vec<u8> = vec![
        200, 100, 50, 0,   // component > alpha: the old code panicked here
        200, 100, 50, 128, // semi-transparent
        255, 255, 255, 255, // opaque white
        0, 0, 0, 255,      // opaque black
    ];

    let result = flatten_annotations(&pixels, width, height, &[]);
    assert_eq!(result.len(), pixels.len());

    // Alpha=0 pixel comes back fully transparent
    assert_eq!(result[3], 0);
    // Semi-transparent pixel: premultiply + demultiply round-trips approximately
    assert_eq!(result[7], 128);
    assert!((result[4] as i32 - 200).abs() <= 2, "r was {}", result[4]);
    // Opaque pixels survive exactly
    assert_eq!(&result[8..12], &[255, 255, 255, 255]);
    assert_eq!(&result[12..16], &[0, 0, 0, 255]);
}

#[test]
fn pixelate_clamped_origin_does_not_extend_region() {
    // A pixelate rect starting left of the canvas must not pixelate extra
    // columns to the right of its true extent after clamping.
    let width: u32 = 40;
    let height: u32 = 20;
    // Gradient so pixelation visibly changes values
    let mut screenshot = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            screenshot.push((x * 6) as u8);
            screenshot.push((y * 12) as u8);
            screenshot.push(7);
            screenshot.push(255);
        }
    }

    // Extends from x=-10 to x=10: only columns 0..10 may change.
    let ann = Annotation::Pixelate {
        top_left: Point::new(-10.0, 0.0),
        size: Size::new(20.0, 20.0),
        block_size: 5,
    };

    let result = flatten_annotations(&screenshot, width, height, &[ann]);

    // Columns >= 10 must be untouched
    for y in 0..height as usize {
        for x in 10..width as usize {
            let i = (y * width as usize + x) * 4;
            assert_eq!(
                &result[i..i + 4],
                &screenshot[i..i + 4],
                "pixel ({x},{y}) outside the pixelate rect changed"
            );
        }
    }
}

#[test]
fn crop_and_flatten_offsets_annotations() {
    let width: u32 = 100;
    let height: u32 = 100;
    // White image
    let pixels = vec![255u8; (width * height * 4) as usize];

    // Annotation at absolute coordinates
    let annotations = vec![Annotation::Rectangle {
        style: Default::default(),
        top_left: Point::new(30.0, 30.0),
        size: Size::new(20.0, 20.0),
        color: Color::red(),
        thickness: 2.0,
    }];

    // Crop a region that includes the annotation
    let sel_x = 20;
    let sel_y = 20;
    let sel_w = 60;
    let sel_h = 60;

    let result = crop_and_flatten(&pixels, width, sel_x, sel_y, sel_w, sel_h, &annotations);
    assert_eq!(result.len(), (sel_w * sel_h * 4) as usize);

    // The rectangle should have been rendered (offset to 10,10 in the cropped image)
    // so pixels should differ from all-white
    let differs = result.iter().enumerate().any(|(i, &v)| {
        // Only check non-alpha channels
        i % 4 != 3 && v != 255
    });
    assert!(
        differs,
        "Expected annotation to be rendered in the cropped output"
    );
}

#[test]
fn spotlight_is_part_of_the_exported_image() {
    // A mid-grey capture with a spotlight in the middle: outside it the
    // exported pixels are dimmed, inside they are untouched.
    let (w, h) = (40u32, 30u32);
    let pixels: Vec<u8> = (0..w * h).flat_map(|_| [200u8, 200, 200, 255]).collect();
    let spot = Annotation::Spotlight {
        top_left: Point::new(10.0, 10.0),
        size: Size::new(20.0, 10.0),
    };
    let out = flatten_annotations(&pixels, w, h, &[spot]);
    let px = |x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        [out[i], out[i + 1], out[i + 2], out[i + 3]]
    };
    assert_eq!(px(15, 15), [200, 200, 200, 255], "inside the spotlight");
    let outside = px(2, 2);
    assert!(
        outside[0] < 120 && outside[3] == 255,
        "outside the spotlight should be dimmed, got {outside:?}"
    );
}

fn save_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("sm-export-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn write_image_picks_the_format_from_the_extension() {
    use screen_mark::export::write_image;
    let dir = save_dir("formats");
    let (w, h) = (8u32, 6u32);
    let pixels: Vec<u8> = (0..w * h)
        .flat_map(|i| [i as u8 * 5, 80, 160, 255])
        .collect();

    // PNG, WebP and BMP keep every pixel.
    for name in ["shot.png", "shot.webp", "shot.bmp", "SHOT.PNG"] {
        let path = dir.join(name);
        write_image(&path, &pixels, w, h, None).unwrap_or_else(|e| panic!("{name}: {e}"));
        let back = image::open(&path).unwrap().to_rgba8();
        assert_eq!(back.dimensions(), (w, h), "{name}");
        assert_eq!(back.into_raw(), pixels, "{name}");
    }

    // JPEG has no alpha channel; the capture is written without one
    // instead of failing.
    let jpg = dir.join("shot.jpg");
    write_image(&jpg, &pixels, w, h, None).expect("a capture saves as JPEG");
    assert_eq!(image::open(&jpg).unwrap().to_rgb8().dimensions(), (w, h));

    // No extension: a PNG under that name.
    let bare = dir.join("shot");
    write_image(&bare, &pixels, w, h, None).unwrap();
    assert_eq!(&std::fs::read(&bare).unwrap()[1..4], b"PNG");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn write_image_says_which_formats_it_writes() {
    use screen_mark::export::write_image;
    let dir = save_dir("unknown");
    let path = dir.join("shot.tiff");
    let err = write_image(&path, &[0, 0, 0, 255], 1, 1, None).unwrap_err();
    assert!(
        err.contains(".tiff") && err.contains("PNG, JPEG, WebP or BMP"),
        "{err}"
    );
    assert!(
        !path.exists(),
        "nothing is written for a format it can't write"
    );
    // Pixels that don't match the size are refused too.
    assert!(write_image(&dir.join("a.png"), &[0; 7], 2, 2, None).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// `w` x `h` pixels, every one different along a row.
fn strip(w: u32, h: u32) -> Vec<u8> {
    (0..w * h)
        .flat_map(|i| [(i % 251) as u8, (i / 7 % 253) as u8, 40, 255])
        .collect()
}

#[test]
fn each_format_writes_up_to_its_last_pixel_a_side() {
    use screen_mark::export::write_image;
    let dir = save_dir("boundary");
    // WebP holds 16,383 a side; PNG keeps every pixel there too.
    for (w, h) in [(16_383u32, 1u32), (1, 16_383)] {
        let pixels = strip(w, h);
        for ext in ["webp", "png"] {
            let path = dir.join(format!("{w}x{h}.{ext}"));
            write_image(&path, &pixels, w, h, None).unwrap_or_else(|e| panic!("{ext}: {e}"));
            let back = image::open(&path).unwrap().to_rgba8();
            assert_eq!(back.dimensions(), (w, h), "{ext}");
            assert_eq!(back.into_raw(), pixels, "{ext}");
        }
    }
    // JPEG holds 65,535 a side.
    for (w, h) in [(65_535u32, 1u32), (1, 65_535)] {
        let path = dir.join(format!("{w}x{h}.jpg"));
        write_image(&path, &strip(w, h), w, h, None).unwrap();
        assert_eq!(image::open(&path).unwrap().to_rgb8().dimensions(), (w, h));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_format_too_small_for_the_image_is_refused_before_a_file_is_made() {
    use screen_mark::export::write_image;
    let dir = save_dir("refused");
    for (ext, w, h) in [
        ("webp", 16_384u32, 1u32),
        ("webp", 1, 16_384),
        ("jpg", 65_536, 1),
        ("jpeg", 1, 65_536),
    ] {
        let path = dir.join(format!("{w}x{h}.{ext}"));
        let err = write_image(&path, &strip(w, h), w, h, None).unwrap_err();
        assert!(err.contains("Save it as PNG instead"), "{err}");
        assert!(
            !path.exists(),
            "{ext} {w}x{h}: no file, not even an empty one"
        );
    }
    // A file already there is left as it was.
    let old = dir.join("old.webp");
    std::fs::write(&old, b"the old picture").unwrap();
    assert!(write_image(&old, &strip(16_384, 1), 16_384, 1, None).is_err());
    assert_eq!(std::fs::read(&old).unwrap(), b"the old picture");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_write_that_fails_leaves_no_file_behind() {
    use screen_mark::export::write_image;
    let dir = save_dir("failed");
    // A folder that isn't there.
    let path = dir.join("missing").join("shot.png");
    assert!(write_image(&path, &strip(4, 4), 4, 4, None).is_err());
    assert!(!path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_save_dialog_offers_only_formats_that_hold_the_image() {
    use screen_mark::export::dialog_formats;
    let names = |w, h| -> Vec<&str> { dialog_formats(w, h).iter().map(|f| f.0).collect() };
    assert_eq!(names(1920, 1080), ["PNG Image", "JPEG Image", "WebP Image"]);
    assert_eq!(
        names(16_383, 16_383),
        ["PNG Image", "JPEG Image", "WebP Image"]
    );
    assert_eq!(names(1920, 16_384), ["PNG Image", "JPEG Image"]);
    assert_eq!(names(1920, 65_535), ["PNG Image", "JPEG Image"]);
    assert_eq!(names(1920, 65_536), ["PNG Image"]);
}
