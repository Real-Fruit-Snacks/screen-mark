//! OCR. The image preparation, the tiling of big images and putting their
//! words back together are tested everywhere, with a stand-in engine.
//! Reading real text needs Windows with an OCR language installed, so those
//! tests are opt-in:
//!
//!     cargo test --test ocr_tests -- --ignored

use screen_mark::ocr::tiles::{plan, read_tiled, spans, Tile};
use screen_mark::ocr::{read_within, to_bgra_within, Bounds, Line, OcrError, Page, Word};

#[test]
fn pixels_go_to_the_engine_as_bgra() {
    // One red, one green, one blue, one translucent white pixel.
    let rgba = [
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128,
    ];
    let (bgra, w, h) = to_bgra_within(&rgba, 2, 2, 4096).unwrap();
    assert_eq!((w, h), (2, 2));
    assert_eq!(
        bgra,
        [0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255, 255, 255, 255, 128]
    );
}

#[test]
fn an_image_too_large_for_the_engine_is_scaled_to_fit() {
    let (w, h) = (400u32, 100u32);
    let rgba = vec![200u8; (w * h * 4) as usize];
    let (bgra, sw, sh) = to_bgra_within(&rgba, w, h, 100).unwrap();
    assert_eq!((sw, sh), (100, 25), "same shape, longest side at the limit");
    assert_eq!(bgra.len(), (sw * sh * 4) as usize);
    assert!(bgra.iter().all(|v| *v == 200));
    // Already small enough: untouched apart from the channel order.
    let (_, sw, sh) = to_bgra_within(&rgba, w, h, 400).unwrap();
    assert_eq!((sw, sh), (400, 100));
}

#[test]
fn a_buffer_that_does_not_match_its_size_is_refused() {
    assert!(to_bgra_within(&[0u8; 12], 2, 2, 4096).is_none());
    assert!(to_bgra_within(&[], 0, 0, 4096).is_none());
    let mut never =
        |_: &[u8], _: u32, _: u32| -> Result<Vec<Line>, OcrError> { panic!("not read") };
    assert!(read_tiled(&[0u8; 12], 2, 2, 100, 10, &mut never).is_err());
    assert!(screen_mark::ocr::recognize(&[0u8; 12], 2, 2).is_err());
}

#[test]
fn words_read_from_a_scaled_down_image_come_back_in_its_own_pixels() {
    let rgba = vec![255u8; 400 * 200 * 4];
    let lines = read_within(&rgba, 400, 200, 100, |bgra, w, h| {
        assert_eq!((w, h), (100, 50), "scaled to the engine's limit");
        assert_eq!(bgra.len(), 100 * 50 * 4);
        Ok(vec![Line::from_words(vec![Word::new(
            "scaled",
            Bounds::new(10.0, 5.0, 20.0, 10.0),
        )])])
    })
    .unwrap();
    assert_eq!(
        lines[0].words[0].bounds,
        Bounds::new(40.0, 20.0, 80.0, 40.0)
    );
    // Not scaled: not moved.
    let lines = read_within(&rgba, 400, 200, 400, |_, w, h| {
        assert_eq!((w, h), (400, 200));
        Ok(vec![Line::from_words(vec![Word::new(
            "same",
            Bounds::new(10.0, 5.0, 20.0, 10.0),
        )])])
    })
    .unwrap();
    assert_eq!(lines[0].words[0].bounds, Bounds::new(10.0, 5.0, 20.0, 10.0));
}

