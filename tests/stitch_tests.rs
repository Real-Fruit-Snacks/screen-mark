//! The scrolling-capture stitcher on made-up frames: a tall page of
//! text-like lines, cut into views the way a scrolled window shows it, with
//! the things real windows add (noise and re-drawn glyph edges, a scrollbar
//! thumb, a caret, a spinner, sticky header and footer bars, repeated rows,
//! blank stretches).

use screen_mark::stitch::{
    same_view, End, Frame, Shortfall, Status, Step, StitchError, Stitched, Stitcher,
};

const W: u32 = 320;
const H: u32 = 240;

/// xorshift: the same frames on every run.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: u32) -> u32 {
        (self.next() % n as u64) as u32
    }
    fn range(&mut self, lo: u32, hi: u32) -> u32 {
        lo + self.below(hi - lo + 1)
    }
}

/// An RGBA image.
#[derive(Clone, Debug, PartialEq)]
struct Img {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

impl Img {
    fn blank(w: u32, h: u32, rgb: [u8; 3]) -> Img {
        let mut px = Vec::with_capacity(w as usize * h as usize * 4);
        for _ in 0..w as usize * h as usize {
            px.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        Img { w, h, px }
    }

    fn fill(&mut self, x: u32, y: u32, w: u32, h: u32, rgb: [u8; 3]) {
        for yy in y..(y + h).min(self.h) {
            for xx in x..(x + w).min(self.w) {
                let i = (yy as usize * self.w as usize + xx as usize) * 4;
                self.px[i..i + 3].copy_from_slice(&rgb);
            }
        }
    }

    /// Rows `top..top + h`.
    fn rows(&self, top: u32, h: u32) -> Img {
        let stride = self.w as usize * 4;
        let a = top as usize * stride;
        Img {
            w: self.w,
            h,
            px: self.px[a..a + h as usize * stride].to_vec(),
        }
    }

    fn stack(parts: &[&Img]) -> Img {
        let w = parts[0].w;
        let mut px = Vec::new();
        for p in parts {
            assert_eq!(p.w, w);
            px.extend_from_slice(&p.px);
        }
        Img {
            w,
            h: parts.iter().map(|p| p.h).sum(),
            px,
        }
    }

    fn frame(&self) -> Frame<'_> {
        Frame::new(&self.px, self.w, self.h).unwrap()
    }

