//! Reading an image bigger than an engine takes: in overlapping tiles,
//! across and down, then putting the words back together.
//!
//! A word that a tile's edge cuts through is read whole by the next tile,
//! as long as it is narrower than the overlap. Where two tiles both read a
//! word, the copy farther from its tile's cut edges is kept. Repeats are
//! found by place, never by text: two lines that say the same thing in two
//! places are both real, and a word one tile cut short ("Wid") is the same
//! word as the next tile's "Wide".

use std::collections::HashMap;

use super::{join, Bounds, Line, OcrError, Page, Word};

/// The largest tile read in one go, whatever the engine takes. A bigger
/// tile costs more memory (the pixels are copied for the engine) without
/// reading any faster.
pub const PREFERRED_TILE: u32 = 4096;

/// The tile size for an engine that takes images up to `max_side` a side.
pub fn tile_side(max_side: u32) -> u32 {
    max_side.clamp(1, PREFERRED_TILE)
}

/// How much neighbouring tiles overlap: wider than any word on a screen at
/// the preferred tile size (512 px).
pub fn overlap_for(tile: u32) -> u32 {
    tile / 8
}

/// One tile, in image pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Where tiles go along a side `len` pixels long: `(start, length)` for
/// each, no longer than `tile`, overlapping by at least `overlap` (at most
/// half a tile), all the same length and spread evenly to both ends.
pub fn spans(len: u32, tile: u32, overlap: u32) -> Vec<(u32, u32)> {
    let tile = tile.max(1) as u64;
    let len64 = len as u64;
    if len64 <= tile {
        return vec![(0, len)];
    }
    let overlap = (overlap as u64).min(tile / 2);
    let n = (len64 - overlap).div_ceil(tile - overlap);
    let size = (len64 + (n - 1) * overlap).div_ceil(n);
    let room = len64 - size;
    (0..n)
        .map(|i| ((i * room / (n - 1)) as u32, size as u32))
        .collect()
}

/// The tiles covering a `width` x `height` image, a row at a time from the
/// top left.
pub fn plan(width: u32, height: u32, tile: u32, overlap: u32) -> Vec<Tile> {
    let across = spans(width, tile, overlap);
    spans(height, tile, overlap)
        .into_iter()
        .flat_map(|(y, h)| {
            across.iter().map(move |&(x, w)| Tile {
                x,
                y,
                width: w,
                height: h,
            })
        })
        .collect()
}

/// Reads one tile: its RGBA pixels and size in, its lines (in its own
/// pixels) out.
pub type ReadTile<'a> = dyn FnMut(&[u8], u32, u32) -> Result<Vec<Line>, OcrError> + 'a;

/// Read `pixels` (RGBA, `width` x `height`) with `read`, a tile at a time
/// when the image is bigger than `tile` either way. `read` gets each tile's
/// RGBA pixels and size and returns its lines in the tile's own pixels;
/// they come back here in the image's. An image that fits in one tile goes
/// to `read` as it is, and its lines come back exactly as `read` gave them.
pub fn read_tiled(
    pixels: &[u8],
    width: u32,
    height: u32,
    tile: u32,
    overlap: u32,
    read: &mut ReadTile<'_>,
) -> Result<Page, OcrError> {
    super::check_size(pixels, width, height)?;
    let tiles = plan(width, height, tile, overlap);
    if let [only] = tiles.as_slice() {
        let bytes = only.width as usize * only.height as usize * 4;
        return Ok(Page {
            lines: read(&pixels[..bytes], width, height)?,
        });
    }
    let mut found = Vec::new();
    let mut crop = Vec::new();
    for (i, t) in tiles.iter().enumerate() {
        copy_tile(pixels, width, t, &mut crop);
        for mut line in read(&crop, t.width, t.height)? {
            for word in &mut line.words {
                word.bounds = word.bounds.moved(t.x as f32, t.y as f32);
            }
            found.push((i, line));
        }
    }
    tracing::debug!("OCR read {width} x {height} in {} tiles", tiles.len());
    Ok(merge(&tiles, width, height, found))
}

/// The tile's pixels, a row at a time, into `out`.
fn copy_tile(pixels: &[u8], width: u32, t: &Tile, out: &mut Vec<u8>) {
    out.clear();
    out.reserve(t.width as usize * t.height as usize * 4);
    let stride = width as usize * 4;
    for row in t.y as usize..(t.y + t.height) as usize {
        let start = row * stride + t.x as usize * 4;
        out.extend_from_slice(&pixels[start..start + t.width as usize * 4]);
    }
}