#[test]
fn tiles_cover_the_side_overlapping_and_never_past_the_limit() {
    assert_eq!(spans(400, 400, 50), [(0, 400)], "exactly the limit: one");
    assert_eq!(spans(1, 400, 50), [(0, 1)]);
    for (len, tile, overlap) in [
        (401, 400, 50),
        (1200, 400, 100),
        (12_000, 4096, 512),
        (65_535, 4096, 512),
        (9, 2, 1),
        (1000, 1, 0),
    ] {
        let s = spans(len, tile, overlap);
        assert!(s.len() >= 2, "{len}");
        assert_eq!(s[0].0, 0, "starts at the edge");
        let last = s.last().unwrap();
        assert_eq!(last.0 + last.1, len, "ends at the other edge");
        for &(_, size) in &s {
            assert!(size <= tile, "{len}: {size} > {tile}");
        }
        for pair in s.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            assert!(b.0 > a.0, "{len}: each tile moves on");
            assert!(
                a.0 + a.1 >= b.0 + overlap.min(tile / 2),
                "{len}: {a:?} and {b:?} overlap by less than {overlap}"
            );
        }
    }
    // Across and down, a row at a time.
    let tiles = plan(1000, 600, 400, 100);
    assert_eq!(tiles.len(), 3 * 2);
    assert_eq!(
        tiles[1],
        Tile {
            x: spans(1000, 400, 100)[1].0,
            y: 0,
            width: spans(1000, 400, 100)[1].1,
            height: spans(600, 400, 100)[0].1
        }
    );
}

/// Words drawn as solid rectangles, each in its own colour, and a
/// stand-in engine that reads them back: in each tile it reports the part
/// of each rectangle it sees, with as many of the word's letters as fit in
/// that part, so a tile's edge cuts a word short the way it would cut real
/// text.
struct Sheet {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    words: Vec<Planted>,
}

struct Planted {
    text: String,
    line: usize,
    bounds: Bounds,
}

impl Sheet {
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![255; (width * height * 4) as usize],
            words: Vec::new(),
        }
    }

    /// Word `k`'s colour: red counts up to 60 words, blue counts sixties.
    fn color(k: usize) -> [u8; 4] {
        assert!(k < 60 * 60, "more words than colours");
        [4 * (k % 60 + 1) as u8, 0, 4 * (k / 60) as u8 + 2, 255]
    }

    /// Which word a pixel's colour is, if any. The pixels a scaled-down
    /// image blends with the white around a word are none.
    fn word_of(r: u8, g: u8, b: u8) -> Option<usize> {
        if g > 1 || r < 3 || b < 1 {
            return None;
        }
        let kr = (r as usize + 2) / 4 - 1;
        let kb = (b as usize - 1) / 4;
        if kr >= 60 || kb >= 60 {
            return None;
        }
        let exact = Self::color(kb * 60 + kr);
        (r.abs_diff(exact[0]) <= 1 && b.abs_diff(exact[2]) <= 1).then_some(kb * 60 + kr)
    }

    fn plant(&mut self, text: &str, line: usize, x: u32, y: u32, w: u32, h: u32) {
        let color = Self::color(self.words.len());
        for py in y..y + h {
            for px in x..x + w {
                let i = ((py * self.width + px) * 4) as usize;
                self.pixels[i..i + 4].copy_from_slice(&color);
            }
        }
        self.words.push(Planted {
            text: text.to_string(),
            line,
            bounds: Bounds::new(x as f32, y as f32, w as f32, h as f32),
        });
    }

    /// The engine: `pixels` is `w` x `h`, RGBA (or BGRA when `bgra`), at
    /// `scale` times the sheet's size.
    fn read(&self, pixels: &[u8], w: u32, h: u32, bgra: bool, scale: f32) -> Vec<Line> {
        let mut boxes: Vec<Option<(u32, u32, u32, u32)>> = vec![None; self.words.len()];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let (r, g, b) = if bgra {
                    (pixels[i + 2], pixels[i + 1], pixels[i])
                } else {
                    (pixels[i], pixels[i + 1], pixels[i + 2])
                };
                let Some(k) = Self::word_of(r, g, b).filter(|k| *k < self.words.len()) else {
                    continue;
                };
                let b = boxes[k].get_or_insert((x, y, x, y));
                *b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
            }
        }
        let mut lines: Vec<(usize, Vec<Word>)> = Vec::new();
        for (k, found) in boxes.iter().enumerate() {
            let Some((x0, y0, x1, y1)) = *found else {
                continue;
            };
            let planted = &self.words[k];
            let seen = (x1 - x0 + 1) as f32 / (planted.bounds.width * scale);
            let chars = planted.text.chars().count();
            let shown = ((chars as f32 * seen).round() as usize).clamp(1, chars);
            let word = Word::new(
                planted.text.chars().take(shown).collect::<String>(),
                Bounds::new(
                    x0 as f32,
                    y0 as f32,
                    (x1 - x0 + 1) as f32,
                    (y1 - y0 + 1) as f32,
                ),
            );
            match lines.iter_mut().find(|(l, _)| *l == planted.line) {
                Some((_, words)) => words.push(word),
                None => lines.push((planted.line, vec![word])),
            }
        }
        lines.sort_by_key(|(l, _)| *l);
        lines
            .into_iter()
            .map(|(_, mut words)| {
                words.sort_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x));
                Line::from_words(words)
            })
            .collect()
    }

    /// Read the whole sheet in tiles of `tile` with `overlap`.
    fn read_tiled(&self, tile: u32, overlap: u32) -> Page {
        read_tiled(
            &self.pixels,
            self.width,
            self.height,
            tile,
            overlap,
            &mut |px, w, h| Ok(self.read(px, w, h, false, 1.0)),
        )
        .expect("reads")
    }

    /// What reading it should give: every planted word once, where it was
    /// planted, line by line.
    fn expected(&self) -> Vec<(String, Vec<(String, Bounds)>)> {
        let mut lines: Vec<(usize, Vec<(String, Bounds)>)> = Vec::new();
        for p in &self.words {
            match lines.iter_mut().find(|(l, _)| *l == p.line) {
                Some((_, words)) => words.push((p.text.clone(), p.bounds)),
                None => lines.push((p.line, vec![(p.text.clone(), p.bounds)])),
            }
        }
        lines.sort_by_key(|(l, _)| *l);
        lines
            .into_iter()
            .map(|(_, mut words)| {
                words.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
                let text: Vec<&str> = words.iter().map(|w| w.0.as_str()).collect();
                (text.join(" "), words)
            })
            .collect()
    }
}