    fn of(s: &Stitched) -> Img {
        assert_eq!(s.pixels.len(), s.width as usize * s.height as usize * 4);
        Img {
            w: s.width,
            h: s.height,
            px: s.pixels.clone(),
        }
    }
}

/// Lines of dark glyph-like runs on white, every line different, glyph
/// edges half covered as anti-aliased text is.
fn page(w: u32, h: u32, seed: u64) -> Img {
    let mut img = Img::blank(w, h, [255, 255, 255]);
    let mut rng = Rng::new(seed);
    let mut y = 10;
    while y + 16 < h {
        let line_end = rng.range(w * 3 / 10, w - w / 20 - 12);
        let mut x = 12 + rng.below(8);
        while x + 10 < line_end {
            let gw = rng.range(3, 8);
            let top = y + rng.below(4);
            let bottom = y + 10 + rng.below(4);
            let ink = rng.range(20, 90) as u8;
            // Now and then a coloured word, as links are.
            let rgb = if rng.below(9) == 0 {
                [ink / 2, ink, 200]
            } else {
                [ink, ink, ink]
            };
            img.fill(x, top, gw, bottom - top, rgb);
            let soft = rgb.map(|c| ((c as u32 + 255) / 2) as u8);
            img.fill(x - 1, top, 1, bottom - top, soft);
            img.fill(x + gw, top, 1, bottom - top, soft);
            x += gw + rng.range(3, 5);
            if rng.below(6) == 0 {
                x += 7;
            }
        }
        y += 20;
        if rng.below(5) == 0 {
            y += 14;
        }
    }
    img
}

/// The same view drawn again: glyph edges come out a little different, and
/// every pixel is a few levels off (dithering, colour conversion).
fn redraw(img: &Img, seed: u64) -> Img {
    let mut rng = Rng::new(seed ^ 0xA5A5);
    let mut out = img.clone();
    for px in out.px.as_chunks_mut::<4>().0 {
        let soft = px[1] > 100 && px[1] < 250;
        let edge = if soft { rng.below(49) as i32 - 24 } else { 0 };
        for c in &mut px[..3] {
            let noise = rng.below(9) as i32 - 4;
            *c = (*c as i32 + edge + noise).clamp(0, 255) as u8;
        }
    }
    out
}

/// Every channel of `a` within `tol` of `b`, both the same size.
fn close(a: &Img, b: &Img, tol: u8) -> bool {
    a.w == b.w && a.h == b.h && a.px.iter().zip(&b.px).all(|(x, y)| x.abs_diff(*y) <= tol)
}

/// `a` and `b` equal outside the columns in `skip`.
fn equal_outside(a: &Img, b: &Img, skip: &[(u32, u32)]) -> bool {
    if a.w != b.w || a.h != b.h {
        return false;
    }
    for y in 0..a.h {
        for x in 0..a.w {
            if skip.iter().any(|&(x0, x1)| x >= x0 && x < x1) {
                continue;
            }
            let i = (y as usize * a.w as usize + x as usize) * 4;
            if a.px[i..i + 4] != b.px[i..i + 4] {
                return false;
            }
        }
    }
    true
}

fn start(first: &Img, max_height: u32) -> Stitcher {
    Stitcher::new(first.frame(), max_height).unwrap()
}

/// Feed `frames` after the first; the steps they gave.
fn feed(st: &mut Stitcher, frames: &[Img]) -> Vec<Step> {
    frames.iter().map(|f| st.push(f.frame()).unwrap()).collect()
}

fn views(page: &Img, tops: &[u32]) -> Vec<Img> {
    tops.iter().map(|&t| page.rows(t, H)).collect()
}

#[test]
fn scrolling_down_in_steps_rebuilds_the_page() {
    let page = page(W, 1500, 1);
    let tops = [
        0, 60, 150, 170, 260, 400, 470, 600, 720, 900, 1000, 1130, 1260,
    ];
    let frames = views(&page, &tops);
    let mut st = start(&frames[0], 100_000);
    assert_eq!(st.height(), H);
    for (i, f) in frames.iter().enumerate().skip(1) {
        let step = st.push(f.frame()).unwrap();
        assert_eq!(step, Step::Grew(tops[i] - tops[i - 1]), "frame {i}");
        assert_eq!(st.height(), tops[i] + H, "height after frame {i}");
    }
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert_eq!(Img::of(&out), page);
}

#[test]
fn small_and_uneven_steps_still_rebuild_the_page() {
    let page = page(W, 1200, 2);
    let tops = [
        0, 1, 3, 6, 10, 40, 41, 43, 120, 121, 200, 202, 330, 331, 333, 500, 520, 700, 701, 760,
        900, 960,
    ];
    let frames = views(&page, &tops);
    let mut st = start(&frames[0], 100_000);
    feed(&mut st, &frames[1..]);
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert_eq!(Img::of(&out), page);
}

#[test]
fn a_view_that_has_not_moved_adds_nothing() {
    let page = page(W, 800, 3);
    let mut st = start(&page.rows(100, H), 100_000);
    let again = feed(&mut st, &views(&page, &[100, 100, 100]));
    assert_eq!(again, vec![Step::Unchanged; 3]);
    assert_eq!(st.height(), H);
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert_eq!(Img::of(&out), page.rows(100, H));
}

#[test]
fn glyph_edges_drawn_a_little_differently_still_line_up() {
    let page = page(W, 1400, 4);
    let tops = [
        0, 45, 130, 210, 330, 400, 520, 610, 700, 820, 910, 1020, 1160,
    ];
    let frames: Vec<Img> = tops
        .iter()
        .enumerate()
        .map(|(i, &t)| redraw(&page.rows(t, H), i as u64))
        .collect();
    let mut st = start(&frames[0], 100_000);
    let steps = feed(&mut st, &frames[1..]);
    for (i, s) in steps.iter().enumerate() {
        assert_eq!(*s, Step::Grew(tops[i + 1] - tops[i]), "frame {}", i + 1);
    }
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert!(close(&Img::of(&out), &page, 30));
}

/// A scrollbar at the right edge of a region `w` px wide, `bar` px wide
/// with a thumb `inset` px in from each side, that moves a sixth as far as
/// the content, so every row it touches changes.
fn edge_scrollbar(w: u32, bar: u32, inset: u32, seed: u64) {
    let page = page(w, 1500, seed);
    let cols = (w - bar, w);
    let tops = [0, 80, 190, 300, 420, 500, 640, 760, 880, 1000, 1100, 1260];
    let frames: Vec<Img> = tops
        .iter()
        .map(|&t| {
            let mut f = page.rows(t, H);
            f.fill(cols.0, 0, bar, H, [235, 235, 235]);
            let thumb = t * (H - 30) / (1500 - H);
            f.fill(cols.0 + inset, thumb, bar - 2 * inset, 30, [120, 120, 120]);
            f
        })
        .collect();
    let mut st = start(&frames[0], 100_000);
    let steps = feed(&mut st, &frames[1..]);
    assert!(
        steps.iter().all(|s| matches!(s, Step::Grew(_))),
        "{steps:?}"
    );
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert!(equal_outside(&Img::of(&out), &page, &[cols]));
}

#[test]
fn a_scrollbar_thumb_moving_at_its_own_speed_does_not_break_the_match() {
    edge_scrollbar(W, 14, 3, 5);
}

/// At 200% scale in a narrow region the thumb spans more cells than a
/// matching row may differ in: the left-out edge columns are what save it.
#[test]
fn a_wide_scrollbar_at_200_percent_in_a_narrow_region_does_not_break_the_match() {
    edge_scrollbar(200, 34, 2, 24);
}

/// A pane's own scrollbar in the middle of the region: matched on column
/// blocks, it is one changed block in each row.
#[test]
fn a_scrollbar_inside_the_region_does_not_break_the_match() {
    let page = page(W, 1300, 6);
    let bar = (150, 160);
    let tops = [0, 70, 160, 250, 330, 450, 560, 700, 800, 940, 1060];
    let frames: Vec<Img> = tops
        .iter()
        .map(|&t| {
            let mut f = page.rows(t, H);
            f.fill(bar.0, 0, 10, H, [225, 225, 225]);
            f.fill(bar.0 + 2, (t / 3) % (H - 40), 6, 40, [90, 90, 90]);
            f
        })
        .collect();
    let mut st = start(&frames[0], 100_000);
    let steps = feed(&mut st, &frames[1..]);
    assert!(
        steps.iter().all(|s| matches!(s, Step::Grew(_))),
        "{steps:?}"
    );
    let out = st.finish(End::Finished);
    assert!(equal_outside(&Img::of(&out), &page, &[bar]));
}

#[test]
fn a_blinking_caret_and_a_spinner_do_not_break_the_match() {
    let page = page(W, 1300, 7);
    let caret = (100, 102);
    let spinner = (200, 220);
    let tops = [0, 50, 130, 240, 300, 410, 500, 620, 700, 820, 950, 1060];
    let decorate = |f: &mut Img, i: u64| {
        if i % 2 == 1 {
            f.fill(caret.0, 150, 2, 16, [0, 0, 0]);
        }
        let mut rng = Rng::new(100 + i);
        for y in 0..20 {
            for x in 0..20 {
                let v = rng.below(256) as u8;
                f.fill(spinner.0 + x, 40 + y, 1, 1, [v, v / 2, 255 - v]);
            }
        }
    };
    let frames: Vec<Img> = tops
        .iter()
        .enumerate()
        .map(|(i, &t)| {
            let mut f = page.rows(t, H);
            decorate(&mut f, i as u64);
            f
        })
        .collect();
    let mut st = start(&frames[0], 100_000);
    let steps = feed(&mut st, &frames[1..]);
    assert!(
        steps.iter().all(|s| matches!(s, Step::Grew(_))),
        "{steps:?}"
    );

    // Holding still while the caret blinks and the spinner turns.
    let mut still = page.rows(1060, H);
    decorate(&mut still, 99);
    assert_eq!(st.push(still.frame()).unwrap(), Step::Unchanged);

    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert!(equal_outside(&Img::of(&out), &page, &[caret, spinner]));
}

fn bar(h: u32, seed: u64, rgb: [u8; 3]) -> Img {
    let mut b = Img::blank(W, h, rgb);
    let mut rng = Rng::new(seed);
    let mut x = 14;
    while x < W - 60 {
        let gw = rng.range(4, 9);
        b.fill(x, h / 2 - 5, gw, 10, [250, 250, 250]);
        x += gw + rng.range(3, 12);
    }
    b
}

#[test]
fn a_sticky_header_and_footer_are_kept_once() {
    let header = bar(36, 70, [30, 50, 90]);
    let footer = bar(28, 71, [60, 60, 60]);
    let body = H - 36 - 28;
    let page = page(W, 1400, 8);
    let tops = [
        0, 55, 140, 220, 300, 420, 530, 610, 700, 830, 960, 1100, 1224,
    ];
    let frames: Vec<Img> = tops
        .iter()
        .map(|&t| Img::stack(&[&header, &page.rows(t, body), &footer]))
        .collect();
    let mut st = start(&frames[0], 100_000);
    let steps = feed(&mut st, &frames[1..]);
    for (i, s) in steps.iter().enumerate() {
        assert_eq!(*s, Step::Grew(tops[i + 1] - tops[i]), "frame {}", i + 1);
    }
    assert_eq!(st.height(), 36 + 1400 + 28);
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert_eq!(Img::of(&out), Img::stack(&[&header, &page, &footer]));
}

#[test]
fn a_sticky_header_and_footer_with_redrawn_edges_are_kept_once() {
    let header = bar(30, 72, [20, 90, 60]);
    let footer = bar(24, 73, [90, 40, 40]);
    let body = H - 30 - 24;
    let page = page(W, 1000, 9);
    let tops = [0, 90, 170, 280, 390, 480, 600, 700, 814];
    let frames: Vec<Img> = tops
        .iter()
        .enumerate()
        .map(|(i, &t)| {
            redraw(
                &Img::stack(&[&header, &page.rows(t, body), &footer]),
                i as u64,
            )
        })
        .collect();
    let mut st = start(&frames[0], 100_000);
    feed(&mut st, &frames[1..]);
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert!(close(
        &Img::of(&out),
        &Img::stack(&[&header, &page, &footer]),
        30
    ));
}

/// Rows that repeat every 30 px: a table with the same row over and over.
fn table(h: u32) -> Img {
    let mut img = Img::blank(W, h, [255, 255, 255]);
    let mut y = 0;
    while y < h {
        img.fill(0, y, W, 1, [180, 180, 180]);
        let mut rng = Rng::new(9);
        let mut x = 16;
        while x < W - 40 {
            let gw = rng.range(4, 9);
            img.fill(x, y + 10, gw, 10, [40, 40, 40]);
            x += gw + rng.range(3, 9);
        }
        y += 30;
    }
    img
}

#[test]
fn rows_that_repeat_are_not_guessed() {
    let page = table(1200);
    let mut st = start(&page.rows(0, H), 100_000);
    assert_eq!(st.push(page.rows(45, H).frame()).unwrap(), Step::Ambiguous);
    assert_eq!(st.height(), H, "nothing added");
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Incomplete(Shortfall::Ambiguous));
    assert_eq!(Img::of(&out), page.rows(0, H));
}