/// A word as a tile read it.
struct Found {
    tile: usize,
    /// Which line read by any tile (an index into `merge`'s `lines`).
    line: usize,
    word: Word,
    /// How far the word is from its tile's nearest cut edge (one that isn't
    /// the image's edge). The copy with the most room is the one kept.
    room: f32,
}

/// What `merge` needs of each line a tile read, besides its words.
struct LineInfo {
    text: String,
    /// What the engine put between its words: nothing for some languages.
    between: &'static str,
    words: usize,
}

/// Grid cells for finding words near a place, in pixels.
const CELL: f32 = 256.0;

fn cells(b: &Bounds) -> impl Iterator<Item = (i32, i32)> {
    let cell = |v: f32| (v / CELL).floor() as i32;
    let (x0, x1) = (cell(b.x), cell(b.right()));
    let (y0, y1) = (cell(b.y), cell(b.bottom()));
    (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| (x, y)))
}

/// Whether two words, read by different tiles, are one word: most of the
/// smaller one lies inside the other.
fn same_place(a: &Bounds, b: &Bounds) -> bool {
    a.overlap_area(b) > 0.5 * a.area().min(b.area())
}

fn room(t: &Tile, width: u32, height: u32, b: &Bounds) -> f32 {
    let mut room = f32::INFINITY;
    if t.x > 0 {
        room = room.min(b.x - t.x as f32);
    }
    if t.x + t.width < width {
        room = room.min((t.x + t.width) as f32 - b.right());
    }
    if t.y > 0 {
        room = room.min(b.y - t.y as f32);
    }
    if t.y + t.height < height {
        room = room.min((t.y + t.height) as f32 - b.bottom());
    }
    room
}

/// Lines that are one line across tiles.
struct Groups(Vec<usize>);

impl Groups {
    fn find(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.0[a.max(b)] = a.min(b);
        }
    }
}

/// Put the tiles' lines (in image pixels) back together as one page.
///
/// Each word is kept once: in the order of most room to a cut edge first, a
/// word lying where a kept word from another tile already is is a repeat
/// and is dropped, and its line and the kept word's line become one line.
/// Lines come out in the order the tiles read them, tile by tile, a joined
/// line where its first part was; a joined line's words are put in order
/// from left to right.
fn merge(tiles: &[Tile], width: u32, height: u32, read: Vec<(usize, Line)>) -> Page {
    let mut lines = Vec::with_capacity(read.len());
    let mut found = Vec::new();
    for (tile, line) in read {
        let between = if line.words.len() > 1 && line.text == join(&line.words, "") {
            ""
        } else {
            " "
        };
        let index = lines.len();
        lines.push(LineInfo {
            text: line.text,
            between,
            words: line.words.len(),
        });
        for word in line.words {
            let room = room(&tiles[tile], width, height, &word.bounds);
            found.push(Found {
                tile,
                line: index,
                word,
                room,
            });
        }
    }

    let mut order: Vec<usize> = (0..found.len()).collect();
    order.sort_by(|&a, &b| found[b].room.total_cmp(&found[a].room).then(a.cmp(&b)));
    let mut kept = vec![false; found.len()];
    let mut near: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    let mut groups = Groups((0..lines.len()).collect());
    for i in order {
        let here = found[i].word.bounds;
        let repeat_of = cells(&here).find_map(|cell| {
            near.get(&cell)?.iter().copied().find(|&k| {
                found[k].tile != found[i].tile && same_place(&found[k].word.bounds, &here)
            })
        });
        match repeat_of {
            Some(k) => groups.join(found[k].line, found[i].line),
            None => {
                kept[i] = true;
                for cell in cells(&here) {
                    near.entry(cell).or_default().push(i);
                }
            }
        }
    }

    let mut members: Vec<Vec<usize>> = vec![Vec::new(); lines.len()];
    for (i, f) in found.iter().enumerate() {
        if kept[i] {
            members[groups.find(f.line)].push(i);
        }
    }
    let mut page = Page::default();
    for line in 0..lines.len() {
        let mut ids = std::mem::take(&mut members[groups.find(line)]);
        let Some(&first) = ids.first() else {
            continue;
        };
        let first_line = found[first].line;
        let one_line = ids.iter().all(|&i| found[i].line == first_line);
        if !one_line {
            ids.sort_by(|&a, &b| {
                found[a]
                    .word
                    .bounds
                    .x
                    .total_cmp(&found[b].word.bounds.x)
                    .then(a.cmp(&b))
            });
        }
        let words: Vec<Word> = ids.iter().map(|&i| found[i].word.clone()).collect();
        let info = &lines[first_line];
        let text = if one_line && words.len() == info.words {
            info.text.clone()
        } else {
            join(&words, info.between)
        };
        page.lines.push(Line { text, words });
    }
    page
}