fn as_expected(page: &Page) -> Vec<(String, Vec<(String, Bounds)>)> {
    page.lines
        .iter()
        .map(|l| {
            (
                l.text.clone(),
                l.words.iter().map(|w| (w.text.clone(), w.bounds)).collect(),
            )
        })
        .collect()
}

const NAMES: [&str; 13] = [
    "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet",
    "kilo", "lima", "mike",
];

#[test]
fn an_image_that_fits_is_read_once_as_the_engine_gave_it() {
    let pixels = vec![255u8; 300 * 100 * 4];
    let mut calls = Vec::new();
    // Some languages put no spaces between words; the engine's own line
    // text is what is kept.
    let page = read_tiled(&pixels, 300, 100, 300, 37, &mut |px, w, h| {
        calls.push((px.len(), w, h));
        Ok(vec![Line {
            text: "日本語".to_string(),
            words: vec![
                Word::new("日本", Bounds::new(1.0, 1.0, 20.0, 10.0)),
                Word::new("語", Bounds::new(21.0, 1.0, 10.0, 10.0)),
            ],
        }])
    })
    .unwrap();
    assert_eq!(calls, [(300 * 100 * 4, 300, 100)]);
    assert_eq!(page.text(), "日本語");
    assert_eq!(page.lines[0].words.len(), 2);
}

#[test]
fn a_wide_image_is_read_in_tiles_across_and_put_back_together() {
    let mut sheet = Sheet::new(1200, 60);
    for (k, name) in NAMES.iter().enumerate() {
        sheet.plant(name, 0, 15 + 90 * k as u32, 20, 60, 24);
    }
    let page = sheet.read_tiled(400, 100);
    assert_eq!(as_expected(&page), sheet.expected());
    assert_eq!(page.text(), NAMES.join(" "));
}

#[test]
fn a_tall_image_is_read_in_tiles_down_and_put_back_together() {
    let mut sheet = Sheet::new(200, 1500);
    for row in 0..33u32 {
        sheet.plant(
            NAMES[row as usize % 13],
            row as usize,
            10,
            20 + 45 * row,
            60,
            25,
        );
        sheet.plant("row", row as usize, 90, 20 + 45 * row, 40, 25);
    }
    let page = sheet.read_tiled(400, 100);
    assert_eq!(as_expected(&page), sheet.expected());
}