/// A smaller scroll keeps a row that doesn't repeat (the table's heading) in
/// both frames, and that tells the offsets apart.
#[test]
fn a_smaller_scroll_over_repeated_rows_lines_up() {
    let mut heading = Img::blank(W, 40, [255, 255, 255]);
    heading.fill(10, 8, 200, 24, [30, 60, 120]);
    let page = Img::stack(&[&heading, &table(1200)]);
    let mut st = start(&page.rows(0, H), 100_000);
    assert_eq!(st.push(page.rows(75, H).frame()).unwrap(), Step::Ambiguous);
    assert_eq!(st.push(page.rows(10, H).frame()).unwrap(), Step::Grew(10));
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert_eq!(Img::of(&out), page.rows(0, H + 10));
}

#[test]
fn a_jump_past_the_overlap_is_dropped_and_what_is_stitched_is_kept() {
    let page = page(W, 1500, 10);
    let mut st = start(&page.rows(0, H), 100_000);
    assert_eq!(st.push(page.rows(100, H).frame()).unwrap(), Step::Grew(100));
    assert_eq!(st.push(page.rows(500, H).frame()).unwrap(), Step::NoOverlap);
    assert_eq!(st.push(page.rows(600, H).frame()).unwrap(), Step::NoOverlap);
    assert_eq!(st.height(), 100 + H);
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Incomplete(Shortfall::NoOverlap));
    assert_eq!(Img::of(&out), page.rows(0, 100 + H));
}

