//! A Pixelate box seen through the editor's view. Zoomed out, one window
//! pixel can take in many of its cells; what it shows has to be what
//! drawing every cell in turn, each over the window pixels it covers,
//! leaves there.

use screen_mark::geometry::{Color, Point, Size};
use screen_mark::tools::{draw_annotations, Annotation, Backdrop};
use screen_mark::view::View;
use tiny_skia::Pixmap;

const W: u32 = 64;
const H: u32 = 48;
const WINDOW: (u32, u32) = (200, 150);

/// A capture where every pixel is different.
fn noise(seed: u32) -> Vec<u8> {
    let mut state = seed.wrapping_mul(2654435761).max(1);
    let mut out = Vec::with_capacity((W * H * 4) as usize);
    for _ in 0..W * H {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        out.extend_from_slice(&[state as u8, (state >> 8) as u8, (state >> 16) as u8, 255]);
    }
    out
}

type Area = (usize, usize, usize, usize);

/// Set every window pixel that shows any of image pixels `x0..x1` by
/// `y0..y1` to `rgb`, as a Redact box or a Pixelate cell does.
fn cover(pixmap: &mut Pixmap, view: View, (x0, y0, x1, y1): Area, rgb: [u8; 3]) {
    let (pw, ph) = (pixmap.width() as i64, pixmap.height() as i64);
    let (wx0, wy0, wx1, wy1) = view.covering(x0 as i64, y0 as i64, x1 as i64, y1 as i64);
    let stride = pw as usize * 4;
    let data = pixmap.data_mut();
    for y in wy0.clamp(0, ph)..wy1.clamp(0, ph) {
        for x in wx0.clamp(0, pw)..wx1.clamp(0, pw) {
            let i = y as usize * stride + x as usize * 4;
            data[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
}

/// A black Redact box over `hidden`, then a Pixelate of `area` in `bs`
/// cells, drawn the long way: every cell averaged (a hidden pixel counts as
/// black, a pixel off the image not at all) and laid over the one before.
fn cell_by_cell(pixels: &[u8], area: Area, bs: usize, hidden: Area, view: View) -> Pixmap {
    let mut pixmap = Pixmap::new(WINDOW.0, WINDOW.1).unwrap();
    cover(&mut pixmap, view, hidden, [0, 0, 0]);
    let (x, y, w, h) = area;
    let is_hidden = |sx, sy| sx >= hidden.0 && sx < hidden.2 && sy >= hidden.1 && sy < hidden.3;
    let mut by = 0;
    while by < h {
        let bh = bs.min(h - by);
        let mut bx = 0;
        while bx < w {
            let bw = bs.min(w - bx);
            let (mut sum, mut n) = ([0u64; 3], 0u64);
            for sy in y + by..y + by + bh {
                for sx in x + bx..x + bx + bw {
                    if sx >= W as usize || sy >= H as usize {
                        continue;
                    }
                    let i = (sy * W as usize + sx) * 4;
                    let rgb = if is_hidden(sx, sy) {
                        [0, 0, 0]
                    } else {
                        [pixels[i], pixels[i + 1], pixels[i + 2]]
                    };
                    for c in 0..3 {
                        sum[c] += rgb[c] as u64;
                    }
                    n += 1;
                }
            }
            // A cell with no pixel on the image draws nothing.
            if let (Some(r), Some(g), Some(b)) = (
                sum[0].checked_div(n),
                sum[1].checked_div(n),
                sum[2].checked_div(n),
            ) {
                let avg = [r as u8, g as u8, b as u8];
                cover(
                    &mut pixmap,
                    view,
                    (x + bx, y + by, x + bx + bw, y + by + bh),
                    avg,
                );
            }
            bx += bs;
        }
        by += bs;
    }
    pixmap
}

/// The same, drawn by the editor's own code.
fn drawn(pixels: &[u8], area: Area, bs: usize, hidden: Area, view: View) -> Pixmap {
    let mut pixmap = Pixmap::new(WINDOW.0, WINDOW.1).unwrap();
    let annotations = [
        Annotation::Redact {
            top_left: Point::new(hidden.0 as f32, hidden.1 as f32),
            size: Size::new((hidden.2 - hidden.0) as f32, (hidden.3 - hidden.1) as f32),
            color: Color::new(0.0, 0.0, 0.0, 1.0),
        },
        Annotation::Pixelate {
            top_left: Point::new(area.0 as f32, area.1 as f32),
            size: Size::new(area.2 as f32, area.3 as f32),
            block_size: bs as u8,
        },
    ];
    draw_annotations(
        &annotations,
        None,
        &mut pixmap,
        Backdrop { pixels, width: W },
        view,
    );
    pixmap
}

#[test]
fn a_pixelate_shows_the_cells_drawn_one_by_one_would_at_any_zoom() {
    let pixels = noise(11);
    let hidden = (20, 12, 31, 27);
    // Inside the image, the whole image, and past its right and bottom
    // edges (a box can be dragged there; the cells off the image hold
    // nothing and draw nothing).
    let areas = [(5, 3, 50, 40), (0, 0, 64, 48), (40, 30, 40, 30)];
    for bs in [1, 3, 4, 10] {
        for area in areas {
            for zoom in [
                1.0 / 16.0,
                0.125,
                0.25,
                1.0 / 3.0,
                0.37,
                0.5,
                2.0 / 3.0,
                0.9,
                1.0,
                1.5,
                3.0,
            ] {
                for (x, y) in [(0.0, 0.0), (3.0, 2.0), (10.5, 7.25), (-21.0, -13.5)] {
                    let view = View { zoom, x, y };
                    assert!(
                        drawn(&pixels, area, bs, hidden, view).data()
                            == cell_by_cell(&pixels, area, bs, hidden, view).data(),
                        "cells of {bs} over {area:?} at zoom {zoom}, ({x}, {y})"
                    );
                }
            }
        }
    }
}

/// Zoomed out to fit, a Pixelate over the whole of a page from a scrolling
/// capture used to average every pixel of it each frame (about 200 ms on a
/// fast machine). Run with `cargo test --release -- --ignored`.
#[test]
#[ignore = "a timing; run in a release build"]
fn a_pixelate_over_a_tall_page_draws_quickly_zoomed_out() {
    let (w, h) = (3840u32, 34952u32);
    let pixels = vec![120u8; (w as usize) * (h as usize) * 4];
    let window = (1920u32, 1080u32);
    let view = View::fit((w, h), window);
    let pixelate = Annotation::Pixelate {
        top_left: Point::new(0.0, 0.0),
        size: Size::new(w as f32, h as f32),
        block_size: 10,
    };
    let mut pixmap = Pixmap::new(window.0, window.1).unwrap();
    let start = std::time::Instant::now();
    for _ in 0..5 {
        draw_annotations(
            std::slice::from_ref(&pixelate),
            None,
            &mut pixmap,
            Backdrop {
                pixels: &pixels,
                width: w,
            },
            view,
        );
    }
    let frame = start.elapsed() / 5;
    assert!(
        frame < std::time::Duration::from_millis(60),
        "{frame:?} a frame"
    );
}