#[test]
fn a_big_image_is_read_across_and_down() {
    let mut sheet = Sheet::new(1200, 1200);
    for row in 0..26u32 {
        for (k, name) in NAMES.iter().enumerate() {
            sheet.plant(
                name,
                row as usize,
                15 + 90 * k as u32,
                20 + 45 * row,
                60,
                25,
            );
        }
    }
    let page = sheet.read_tiled(400, 100);
    assert_eq!(as_expected(&page), sheet.expected());
}

#[test]
fn two_real_lines_with_the_same_text_both_survive() {
    // Tiles of 334 rows start at 0, 233 and 466: the first two lines lie in
    // the overlap of the first two tiles, so both tiles read both.
    assert_eq!(spans(800, 400, 100), [(0, 334), (233, 334), (466, 334)]);
    let mut sheet = Sheet::new(300, 800);
    sheet.plant("same", 0, 20, 250, 60, 25);
    sheet.plant("text", 0, 100, 250, 60, 25);
    sheet.plant("same", 1, 20, 290, 60, 25);
    sheet.plant("text", 1, 100, 290, 60, 25);
    sheet.plant("same", 2, 20, 600, 60, 25);
    sheet.plant("text", 2, 100, 600, 60, 25);
    let page = sheet.read_tiled(400, 100);
    assert_eq!(page.text(), "same text\nsame text\nsame text");
    assert_eq!(as_expected(&page), sheet.expected());
}

#[test]
fn a_word_wider_than_the_overlap_is_not_lost() {
    // 150 px wide across a cut, with tiles overlapping by 100: no tile
    // sees all of it, so a cut-short copy is kept rather than nothing.
    let mut sheet = Sheet::new(800, 60);
    sheet.plant("supercalifragilistic", 0, 300, 20, 150, 24);
    let page = sheet.read_tiled(400, 100);
    let words: Vec<&Word> = page.lines.iter().flat_map(|l| &l.words).collect();
    assert!(!words.is_empty());
    for w in &words {
        assert!(w.bounds.overlap_area(&sheet.words[0].bounds) > 0.0, "{w:?}");
    }
}

#[test]
fn tiles_the_engine_takes_scaled_down_come_back_in_image_pixels() {
    // Tiles of up to 400 px for an engine that takes 200: each tile is
    // halved, and its words are doubled back.
    let mut sheet = Sheet::new(1200, 60);
    for (k, name) in NAMES.iter().enumerate() {
        sheet.plant(name, 0, 16 + 90 * k as u32, 20, 60, 24);
    }
    let page = read_tiled(
        &sheet.pixels,
        sheet.width,
        sheet.height,
        400,
        100,
        &mut |px, w, h| {
            let scale = 200.0 / w.max(h) as f32;
            read_within(px, w, h, 200, |bgra, sw, sh| {
                Ok(sheet.read(bgra, sw, sh, true, scale))
            })
        },
    )
    .expect("reads");
    assert_eq!(page.text(), NAMES.join(" "));
    let words: Vec<&Word> = page.lines.iter().flat_map(|l| &l.words).collect();
    for (word, planted) in words.iter().zip(&sheet.words) {
        let (a, b) = (word.bounds, planted.bounds);
        let near = (a.x - b.x).abs() <= 3.0
            && (a.y - b.y).abs() <= 3.0
            && (a.right() - b.right()).abs() <= 3.0
            && (a.bottom() - b.bottom()).abs() <= 3.0;
        assert!(near, "{a:?} is not where {b:?} was drawn");
    }
}

#[test]
fn an_engine_error_in_any_tile_is_the_result() {
    let sheet = Sheet::new(1000, 50);
    let mut calls = 0;
    let err = read_tiled(&sheet.pixels, 1000, 50, 400, 50, &mut |_, _, _| {
        calls += 1;
        if calls == 2 {
            Err(OcrError::Failed("tile two".into()))
        } else {
            Ok(Vec::new())
        }
    })
    .unwrap_err();
    assert_eq!(err, OcrError::Failed("tile two".into()));
}