#[test]
fn scrolling_back_to_where_it_stopped_picks_up_again() {
    let page = page(W, 1500, 11);
    let mut st = start(&page.rows(0, H), 100_000);
    feed(&mut st, &views(&page, &[100, 600, 700]));
    assert_eq!(st.height(), 100 + H);
    assert_eq!(st.push(page.rows(250, H).frame()).unwrap(), Step::Grew(150));
    assert_eq!(st.push(page.rows(400, H).frame()).unwrap(), Step::Grew(150));
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert_eq!(Img::of(&out), page.rows(0, 400 + H));
}

#[test]
fn scrolling_back_up_adds_nothing() {
    let page = page(W, 1500, 12);
    let mut st = start(&page.rows(0, H), 100_000);
    feed(&mut st, &views(&page, &[100, 200, 300]));
    let back = feed(&mut st, &views(&page, &[250, 150, 60, 0]));
    assert_eq!(back, vec![Step::Inside; 4]);
    assert_eq!(st.height(), 300 + H);
    let down = feed(&mut st, &views(&page, &[100, 220, 300, 400]));
    assert_eq!(
        down,
        vec![Step::Inside, Step::Inside, Step::Inside, Step::Grew(100)]
    );
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert_eq!(Img::of(&out), page.rows(0, 400 + H));
}

