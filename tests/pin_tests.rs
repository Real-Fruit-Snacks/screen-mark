//! A pin's frame is how it looks on screen; it is not part of the capture.

use screen_mark::display::{Monitor, Rect};
use screen_mark::pin::{frame, PinView};

#[test]
fn the_frame_goes_around_the_capture_without_changing_it() {
    // A 4 x 3 capture where every pixel is different.
    let (w, h) = (4u32, 3u32);
    let image: Vec<u8> = (0..w * h)
        .flat_map(|i| [i as u8 * 10, 100, 200 - i as u8, 255])
        .collect();
    let accent = (255, 106, 61);
    let (framed, fw, fh) = frame(&image, w, h, accent);

    // Three pixels of border all round, two of shadow below and right.
    assert_eq!((fw, fh), (w + 8, h + 8));
    assert_eq!(framed.len(), (fw * fh * 4) as usize);
    let at = |x: u32, y: u32| {
        let i = ((y * fw + x) * 4) as usize;
        [framed[i], framed[i + 1], framed[i + 2], framed[i + 3]]
    };
    assert_eq!(at(0, 0), [255, 106, 61, 255], "border");
    assert_eq!(at(w + 5, h + 5), [255, 106, 61, 255], "border, far corner");
    assert_eq!(at(fw - 1, fh - 1), [0, 0, 0, 100], "shadow");
    assert_eq!(at(fw - 1, 0), [0, 0, 0, 0], "nothing above the shadow");

    // The capture sits inside, pixel for pixel.
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            assert_eq!(at(x + 3, y + 3), image[i..i + 4], "pixel ({x}, {y})");
        }
    }
}

/// A 1920 x 1080 monitor with a 40 pixel taskbar.
fn monitor() -> Monitor {
    Monitor {
        area: Rect::new(0, 0, 1920, 1080),
        work: Rect::new(0, 0, 1920, 1040),
    }
}

/// `w` x `h` pixels where each row's red and green say which row it is.
fn rows(w: u32, h: u32) -> Vec<u8> {
    (0..h)
        .flat_map(|y| (0..w).flat_map(move |_| [(y % 256) as u8, (y / 256) as u8, 0, 255]))
        .collect()
}

#[test]
fn a_capture_that_fits_the_screen_is_pinned_as_before() {
    for (w, h) in [(640, 480), (1920, 1080)] {
        let v = PinView::open(w, h, &monitor());
        assert_eq!((v.view_w, v.view_h, v.zoom), (w, h, 1.0), "{w}x{h}");
        assert!(!v.moves(), "{w}x{h} stays where it was captured");
    }
}

#[test]
fn a_tall_capture_opens_fit_to_the_screen_and_scrolls() {
    let (w, h) = (1200u32, 20_000u32);
    let mut v = PinView::open(w, h, &monitor());
    // Full width, as tall as the work area leaves room for.
    assert_eq!((v.view_w, v.zoom), (1200, 1.0));
    assert!(v.view_h < 1040 && v.view_h > 900, "{}", v.view_h);
    assert!(v.moves(), "kept on the screen");
    assert_eq!(v.top(), 0.0, "opens at the top");

    // The wheel scrolls down, and stops at the bottom.
    assert!(v.scroll(0.0, 400.0));
    assert_eq!(v.top(), 400.0);
    assert!(v.scroll(0.0, 1_000_000.0));
    assert_eq!(v.top(), (h - v.view_h) as f32);
    assert!(!v.scroll(0.0, 10.0), "nothing past the bottom");
    assert!(v.scroll(0.0, -1_000_000.0));
    assert_eq!(v.top(), 0.0);

    // What is drawn is the rows scrolled to, 1:1, inside the frame.
    let image = rows(w, h);
    v.scroll(0.0, 300.0);
    let (framed, fw, fh) = v.render(&image, (255, 106, 61));
    assert_eq!((fw, fh), (v.view_w + 8, v.view_h + 8));
    let at = |x: u32, y: u32| {
        let i = ((y * fw + x) * 4) as usize;
        [framed[i], framed[i + 1], framed[i + 2], framed[i + 3]]
    };
    assert_eq!(at(0, 0), [255, 106, 61, 255], "border");
    assert_eq!(at(3, 3), [(300 % 256) as u8, 1, 0, 255], "row 300 on top");
    assert_eq!(at(3, 13), [(310 % 256) as u8, 1, 0, 255]);
}

#[test]
fn a_capture_wider_than_the_screen_fits_its_width() {
    let mut v = PinView::open(6_000, 600, &monitor());
    assert!(v.zoom < 0.33 && v.zoom > 0.3, "{}", v.zoom);
    assert!(v.view_w <= 1920 - 8);
    assert_eq!(v.view_h, (600.0 * v.zoom).round() as u32);
    // All of it is in view: nothing to scroll.
    assert!(!v.scroll(0.0, 100.0));
}

#[test]
fn ctrl_wheel_zooms_out_to_the_whole_capture_and_back_to_1_to_1() {
    let (w, h) = (1000u32, 10_000u32);
    let mut v = PinView::open(w, h, &monitor());
    let window = (v.view_w, v.view_h);
    assert_eq!(v.zoom, 1.0);
    // Zooming out stops when the whole capture is in the window.
    for _ in 0..50 {
        v.zoom_by(0.8, (10.0, 10.0));
    }
    let whole = v.view_h as f32 / h as f32;
    assert!((v.zoom - whole).abs() < 1e-4, "{} vs {whole}", v.zoom);
    assert!(!v.scroll(0.0, 100.0), "all of it is in view");
    assert_eq!((v.view_w, v.view_h), window, "the window keeps its size");
    let image = rows(w, h);
    let (framed, fw, _) = v.render(&image, (1, 2, 3));
    // The last row is on screen, at the bottom of the window.
    let i = (((v.view_h + 3 - 1) * fw + 3 + v.view_w / 2) * 4) as usize;
    assert!(
        framed[i + 1] >= 38,
        "near row 10,000: {:?}",
        &framed[i..i + 4]
    );
    // Zooming in stops at 1:1, keeping the point under the pointer.
    let anchor = (100.0, v.view_h as f32 / 2.0);
    let under = v.top() + anchor.1 / v.zoom;
    for _ in 0..50 {
        v.zoom_by(1.25, anchor);
    }
    assert_eq!(v.zoom, 1.0);
    assert!(
        (v.top() + anchor.1 - under).abs() < 2.0,
        "{} vs {under}",
        v.top()
    );
}

#[test]
fn a_tiny_work_area_still_gives_a_window() {
    let m = Monitor {
        area: Rect::new(0, 0, 40, 30),
        work: Rect::new(0, 0, 40, 30),
    };
    let v = PinView::open(500, 5_000, &m);
    assert!(v.view_w >= 1 && v.view_h >= 1);
    assert!(v.zoom > 0.0);
}