#[test]
fn recognised_text_is_not_printed_by_debug_formatting() {
    let page = Page {
        lines: vec![Line::from_words(vec![Word::new(
            "hunter2",
            Bounds::new(0.0, 0.0, 1.0, 1.0),
        )])],
    };
    let shown = format!("{page:?} {:?}", page.lines[0].words[0]);
    assert!(!shown.contains("hunter2"), "{shown}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn other_platforms_read_with_tesseract_or_say_what_to_install() {
    use screen_mark::ocr::tesseract::NOT_INSTALLED;
    let white = vec![255u8; 64 * 32 * 4];
    match screen_mark::ocr::recognize(&white, 64, 32) {
        // A Tesseract is installed: a white image has no text.
        Ok(page) => assert_eq!(page.text().trim(), ""),
        Err(OcrError::NoEngine(m)) => assert!(m.contains("Tesseract"), "{m}"),
        Err(e) => panic!("{e}"),
    }
    let err = screen_mark::ocr::extract_text(&white, 64, 32).unwrap_err();
    assert!(
        err == NOT_INSTALLED
            || err.contains("language")
            || err == "No text found in the selected region",
        "{err}"
    );
}

/// Black text on white, drawn with screen-mark's own font.
#[cfg(target_os = "windows")]
fn page(lines: &[&str], font_size: f32) -> (Vec<u8>, u32, u32) {
    use screen_mark::tools::text_line_height;
    let (w, h) = (
        640u32,
        60 + lines.len() as u32 * text_line_height(font_size) as u32,
    );
    let mut sheet = blank(w, h);
    write(&mut sheet, w, 30, 30, &lines.join("\n"), font_size);
    (sheet, w, h)
}

#[cfg(target_os = "windows")]
fn blank(w: u32, h: u32) -> Vec<u8> {
    vec![255u8; (w * h * 4) as usize]
}

/// Draw `text` into an RGBA image `w` wide at (x, y), in black.
#[cfg(target_os = "windows")]
fn write(pixels: &mut [u8], w: u32, x: u32, y: u32, text: &str, font_size: f32) {
    use screen_mark::geometry::{Color, Point};
    use screen_mark::tools::{render_text_annotation, text_line_height};
    let lines = text.lines().count().max(1) as u32;
    let (pw, ph) = (
        (text.lines().map(|l| l.chars().count()).max().unwrap_or(1) as f32 * font_size) as u32 + 20,
        lines * text_line_height(font_size) as u32 + 20,
    );
    let mut pixmap = tiny_skia::Pixmap::new(pw, ph).unwrap();
    pixmap.fill(tiny_skia::Color::WHITE);
    render_text_annotation(
        &mut pixmap,
        &Point::new(0.0, 0.0),
        text,
        &Color::new(0.0, 0.0, 0.0, 1.0),
        font_size,
    );
    let h = pixels.len() as u32 / 4 / w;
    for row in 0..ph.min(h.saturating_sub(y)) {
        let cols = pw.min(w.saturating_sub(x)) as usize;
        let src = (row * pw) as usize * 4;
        let dst = ((y + row) * w + x) as usize * 4;
        pixels[dst..dst + cols * 4].copy_from_slice(&pixmap.data()[src..src + cols * 4]);
    }
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "needs a Windows OCR language (see the module comment)"]
fn windows_reads_text_line_by_line() {
    let (pixels, w, h) = page(&["Invoice 2048 is overdue", "Second line here"], 28.0);
    let text = screen_mark::ocr::extract_text(&pixels, w, h).expect("OCR runs");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text:?}");
    assert!(
        lines[0].contains("Invoice") && lines[0].contains("2048"),
        "{text:?}"
    );
    assert!(lines[1].contains("Second"), "{text:?}");
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "needs a Windows OCR language (see the module comment)"]
fn windows_gives_each_word_its_place() {
    let mut pixels = blank(800, 300);
    write(&mut pixels, 800, 40, 50, "Invoice 2048", 28.0);
    write(&mut pixels, 800, 300, 200, "overdue", 28.0);
    let page = screen_mark::ocr::recognize(&pixels, 800, 300).expect("OCR runs");
    let words: Vec<&Word> = page.lines.iter().flat_map(|l| &l.words).collect();
    let find = |text: &str| {
        words
            .iter()
            .find(|w| w.text == text)
            .unwrap_or_else(|| panic!("{text} not read: {:?}", page.text()))
            .bounds
    };
    let invoice = find("Invoice");
    let number = find("2048");
    let overdue = find("overdue");
    assert!((invoice.x - 40.0).abs() < 8.0, "{invoice:?}");
    assert!(invoice.y >= 50.0 && invoice.y < 50.0 + 28.0, "{invoice:?}");
    assert!(number.x > invoice.right(), "{number:?} after {invoice:?}");
    assert!((overdue.x - 300.0).abs() < 8.0, "{overdue:?}");
    assert!(
        overdue.y >= 200.0 && overdue.y < 200.0 + 28.0,
        "{overdue:?}"
    );
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "needs a Windows OCR language (see the module comment)"]
fn an_image_with_no_text_says_so() {
    let pixels = vec![255u8; 200 * 100 * 4];
    let err = screen_mark::ocr::extract_text(&pixels, 200, 100).unwrap_err();
    assert_eq!(err, "No text found in the selected region");
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "needs a Windows OCR language (see the module comment)"]
fn a_capture_wider_than_the_engine_allows_is_still_read() {
    // Wider than three 4K monitors side by side, and more than the
    // 10000 pixels the engine takes: it is read in tiles.
    let (small, w, h) = page(&["Wide capture"], 64.0);
    let (wide_w, wide_h) = (12_000u32, 1_400u32);
    let mut wide = vec![255u8; (wide_w * wide_h * 4) as usize];
    for y in 0..h as usize {
        let src = y * w as usize * 4;
        let dst = y * wide_w as usize * 4;
        wide[dst..dst + w as usize * 4].copy_from_slice(&small[src..src + w as usize * 4]);
    }
    let text = screen_mark::ocr::extract_text(&wide, wide_w, wide_h).expect("OCR runs");
    assert!(text.contains("Wide"), "{text:?}");
}