/// Further up than one view: found anywhere in what is stitched, and
/// followed from there on the way back down.
#[test]
fn scrolling_far_back_up_in_one_step_is_still_inside() {
    let page = page(W, 1500, 13);
    let tops: Vec<u32> = (1..=10).map(|i| i * 100).collect();
    let mut st = start(&page.rows(0, H), 100_000);
    feed(&mut st, &views(&page, &tops));
    assert_eq!(st.push(page.rows(150, H).frame()).unwrap(), Step::Inside);
    let down = feed(&mut st, &views(&page, &[250, 420, 600, 790, 960, 1130]));
    assert_eq!(
        down,
        vec![
            Step::Inside,
            Step::Inside,
            Step::Inside,
            Step::Inside,
            Step::Inside,
            Step::Grew(130)
        ]
    );
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert_eq!(Img::of(&out), page.rows(0, 1130 + H));
}

/// Only a sliver of overlap with the end, far from where the view last
/// was: too little to trust a match anywhere in a long image.
#[test]
fn a_far_jump_that_barely_overlaps_the_end_is_dropped() {
    let page = page(W, 1500, 23);
    let tops: Vec<u32> = (1..=10).map(|i| i * 100).collect();
    let mut st = start(&page.rows(0, H), 100_000);
    feed(&mut st, &views(&page, &tops));
    assert_eq!(st.push(page.rows(150, H).frame()).unwrap(), Step::Inside);
    assert_eq!(
        st.push(page.rows(1200, H).frame()).unwrap(),
        Step::NoOverlap
    );
    assert_eq!(st.height(), 1000 + H);
}

#[test]
fn scrolling_above_where_it_started_adds_nothing() {
    let page = page(W, 1500, 14);
    let mut st = start(&page.rows(600, H), 100_000);
    assert_eq!(st.push(page.rows(560, H).frame()).unwrap(), Step::Above);
    assert_eq!(st.push(page.rows(500, H).frame()).unwrap(), Step::Above);
    assert_eq!(st.height(), H);
    assert_eq!(st.push(page.rows(650, H).frame()).unwrap(), Step::Grew(50));
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert_eq!(Img::of(&out), page.rows(600, 50 + H));
}

/// A blank stretch taller than the view gives nothing to line up with: the
/// stitch stops before it and says it is incomplete.
#[test]
fn a_blank_stretch_taller_than_the_view_is_not_crossed() {
    let mut page = page(W, 1500, 15);
    page.fill(0, 400, W, 700, [255, 255, 255]);
    let tops: Vec<u32> = (1..=12).map(|i| i * 100).collect();
    let mut st = start(&page.rows(0, H), 100_000);
    let steps = feed(&mut st, &views(&page, &tops));
    assert!(steps.contains(&Step::NoOverlap), "{steps:?}");
    assert!(st.height() < 1100);
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Incomplete(Shortfall::NoOverlap));
    assert_eq!(Img::of(&out), page.rows(0, out.height));
}

fn page_of_1000() -> (Img, Vec<Img>) {
    let page = page(W, 1000, 16);
    let tops: Vec<u32> = (0..=8).map(|i| i * 95).collect();
    let frames = views(&page, &tops);
    (page, frames)
}

#[test]
fn a_budget_that_fits_the_page_exactly_leaves_it_whole() {
    let (page, frames) = page_of_1000();
    let mut st = start(&frames[0], 1000);
    let steps = feed(&mut st, &frames[1..]);
    assert!(
        steps.iter().all(|s| matches!(s, Step::Grew(_))),
        "{steps:?}"
    );
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert_eq!(out.height, 1000);
    assert_eq!(Img::of(&out), page);
}

#[test]
fn the_size_budget_caps_the_height() {
    let (page, frames) = page_of_1000();
    let mut st = start(&frames[0], 999);
    let steps = feed(&mut st, &frames[1..]);
    assert!(steps[..7].iter().all(|s| matches!(s, Step::Grew(_))));
    assert_eq!(steps[7], Step::Full(94));
    assert_eq!(st.height(), 999);
    // Nothing more once it is full.
    assert_eq!(st.push(frames[3].frame()).unwrap(), Step::Full(0));
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Incomplete(Shortfall::Budget));
    assert_eq!(out.height, 999);
    assert_eq!(Img::of(&out).rows(0, 900), page.rows(0, 900));
}

#[test]
fn a_first_frame_taller_than_the_budget_is_refused() {
    let first = page(W, H, 17);
    assert!(Stitcher::new(first.frame(), H).is_ok());
    assert_eq!(
        Stitcher::new(first.frame(), H - 1).err(),
        Some(StitchError::OverBudget {
            height: H,
            max_height: H - 1
        })
    );
}

#[test]
fn frames_that_are_too_small_or_a_different_size_are_refused() {
    let tiny = Img::blank(31, 200, [255, 255, 255]);
    assert!(matches!(
        Stitcher::new(tiny.frame(), 100_000),
        Err(StitchError::TooSmall { .. })
    ));
    let short = Img::blank(200, 63, [255, 255, 255]);
    assert!(matches!(
        Stitcher::new(short.frame(), 100_000),
        Err(StitchError::TooSmall { .. })
    ));
    assert!(Stitcher::new(Img::blank(32, 64, [255, 255, 255]).frame(), 100_000).is_ok());

    let page = page(W, 800, 18);
    let mut st = start(&page.rows(0, H), 100_000);
    let other = page.rows(0, H - 10);
    assert_eq!(
        st.push(other.frame()),
        Err(StitchError::SizeChanged {
            width: W,
            height: H,
            got_width: W,
            got_height: H - 10
        })
    );
    assert_eq!(st.height(), H);
}

#[test]
fn a_frame_whose_pixels_do_not_fill_it_is_refused() {
    let px = vec![0u8; 100 * 100 * 4 - 1];
    assert!(matches!(
        Frame::new(&px, 100, 100),
        Err(StitchError::BadBuffer { .. })
    ));
}

#[test]
fn stalled_comes_from_the_caller_unless_frames_are_missing() {
    let page = page(W, 1000, 19);
    let mut st = start(&page.rows(0, H), 100_000);
    st.push(page.rows(100, H).frame()).unwrap();
    assert_eq!(st.finish(End::Stalled).status, Status::Stalled);

    let mut st = start(&page.rows(0, H), 100_000);
    st.push(page.rows(100, H).frame()).unwrap();
    st.push(page.rows(700, H).frame()).unwrap();
    assert_eq!(
        st.finish(End::Stalled).status,
        Status::Incomplete(Shortfall::NoOverlap)
    );
}

/// Back at the view it last stitched after frames were dropped: nothing is
/// missing any more.
#[test]
fn a_dropped_frame_followed_by_the_same_view_again_is_not_missing() {
    let page = page(W, 1000, 20);
    let mut st = start(&page.rows(0, H), 100_000);
    st.push(page.rows(100, H).frame()).unwrap();
    assert_eq!(st.push(page.rows(700, H).frame()).unwrap(), Step::NoOverlap);
    assert_eq!(st.push(page.rows(100, H).frame()).unwrap(), Step::Unchanged);
    assert_eq!(st.finish(End::Finished).status, Status::Finished);
}

#[test]
fn wide_4k_frames_line_up() {
    let w = 3840;
    let h = 500;
    let page = page(w, 1300, 21);
    let tops = [0, 70, 190, 300, 420, 560, 680, 800];
    let frames: Vec<Img> = tops
        .iter()
        .enumerate()
        .map(|(i, &t)| redraw(&page.rows(t, h), i as u64))
        .collect();
    let mut st = Stitcher::new(frames[0].frame(), 100_000).unwrap();
    for (i, f) in frames.iter().enumerate().skip(1) {
        assert_eq!(
            st.push(f.frame()).unwrap(),
            Step::Grew(tops[i] - tops[i - 1]),
            "frame {i}"
        );
    }
    let out = st.finish(End::Finished);
    assert_eq!(out.width, w);
    assert_eq!(out.height, 800 + h);
    assert!(close(&Img::of(&out), &page, 30));
}

#[test]
fn same_view_allows_small_changes_but_not_a_scroll() {
    let page = page(W, 800, 22);
    let a = page.rows(100, H);
    let mut caret = a.clone();
    caret.fill(100, 120, 2, 16, [0, 0, 0]);
    assert!(same_view(a.frame(), a.frame()));
    assert!(same_view(a.frame(), caret.frame()));
    assert!(same_view(a.frame(), redraw(&a, 1).frame()));
    assert!(!same_view(a.frame(), page.rows(108, H).frame()));
    assert!(!same_view(a.frame(), page.rows(100, H - 4).frame()));
}