/// Where tiles go on Windows: the engine takes at least the preferred
/// tile, so tiles are the preferred size.
#[cfg(target_os = "windows")]
fn windows_tiles(len: u32) -> Vec<(u32, u32)> {
    use screen_mark::ocr::tiles::{overlap_for, PREFERRED_TILE};
    let max = windows::Media::Ocr::OcrEngine::MaxImageDimension().unwrap();
    assert!(max >= PREFERRED_TILE, "the engine takes {max}");
    spans(len, PREFERRED_TILE, overlap_for(PREFERRED_TILE))
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "needs a Windows OCR language (see the module comment)"]
fn a_tall_capture_is_read_in_tiles_down_with_every_line_once() {
    let (w, h) = (900u32, 12_000u32);
    let tiles = windows_tiles(h);
    assert!(tiles.len() >= 3, "{tiles:?}");
    let mut pixels = blank(w, h);
    // A line in the middle of each tile; and in each overlap, one cut by
    // the next tile's top edge, one cut by this tile's bottom edge, one
    // inside, and two lines that say the same thing.
    let mut rows: Vec<(u32, String)> = Vec::new();
    for (i, t) in tiles.iter().enumerate() {
        rows.push((t.0 + t.1 / 2, format!("Middle of tile {}", i + 1)));
    }
    for (i, pair) in tiles.windows(2).enumerate() {
        let (a, b) = (pair[0], pair[1]);
        let cut = a.0 + a.1;
        rows.push((b.0 - 15, format!("Top edge {}", i + 1)));
        rows.push((b.0 + 30, format!("Overlap {} line", i + 1)));
        rows.push((b.0 + 130, "Same words twice".to_string()));
        rows.push((b.0 + 180, "Same words twice".to_string()));
        rows.push((cut - 15, format!("Bottom edge {}", i + 1)));
    }
    rows.sort_by_key(|r| r.0);
    for (y, text) in &rows {
        write(&mut pixels, w, 40, *y, text, 24.0);
    }
    let page = screen_mark::ocr::recognize(&pixels, w, h).expect("OCR runs");
    let text = page.text();
    let read: Vec<&str> = text.lines().map(str::trim).collect();
    let wanted: Vec<&str> = rows.iter().map(|r| r.1.as_str()).collect();
    assert_eq!(read, wanted, "every line once, top to bottom");
    for (line, (y, _)) in page.lines.iter().zip(&rows) {
        let b = line.bounds().unwrap();
        assert!(
            (b.y - *y as f32).abs() < 24.0 && (b.x - 40.0).abs() < 8.0,
            "{b:?} is not at y {y}"
        );
    }
}