/// Numbered lines whose text repeats every five lines, as in a log, a list
/// or code: only the line numbers tell line 3 from line 8. A line is 20 px,
/// so the shape repeats every 100 px.
fn numbered(h: u32) -> Img {
    let mut img = Img::blank(W, h, [255, 255, 255]);
    let mut line = 0;
    while (line + 1) * 20 <= h {
        let y = line * 20 + 4;
        // The number, three digits, each drawn from its four bits.
        let digits = [line / 100 % 10, line / 10 % 10, line % 10];
        for (i, d) in digits.iter().enumerate() {
            let x = 14 + i as u32 * 9;
            img.fill(x, y, 2, 12, [30, 30, 30]);
            for bit in 0..4 {
                if d & (1 << bit) != 0 {
                    img.fill(x + 2, y + bit * 3, 5, 2, [30, 30, 30]);
                }
            }
        }
        // The text after it: one of five shapes.
        let mut rng = Rng::new(1000 + (line % 5) as u64);
        let line_end = rng.range(W / 2, W - W / 20 - 12);
        let mut x = 60;
        while x + 10 < line_end {
            let gw = rng.range(3, 8);
            img.fill(x, y, gw, 12, [40, 40, 40]);
            x += gw + rng.range(3, 6);
        }
        line += 1;
    }
    img
}

#[test]
fn numbered_lines_whose_text_repeats_line_up_by_their_numbers() {
    let page = numbered(1400);
    // Steps of 70 to 140 px, three of them exactly the 100 px the text
    // repeats over.
    let tops = [0, 70, 170, 230, 330, 450, 560, 660, 790, 900, 1020, 1160];
    let frames = views(&page, &tops);
    let mut st = start(&frames[0], 100_000);
    for (i, f) in frames.iter().enumerate().skip(1) {
        assert_eq!(
            st.push(f.frame()).unwrap(),
            Step::Grew(tops[i] - tops[i - 1]),
            "frame {i}"
        );
    }
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert_eq!(Img::of(&out), page);
}

#[test]
fn numbered_lines_drawn_again_each_frame_still_line_up() {
    let page = numbered(1200);
    let tops = [0, 100, 160, 260, 380, 480, 600, 700, 820, 960];
    let frames: Vec<Img> = tops
        .iter()
        .enumerate()
        .map(|(i, &t)| redraw(&page.rows(t, H), i as u64))
        .collect();
    let mut st = start(&frames[0], 100_000);
    let steps = feed(&mut st, &frames[1..]);
    for (i, s) in steps.iter().enumerate() {
        assert_eq!(*s, Step::Grew(tops[i + 1] - tops[i]), "frame {}", i + 1);
    }
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert!(close(&Img::of(&out), &page, 30));
}

#[test]
fn a_scroll_by_exactly_the_repeat_is_not_the_same_view() {
    let page = numbered(800);
    let a = page.rows(100, H);
    assert!(!same_view(a.frame(), page.rows(200, H).frame()));
    assert!(!same_view(a.frame(), page.rows(300, H).frame()));
    let mut caret = a.clone();
    caret.fill(100, 120, 2, 16, [0, 0, 0]);
    assert!(same_view(a.frame(), caret.frame()));
    assert!(same_view(a.frame(), redraw(&a, 1).frame()));
}

/// The line under the pointer lit up, as lists and tables do on hover: a
/// pale tint behind the text of that line, across most of the width. The
/// pointer stays put on screen while the view scrolls under it, so the tint
/// is on another line in each frame. `top` is the view's first page row.
fn hover(view: &Img, top: u32, pointer: u32) -> Img {
    let mut out = view.clone();
    let line = (top + pointer) / 20 * 20 - top;
    for y in line..(line + 20).min(out.h) {
        for x in 4..W * 3 / 4 {
            let i = (y as usize * out.w as usize + x as usize) * 4;
            if out.px[i..i + 3] == [255, 255, 255] {
                out.px[i..i + 3].copy_from_slice(&[220, 235, 250]);
            }
        }
    }
    out
}

/// Views of `page` at `tops` with the line under the pointer lit, the
/// pointer `pointer` px down the area; the first view unlit unless
/// `lit_first` (the pointer came over the list after the capture started).
fn hovered(page: &Img, tops: &[u32], pointer: u32, lit_first: bool) -> Vec<Img> {
    tops.iter()
        .enumerate()
        .map(|(i, &t)| match i {
            0 if !lit_first => page.rows(t, H),
            _ => hover(&page.rows(t, H), t, pointer),
        })
        .collect()
}

#[test]
fn the_line_under_the_pointer_lit_up_does_not_break_the_match() {
    let page = numbered(1400);
    let tops = [
        0, 60, 130, 210, 280, 370, 430, 520, 600, 690, 750, 840, 930, 1010, 1100, 1160,
    ];
    for lit_first in [true, false] {
        let frames = hovered(&page, &tops, 100, lit_first);
        let mut st = Stitcher::new(frames[0].frame().with_pointer(Some(100)), 100_000).unwrap();
        for (i, f) in frames.iter().enumerate().skip(1) {
            assert_eq!(
                st.push(f.frame().with_pointer(Some(100))).unwrap(),
                Step::Grew(tops[i] - tops[i - 1]),
                "frame {i}, first frame lit: {lit_first}"
            );
        }
        let out = st.finish(End::Finished);
        assert_eq!(out.status, Status::Finished);
        // The first frame's lit line is taken again from the next frame,
        // which shows it unlit.
        assert_eq!(Img::of(&out), page, "first frame lit: {lit_first}");
    }
}

/// Near the bottom of the area, the lit line is among the rows each frame
/// adds. The next frame shows those rows unlit, and they are taken from it.
#[test]
fn a_lit_line_among_the_rows_a_frame_adds_is_taken_again_from_the_next() {
    let page = numbered(1400);
    let tops = [
        0, 40, 90, 150, 190, 260, 300, 370, 440, 480, 550, 620, 680, 730, 800, 860, 930, 1000,
        1050, 1110, 1160,
    ];
    for pointer in [175, 205, 230] {
        let frames = hovered(&page, &tops, pointer, true);
        let mut st = Stitcher::new(frames[0].frame().with_pointer(Some(pointer)), 100_000).unwrap();
        for (i, f) in frames.iter().enumerate().skip(1) {
            assert_eq!(
                st.push(f.frame().with_pointer(Some(pointer))).unwrap(),
                Step::Grew(tops[i] - tops[i - 1]),
                "frame {i}, pointer {pointer} px down"
            );
        }
        let out = st.finish(End::Finished);
        assert_eq!(out.status, Status::Finished);
        // Only the last frame's lit line is left, where it is among the
        // rows that frame added: as it was on screen at the end.
        let [.., before, last] = tops;
        let added = before + H;
        let lit = hover(&page, 0, last + pointer);
        assert_eq!(
            Img::of(&out),
            Img::stack(&[&page.rows(0, added), &lit.rows(added, 1400 - added)]),
            "pointer {pointer} px down"
        );
    }
}

#[test]
fn the_pointer_moving_to_another_line_while_the_view_holds_still_adds_nothing() {
    let page = numbered(1000);
    let view = page.rows(300, H);
    let first = hover(&view, 300, 40);
    let mut st = Stitcher::new(first.frame().with_pointer(Some(40)), 100_000).unwrap();
    // To the next line, further down, back up, and next to where it was.
    for pointer in [60, 100, 180, 60, 200, 220] {
        let moved = hover(&view, 300, pointer);
        assert_eq!(
            st.push(moved.frame().with_pointer(Some(pointer))).unwrap(),
            Step::Unchanged,
            "pointer {pointer} px down"
        );
        assert!(same_view(
            first.frame().with_pointer(Some(40)),
            moved.frame().with_pointer(Some(pointer))
        ));
    }
    let out = st.finish(End::Finished);
    assert_eq!(out.status, Status::Finished);
    assert_eq!(Img::of(&out), first);
}

/// Scrolled by less than a line, two lines on a blank page change the rows
/// in two bands only, as a lit line does; nothing between them lines up.
#[test]
fn a_short_scroll_of_two_lines_on_a_blank_page_is_not_the_same_view() {
    let mut page = Img::blank(W, 600, [255, 255, 255]);
    let mut rng = Rng::new(31);
    for y in [60, 160] {
        let mut x = 14;
        while x < W - 60 {
            // A stem and a stroke across it at some height, as letters are.
            let gw = rng.range(4, 8);
            page.fill(x, y + rng.below(3), 2, 11, [40, 40, 40]);
            page.fill(x, y + rng.range(2, 10), gw, 2, [40, 40, 40]);
            x += gw + rng.range(3, 6);
        }
    }
    let first = page.rows(0, H);
    for step in [4, 8, 12] {
        assert!(
            !same_view(first.frame(), page.rows(step, H).frame()),
            "{step} px"
        );
    }
}