/// A screen full of 18 px text, in columns 640 px apart, with a card
/// number, a key or an email address planted on every seventh line. Returns
/// the pixels and how many secrets were planted.
#[cfg(target_os = "windows")]
fn screenful(w: u32, h: u32) -> (Vec<u8>, usize) {
    let mut pixels = blank(w, h);
    let words = [
        "Quarterly",
        "report",
        "for",
        "the",
        "north",
        "region",
        "shows",
        "revenue",
        "of",
        "48,213",
        "against",
        "a",
        "target",
        "of",
        "45,000",
        "with",
        "costs",
        "under",
        "budget",
        "and",
        "three",
        "open",
        "items",
        "remaining",
        "before",
        "close",
    ];
    let planted = [
        "Card 4012 8888 8888 1881 exp 12/29",
        "AWS key AKIAIOSFODNN7EXAMPLE in use",
        "Contact jane.doe@example.com today",
    ];
    let mut row = 0;
    let mut y = 10;
    let mut count = 0;
    while y + 30 < h {
        let mut x = 10;
        while x + 400 < w {
            let text = if row % 7 == 3 {
                count += 1;
                planted[(row / 7) % planted.len()].to_string()
            } else {
                (0..8)
                    .map(|k| words[(row * 5 + k + x as usize / 7) % words.len()])
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            write(&mut pixels, w, x, y, &text, 18.0);
            x += 640;
        }
        y += 28;
        row += 1;
    }
    (pixels, count)
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "times Windows OCR and the scanner; run with --nocapture to see the numbers"]
fn ocr_time_on_large_captures() {
    use std::time::Instant;
    // The limit for the scan before an output leaves: a 4K screen full of
    // text, OCR and scanner together, on a quiet machine. Measured on an
    // i7-14700HX: 0.6 to 1.2 s; other builds running at once pushed it to
    // 2.7 s, so run this alone.
    const LIMIT_4K_MS: u128 = 2000;
    let mut results = Vec::new();
    for (name, w, h) in [
        ("1920 x 1080", 1920u32, 1080u32),
        ("3840 x 2160 (4K)", 3840, 2160),
        ("7680 x 2160 (two 4K)", 7680, 2160),
        ("1920 x 12000 (tall)", 1920, 12_000),
    ] {
        let (pixels, planted) = screenful(w, h);
        let started = Instant::now();
        let page = screen_mark::ocr::recognize(&pixels, w, h).expect("OCR runs");
        let ocr_ms = started.elapsed().as_millis();
        let started = Instant::now();
        let hits = screen_mark::scan::find(&page);
        let find_ms = started.elapsed().as_millis();
        println!(
            "{name}: OCR {ocr_ms} ms, {} words, scanner {find_ms} ms, {} hits of {planted} planted",
            page.word_count(),
            hits.len()
        );
        assert!(!hits.is_empty(), "{name}: the planted secrets are found");
        results.push((name, ocr_ms + find_ms));
    }
    let (_, four_k) = results[1];
    assert!(
        four_k < LIMIT_4K_MS,
        "a 4K screen took {four_k} ms, over {LIMIT_4K_MS}"
    );
}
