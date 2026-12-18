//! Scrolling capture's stitcher: frames of one screen region in, one tall
//! image out. No platform code and no I/O: the frames come from a region
//! grab (`capture::RegionGrabber`), and everything stays in memory. Nothing
//! is logged, so no pixel or size reaches the log from here.
//!
//! A session starts with the first frame and takes the rest one at a time
//! as they are grabbed, 10 to 20 a second while the user scrolls:
//!
//! ```no_run
//! # use screen_mark::stitch::{End, Frame, Step, Stitcher};
//! # fn grab() -> Vec<u8> { Vec::new() }
//! # let (w, h, max_height) = (800, 600, 65_535);
//! let first = grab();
//! let mut session = Stitcher::new(Frame::new(&first, w, h)?, max_height)?;
//! loop {
//!     let next = grab();
//!     match session.push(Frame::new(&next, w, h)?)? {
//!         Step::NoOverlap => { /* "Scrolled too far: scroll back up a little" */ }
//!         Step::Ambiguous => { /* "Can't tell where that goes: scroll by less" */ }
//!         Step::Full(_) => break,
//!         _ => {}
//!     }
//!     let _readout = session.height();
//! #   break;
//! }
//! let image = session.finish(End::Finished);
//! # Ok::<(), screen_mark::stitch::StitchError>(())
//! ```
//!
//! How a frame is placed:
//!
//! - Each row is summarised by the sums of `r + 2g + b` over blocks of up to
//!   16 columns ("cells"), not by an exact hash: an exact hash breaks on a
//!   one-level change, and glyph edges come out a little differently from
//!   one frame to the next. Two cells match within about 4% of their range.
//! - The columns near the left and right edges are left out (a window's
//!   scrollbar sits there, and its thumb moves at its own speed), and a row
//!   still matches with a few changed cells (a caret, a spinner, a pane's
//!   own scrollbar), and a frame with a few changed rows.
//! - Rows that stay put at the top and bottom while the rest moves are a
//!   sticky header and footer. The first frame placed after the first one
//!   fixes them: the header comes from the first frame, the footer from the
//!   lowest frame, and each appears once.
//! - The frame is matched against what is already stitched, near where the
//!   last placed frame was, and then anywhere (the user scrolled far back
//!   up). An offset counts only when at least a few rows with detail line
//!   up, so a blank stretch matches nothing. When more than one place
//!   fits, the cells that differ beyond the tolerance decide: lines that
//!   only look alike (numbered lines whose text repeats, as in a log or a
//!   list) differ there at every wrong place and not at the right one. Rows
//!   that truly repeat (a table with the same row over and over) leave no
//!   place clearly closer, and the frame is dropped rather than guessed; no
//!   place that fits drops it too. Either way what is stitched is kept.
//! - Frames inside what is stitched, or above where it started, add
//!   nothing: only scrolling down adds rows.
//!
//! The stitched rows are kept in chunks, so growing never copies them;
//! `finish` copies them once into one buffer, so for that moment the image
//! is held twice.
//!
//! What it can't do: content that scrolls by a fraction of a pixel (it
//! lines frames up to whole rows), an animation bigger than a few cells
//! across, and a blank stretch taller than the region, which leaves nothing
//! to line up with.

use crate::capture::CapturedScreen;

/// The smallest region a session takes, in pixels.
pub const MIN_WIDTH: u32 = 32;
pub const MIN_HEIGHT: u32 = 64;

/// The fewest rows two frames must share to be lined up.
const MIN_OVERLAP: usize = 24;
/// The fewest rows with detail (rows that differ from the row above) that
/// must line up for an offset to count.
const MIN_DETAIL: usize = 6;
/// How far apart two cells may be and still match, per pixel of the cell's
/// width, on the `r + 2g + b` scale of 0 to 1020: about 4%.
const TOLERANCE_PER_PIXEL: u32 = 40;
/// Rows with detail tried before an offset is checked in full, and how many
/// of them may differ.
const SAMPLES: usize = 8;
const SAMPLE_MISSES: usize = 2;
/// Of several places that fit, every one but the winner must have this many
/// changed cells more than twice the winner's rate over as many rows: a
/// margin over noise.
const CLEARLY_MORE: u64 = 2;
/// Rows in each chunk of the stitched image after the first frame's.
const CHUNK_ROWS: usize = 512;

/// One frame: RGBA pixels, row by row.
#[derive(Debug, Clone, Copy)]
pub struct Frame<'a> {
    pixels: &'a [u8],
    width: u32,
    height: u32,
}

impl<'a> Frame<'a> {
    pub fn new(pixels: &'a [u8], width: u32, height: u32) -> Result<Self, StitchError> {
        if pixels.len() as u64 != width as u64 * height as u64 * 4 {
            return Err(StitchError::BadBuffer { width, height });
        }
        Ok(Self {
            pixels,
            width,
            height,
        })
    }

    /// A region grab as a frame.
    pub fn of(shot: &'a CapturedScreen) -> Result<Self, StitchError> {
        Self::new(&shot.pixels, shot.width, shot.height)
    }

    fn row_bytes(&self) -> usize {
        self.width as usize * 4
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StitchError {
    #[error("the frame's pixels don't fill {width}x{height}")]
    BadBuffer { width: u32, height: u32 },
    #[error(
        "a {width}x{height} area is too small for a scrolling capture \
         (at least {MIN_WIDTH}x{MIN_HEIGHT})"
    )]
    TooSmall { width: u32, height: u32 },
    #[error("the frame is {got_width}x{got_height}, not {width}x{height}")]
    SizeChanged {
        width: u32,
        height: u32,
        got_width: u32,
        got_height: u32,
    },
    #[error("a {height} px frame is taller than the {max_height} px the size limit allows")]
    OverBudget { height: u32, max_height: u32 },
}

/// What one frame did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The view hasn't moved (small changed areas aside): nothing added.
    Unchanged,
    /// The frame added this many rows at the bottom.
    Grew(u32),
    /// The frame lies inside what is already stitched (the view went back
    /// up): nothing added.
    Inside,
    /// The frame reaches above where the capture started: only scrolling
    /// down adds to it. Nothing added.
    Above,
    /// The frame shares no rows with what is stitched (scrolled too far
    /// between two grabs, or a blank stretch): dropped. Scrolling back to
    /// where it stopped picks it up again.
    NoOverlap,
    /// The frame fits in more than one place (rows that repeat): dropped
    /// rather than guessed. A smaller scroll can tell the places apart.
    Ambiguous,
    /// The image reached the size limit: the frame added this many rows and
    /// nothing more will be added.
    Full(u32),
}

/// How the caller ended the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The user finished, or auto-scroll reached the end.
    Finished,
    /// It stopped because the view stopped moving: an idle timeout, or
    /// auto-scroll that can't move the content any more.
    Stalled,
}

/// What the image holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Everything up to where the view was at the end.
    Finished,
    /// Everything up to where the view stopped moving.
    Stalled,
    /// It stops short of where the view ended.
    Incomplete(Shortfall),
}

/// Why an image stops short.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortfall {
    /// The frames after the last one stitched shared no rows with it.
    NoOverlap,
    /// They fitted in more than one place.
    Ambiguous,
    /// The image reached the size limit.
    Budget,
}

/// The stitched image: RGBA, `width` x `height`.
#[derive(Debug, Clone)]
pub struct Stitched {
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub status: Status,
}

/// Whether two frames show the same view, small changed areas (a caret, a
/// spinner) aside, by the same rule the stitcher uses for `Step::Unchanged`.
/// For waiting until a scrolled view settles.
pub fn same_view(a: Frame<'_>, b: Frame<'_>) -> bool {
    if (a.width, a.height) != (b.width, b.height) {
        return false;
    }
    if a.width < MIN_WIDTH || a.height < MIN_HEIGHT {
        return a.pixels == b.pixels;
    }
    let grid = Grid::new(a.width);
    let mut ra = Rows::new(grid.blocks);
    let mut rb = Rows::new(grid.blocks);
    grid.measure(a, &mut ra);
    grid.measure(b, &mut rb);
    grid.in_place(&ra, &rb).unchanged
}

/// A scrolling-capture session. See the module comment.
pub struct Stitcher {
    grid: Grid,
    width: u32,
    /// A frame's height.
    height: u32,
    max_height: u32,
    /// The rows stitched so far, the footer apart: RGBA, in chunks, so that
    /// growing never copies what is already there (at 4K a tall capture is
    /// hundreds of MB, and one copy would hold up a frame). The first chunk
    /// is the first frame; the rest hold `CHUNK_ROWS` rows each.
    canvas: Vec<Vec<u8>>,
    /// Their cells.
    canvas_rows: Rows,
    /// Canvas rows above this are the first frame's header.
    content_top: usize,
    /// The header and footer heights, fixed by the first frame placed after
    /// the first one.
    bands: Option<(usize, usize)>,
    /// The footer's pixels, from the lowest frame placed.
    footer: Vec<u8>,
    /// The cells of the last frame placed, and the canvas row of its first
    /// row (negative above the first frame).
    reference: Rows,
    at: i64,
    /// Scratch for the frame being placed.
    incoming: Rows,
    detail: Vec<u32>,
    full: bool,
    /// Set while frames are dropped, until one lines up again.
    missing: Option<Shortfall>,
}

impl Stitcher {
    /// Start with the first frame. `max_height` is the tallest image the
    /// app's size limit allows at this width: the smaller of its largest
    /// side and its largest area divided by the width.
    pub fn new(first: Frame<'_>, max_height: u32) -> Result<Self, StitchError> {
        if first.width < MIN_WIDTH || first.height < MIN_HEIGHT {
            return Err(StitchError::TooSmall {
                width: first.width,
                height: first.height,
            });
        }
        if first.height > max_height {
            return Err(StitchError::OverBudget {
                height: first.height,
                max_height,
            });
        }
        let grid = Grid::new(first.width);
        let mut reference = Rows::new(grid.blocks);
        grid.measure(first, &mut reference);
        Ok(Self {
            grid,
            width: first.width,
            height: first.height,
            max_height,
            canvas: vec![first.pixels.to_vec()],
            canvas_rows: reference.clone(),
            content_top: 0,
            bands: None,
            footer: Vec::new(),
            reference,
            at: 0,
            incoming: Rows::new(grid.blocks),
            detail: Vec::new(),
            full: false,
            missing: None,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    /// The height of the image so far.
    pub fn height(&self) -> u32 {
        (self.canvas_rows.len() + self.footer.len() / self.row_bytes()) as u32
    }

    /// Place the next frame. A frame of another size is refused and changes
    /// nothing.
    pub fn push(&mut self, frame: Frame<'_>) -> Result<Step, StitchError> {
        if (frame.width, frame.height) != (self.width, self.height) {
            return Err(StitchError::SizeChanged {
                width: self.width,
                height: self.height,
                got_width: frame.width,
                got_height: frame.height,
            });
        }
        if self.full {
            return Ok(Step::Full(0));
        }
        let mut incoming = std::mem::take(&mut self.incoming);
        self.grid.measure(frame, &mut incoming);
        let step = match self.locate(&incoming) {
            Found::Unchanged => {
                self.missing = None;
                Step::Unchanged
            }
            Found::Lost(why) => {
                self.missing = Some(why);
                match why {
                    Shortfall::Ambiguous => Step::Ambiguous,
                    _ => Step::NoOverlap,
                }
            }
            Found::At { p, top, bottom } => {
                let step = self.place(frame, &incoming, p, top, bottom);
                std::mem::swap(&mut self.reference, &mut incoming);
                self.at = p;
                self.missing = None;
                step
            }
        };
        self.incoming = incoming;
        Ok(step)
    }

    /// End the session. The status is `Incomplete` when the image stops
    /// short of where the view ended (frames dropped since the last one
    /// placed, or the size limit), and otherwise what `end` says.
    pub fn finish(mut self, end: End) -> Stitched {
        let status = if self.full {
            Status::Incomplete(Shortfall::Budget)
        } else if let Some(why) = self.missing {
            Status::Incomplete(why)
        } else {
            match end {
                End::Finished => Status::Finished,
                End::Stalled => Status::Stalled,
            }
        };
        let height = self.height();
        // One copy into a single buffer, each chunk freed once copied.
        let mut pixels = Vec::with_capacity(height as usize * self.row_bytes());
        for chunk in std::mem::take(&mut self.canvas) {
            pixels.extend_from_slice(&chunk);
        }
        pixels.extend_from_slice(&self.footer);
        Stitched {
            pixels,
            width: self.width,
            height,
            status,
        }
    }

    fn row_bytes(&self) -> usize {
        self.width as usize * 4
    }

    /// Where the frame goes: the canvas row of its first row.
    fn locate(&mut self, new: &Rows) -> Found {
        let h = self.height as usize;
        let still = self.grid.in_place(&self.reference, new);
        if still.unchanged {
            return Found::Unchanged;
        }
        let (top, bottom) = (still.top, still.bottom);
        // Bands for matching: the session's, or wider when more stayed put.
        let (t, b) = match self.bands {
            Some((ts, bs)) => (top.max(ts), bottom.max(bs)),
            None => (top, bottom),
        };
        if t + b + MIN_OVERLAP > h {
            return Found::Lost(Shortfall::NoOverlap);
        }
        self.grid.find_detail(new, &mut self.detail);
        // The canvas rows that hold content. Until the bands are known the
        // canvas is the first frame, and its own bands are not content.
        let fit = Fit {
            t: t as i64,
            b: b as i64,
            c0: match self.bands {
                Some(_) => self.content_top,
                None => top,
            } as i64,
            c1: match self.bands {
                Some(_) => self.canvas_rows.len(),
                None => h - bottom,
            } as i64,
        };

        let reach = (h - t - b - MIN_OVERLAP) as i64;
        let near = (self.at - reach, self.at + reach);
        let mut found = Vec::new();
        self.search(new, fit, near, MIN_OVERLAP, &mut found);
        let choice = match self.choose(new, &found) {
            Choice::None => {
                // Anywhere in what is stitched: scrolled back up further than
                // one view. Most of the frame has to line up there.
                let need = MIN_OVERLAP.max((h - t - b) / 2);
                found.clear();
                self.search(new, fit, (i64::MIN, near.0 - 1), need, &mut found);
                self.search(new, fit, (near.1 + 1, i64::MAX), need, &mut found);
                self.choose(new, &found)
            }
            choice => choice,
        };
        match choice {
            Choice::One(p) if p == self.at => Found::Unchanged,
            Choice::One(p) => Found::At { p, top, bottom },
            Choice::Many => Found::Lost(Shortfall::Ambiguous),
            Choice::None => Found::Lost(Shortfall::NoOverlap),
        }
    }

    /// Every offset in `range` where the frame's rows `t..h - b` line up
    /// with the canvas's content rows, sharing at least `need` rows.
    fn search(
        &self,
        new: &Rows,
        fit: Fit,
        range: (i64, i64),
        need: usize,
        out: &mut Vec<Candidate>,
    ) {
        let h = self.height as i64;
        let need = need as i64;
        let lo = range.0.max(fit.c0 - (h - fit.b) + need);
        let hi = range.1.min(fit.c1 - fit.t - need);
        for p in lo..=hi {
            if let Some(c) = self.try_at(new, fit, p, need) {
                out.push(c);
            }
        }
    }

    fn try_at(&self, new: &Rows, fit: Fit, p: i64, need: i64) -> Option<Candidate> {
        let h = self.height as i64;
        let y0 = fit.t.max(fit.c0 - p);
        let y1 = (h - fit.b).min(fit.c1 - p);
        if y1 - y0 < need {
            return None;
        }
        let (y0, y1) = (y0 as usize, y1 as usize);
        let canvas_row = |y: usize| self.canvas_rows.row((p + y as i64) as usize);

        let d0 = self.detail.partition_point(|&y| (y as usize) < y0);
        let d1 = self.detail.partition_point(|&y| (y as usize) < y1);
        let details = d1 - d0;
        if details < MIN_DETAIL {
            return None;
        }
        // A few rows with detail first: most offsets fail here.
        let samples = SAMPLES.min(details);
        let mut misses = 0;
        for i in 0..samples {
            let y = self.detail[d0 + i * details / samples] as usize;
            if self.grid.mismatch(new.row(y), canvas_row(y)) {
                misses += 1;
                if misses > SAMPLE_MISSES {
                    return None;
                }
            }
        }

        let allowed = ((y1 - y0) / 25).max(2);
        let mut mismatched = 0;
        let mut lined_up = 0;
        let mut next_detail = d0;
        for y in y0..y1 {
            let is_detail = self.detail.get(next_detail) == Some(&(y as u32));
            if is_detail {
                next_detail += 1;
            }
            if self.grid.mismatch(new.row(y), canvas_row(y)) {
                mismatched += 1;
                if mismatched > allowed {
                    return None;
                }
            } else if is_detail {
                lined_up += 1;
            }
        }
        if lined_up < MIN_DETAIL {
            return None;
        }
        Some(Candidate {
            p,
            rows: (y0, y1),
            details,
            mismatched,
        })
    }

    /// One offset, more than one that fits, or none. Offsets next to each
    /// other are one place seen a row off (soft edges match a row away);
    /// of those the one with the smallest difference wins. Of several
    /// places, the one with clearly fewer cells changed beyond the
    /// tolerance wins, or none does.
    fn choose(&self, new: &Rows, found: &[Candidate]) -> Choice {
        let Some(best) = found.iter().min_by_key(|c| c.mismatched) else {
            return Choice::None;
        };
        let slack = (best.details / 10).max(2);
        let near: Vec<&Candidate> = found
            .iter()
            .filter(|c| c.mismatched <= best.mismatched + slack)
            .collect();
        let picks: Vec<&Candidate> = near
            .chunk_by(|a, b| b.p == a.p + 1)
            .map(|place| self.closest(new, place))
            .collect();
        let [first, rest @ ..] = picks.as_slice() else {
            return Choice::None;
        };
        if rest.is_empty() {
            return Choice::One(first.p);
        }
        // Rows that differ in a few cells match, so a caret or a spinner
        // doesn't break a match. Lines that only look alike match that way
        // too, at every place their text repeats; at the wrong places their
        // numbers or words differ beyond the tolerance, at the right one
        // nothing does.
        let changed: Vec<(i64, u64, u64)> = picks
            .iter()
            .map(|c| {
                let (cells, rows) = self.changed_cells(new, c);
                (c.p, cells, rows)
            })
            .collect();
        let (p, cells, rows) = *changed
            .iter()
            .min_by(|a, b| (a.1 * b.2).cmp(&(b.1 * a.2)))
            .expect("two places or more");
        // Every other place has at least twice the winner's changed cells
        // per row, and a few more than that.
        let clearly = changed
            .iter()
            .filter(|o| o.0 != p)
            .all(|&(_, o_cells, o_rows)| {
                o_cells * rows >= 2 * cells * o_rows + CLEARLY_MORE * rows
            });
        if clearly {
            Choice::One(p)
        } else {
            Choice::Many
        }
    }

    /// Cells of the frame's rows that differ from the canvas beyond the
    /// tolerance where `c` puts them, and how many rows that counts over.
    fn changed_cells(&self, new: &Rows, c: &Candidate) -> (u64, u64) {
        let (y0, y1) = c.rows;
        let cells = (y0..y1)
            .map(|y| {
                let row = self.canvas_rows.row((c.p + y as i64) as usize);
                self.grid.changed(new.row(y), row) as u64
            })
            .sum();
        (cells, (y1 - y0) as u64)
    }

    /// Of neighbouring offsets (one place seen a row off), the one with the
    /// smallest mean difference.
    fn closest<'c>(&self, new: &Rows, place: &[&'c Candidate]) -> &'c Candidate {
        let difference = |c: &Candidate| -> (u64, u64) {
            let (y0, y1) = c.rows;
            let sum = (y0..y1)
                .map(|y| {
                    let a = new.row(y);
                    let b = self.canvas_rows.row((c.p + y as i64) as usize);
                    a.cells
                        .iter()
                        .zip(b.cells)
                        .map(|(x, y)| x.abs_diff(*y) as u64)
                        .sum::<u64>()
                })
                .sum();
            (sum, (y1 - y0) as u64)
        };
        let mut pick = place[0];
        let mut pick_diff = difference(pick);
        for &c in &place[1..] {
            let d = difference(c);
            // Mean difference per row: sum_a / rows_a < sum_b / rows_b.
            if d.0 * pick_diff.1 < pick_diff.0 * d.1 {
                pick = c;
                pick_diff = d;
            }
        }
        pick
    }

    /// Put a frame that lined up at canvas row `p`. `top` and `bottom` are
    /// the rows that stayed put between it and the last frame placed.
    fn place(&mut self, frame: Frame<'_>, new: &Rows, p: i64, top: usize, bottom: usize) -> Step {
        let h = self.height as usize;
        let stride = self.row_bytes();
        if self.bands.is_none() {
            // The first frame placed after the first one: what stayed put at
            // the top and bottom of both is a header and footer. The canvas
            // is still the first frame; its bottom band becomes the footer.
            self.bands = Some((top, bottom));
            self.content_top = top;
            let keep = h - bottom;
            self.footer = self.canvas[0].split_off(keep * stride);
            self.canvas_rows.truncate(keep);
        }
        let (_, footer_rows) = self.bands.unwrap_or((0, 0));
        let end = self.canvas_rows.len() as i64;
        let bottom_row = p + (h - footer_rows) as i64;
        if p < 0 {
            return Step::Above;
        }
        if bottom_row <= end {
            return Step::Inside;
        }
        let from = (end - p) as usize;
        let mut rows = (bottom_row - end) as usize;
        let room = (self.max_height as usize).saturating_sub(end as usize + footer_rows);
        if rows > room {
            rows = room;
            self.full = true;
        }
        self.append(&frame.pixels[from * stride..(from + rows) * stride]);
        self.canvas_rows.extend_from(new, from, from + rows);
        self.footer.clear();
        self.footer
            .extend_from_slice(&frame.pixels[(h - footer_rows) * stride..]);
        if self.full {
            Step::Full(rows as u32)
        } else {
            Step::Grew(rows as u32)
        }
    }

    /// Add rows at the bottom of the canvas: into the room the last chunk
    /// has, then into new chunks. No chunk ever grows past its capacity, so
    /// nothing already stitched is copied.
    fn append(&mut self, mut bytes: &[u8]) {
        let chunk_bytes = CHUNK_ROWS * self.row_bytes();
        while !bytes.is_empty() {
            let last = match self.canvas.last_mut() {
                Some(last) if last.len() < last.capacity() => last,
                _ => {
                    self.canvas.push(Vec::with_capacity(chunk_bytes));
                    continue;
                }
            };
            let n = (last.capacity() - last.len()).min(bytes.len());
            last.extend_from_slice(&bytes[..n]);
            bytes = &bytes[n..];
        }
    }
}

enum Found {
    Unchanged,
    At { p: i64, top: usize, bottom: usize },
    Lost(Shortfall),
}

enum Choice {
    None,
    One(i64),
    Many,
}

/// What a frame is matched on: its rows `t..h - b` against the canvas rows
/// `c0..c1`.
#[derive(Clone, Copy)]
struct Fit {
    t: i64,
    b: i64,
    c0: i64,
    c1: i64,
}

struct Candidate {
    p: i64,
    /// The frame's rows that overlap the canvas.
    rows: (usize, usize),
    /// How many of them have detail.
    details: usize,
    mismatched: usize,
}

/// How a frame compares with the last one where it is.
struct InPlace {
    /// Rows that match from the top, and from the bottom.
    top: usize,
    bottom: usize,
    unchanged: bool,
}

/// The cells' layout across a frame.
#[derive(Debug, Clone, Copy)]
struct Grid {
    /// The first column of the first cell.
    x0: usize,
    /// Pixels across one cell.
    block: usize,
    blocks: usize,
    /// How far apart two cells may be and still match.
    tolerance: u16,
    /// How many cells of a row may differ with the row still matching.
    loose_cells: usize,
}

impl Grid {
    fn new(width: u32) -> Self {
        let width = width as usize;
        // Leave out the edges, where a window's scrollbar sits: more on the
        // right, where it usually is (34 px wide at 200% scale).
        let left = (width / 32).clamp(2, 48);
        let right = (width / 16).clamp(2, 48);
        let inner = width - left - right;
        let block = (inner / 16).clamp(4, 16);
        let blocks = inner / block;
        Self {
            x0: left + (inner - blocks * block) / 2,
            block,
            blocks,
            tolerance: (block as u32 * TOLERANCE_PER_PIXEL) as u16,
            loose_cells: (blocks / 6).min(6),
        }
    }

    /// Fill `out` with the frame's cells.
    fn measure(&self, frame: Frame<'_>, out: &mut Rows) {
        out.clear();
        let stride = frame.row_bytes();
        let span = self.block * 4;
        for y in 0..frame.height as usize {
            let start = y * stride + self.x0 * 4;
            let row = &frame.pixels[start..start + self.blocks * span];
            out.push_with(|cells| {
                for (cell, px) in cells.iter_mut().zip(row.chunks_exact(span)) {
                    *cell = weigh(px);
                }
            });
        }
    }

    /// Whether more than `allow` cells of two rows are further apart than
    /// the tolerance.
    fn differ(&self, a: Row<'_>, b: Row<'_>, allow: usize) -> bool {
        let tol = self.tolerance;
        // No two cells can be further apart than the rows' ranges allow.
        if a.hi.saturating_sub(b.lo).max(b.hi.saturating_sub(a.lo)) <= tol {
            return false;
        }
        // Or closer: every cell differs.
        if self.blocks > allow
            && (a.lo > b.hi.saturating_add(tol) || b.lo > a.hi.saturating_add(tol))
        {
            return true;
        }
        let mut n = 0;
        for (x, y) in a.cells.iter().zip(b.cells) {
            if x.abs_diff(*y) > tol {
                n += 1;
                if n > allow {
                    return true;
                }
            }
        }
        false
    }

    /// Whether two rows don't match, a few changed cells allowed.
    fn mismatch(&self, a: Row<'_>, b: Row<'_>) -> bool {
        self.differ(a, b, self.loose_cells)
    }

    /// How many cells of two rows are further apart than the tolerance.
    fn changed(&self, a: Row<'_>, b: Row<'_>) -> usize {
        let tol = self.tolerance;
        if a.hi.saturating_sub(b.lo).max(b.hi.saturating_sub(a.lo)) <= tol {
            return 0;
        }
        a.cells
            .iter()
            .zip(b.cells)
            .filter(|(x, y)| x.abs_diff(**y) > tol)
            .count()
    }

    /// The rows (after the first) that differ from the row above: text,
    /// edges, anything with height. Blank stretches have none.
    fn find_detail(&self, rows: &Rows, out: &mut Vec<u32>) {
        out.clear();
        for y in 1..rows.len() {
            if self.differ(rows.row(y), rows.row(y - 1), 0) {
                out.push(y as u32);
            }
        }
    }

    fn in_place(&self, old: &Rows, new: &Rows) -> InPlace {
        let h = old.len();
        let loose = Self::compare(h, |y| self.mismatch(old.row(y), new.row(y)));
        if !loose.unchanged {
            return loose;
        }
        // Lines that only look alike (numbered lines whose text repeats)
        // match with a few changed cells after a scroll by exactly their
        // repeat. Their numbers still differ beyond the tolerance, on rows
        // all down the view, where a caret or a spinner changes a band.
        Self::compare(h, |y| self.differ(old.row(y), new.row(y), 0))
    }

    /// Which of `h` rows changed, by `changed`, as `InPlace`.
    fn compare(h: usize, changed: impl Fn(usize) -> bool) -> InPlace {
        let changed: Vec<bool> = (0..h).map(changed).collect();
        let top = changed.iter().take_while(|c| !**c).count();
        if top == h {
            return InPlace {
                top,
                bottom: 0,
                unchanged: true,
            };
        }
        let bottom = changed.iter().rev().take_while(|c| !**c).count();
        let count = changed.iter().filter(|c| **c).count();
        // A few changed rows, or changes in one band too thin to have
        // scrolled: the view is where it was.
        let unchanged = count <= (h / 50).max(2) || h - top - bottom < 2 * MIN_OVERLAP;
        InPlace {
            top,
            bottom,
            unchanged,
        }
    }
}

/// `r + 2g + b` summed over the RGBA pixels of one cell (at most 16).
/// Two pixels at a time: in one `u64`, red, twice green, and blue land in
/// four 16-bit lanes that 16 pixels can't overflow (8 x 765 < 65536).
fn weigh(px: &[u8]) -> u16 {
    const RED_BLUE: u64 = 0x00FF_00FF_00FF_00FF;
    const GREEN_TWICE: u64 = 0x0000_01FE_0000_01FE;
    let (pairs, rest) = px.as_chunks::<8>();
    let mut lanes = 0u64;
    for pair in pairs {
        let w = u64::from_le_bytes(*pair);
        lanes += (w & RED_BLUE) + ((w >> 7) & GREEN_TWICE);
    }
    let mut sum =
        (lanes & 0xFFFF) + ((lanes >> 16) & 0xFFFF) + ((lanes >> 32) & 0xFFFF) + (lanes >> 48);
    if let &[r, g, b, _] = rest {
        sum += r as u64 + 2 * g as u64 + b as u64;
    }
    sum as u16
}

/// Cells of a run of rows, with each row's smallest and largest cell.
#[derive(Debug, Clone)]
struct Rows {
    blocks: usize,
    cells: Vec<u16>,
    lo: Vec<u16>,
    hi: Vec<u16>,
}

#[derive(Clone, Copy)]
struct Row<'a> {
    cells: &'a [u16],
    lo: u16,
    hi: u16,
}

impl Default for Rows {
    fn default() -> Self {
        Self::new(0)
    }
}

impl Rows {
    fn new(blocks: usize) -> Self {
        Self {
            blocks,
            cells: Vec::new(),
            lo: Vec::new(),
            hi: Vec::new(),
        }
    }

    fn len(&self) -> usize {
        self.lo.len()
    }

    fn row(&self, y: usize) -> Row<'_> {
        Row {
            cells: &self.cells[y * self.blocks..(y + 1) * self.blocks],
            lo: self.lo[y],
            hi: self.hi[y],
        }
    }

    fn clear(&mut self) {
        self.cells.clear();
        self.lo.clear();
        self.hi.clear();
    }

    fn truncate(&mut self, rows: usize) {
        self.cells.truncate(rows * self.blocks);
        self.lo.truncate(rows);
        self.hi.truncate(rows);
    }

    /// Add a row whose cells `fill` writes.
    fn push_with(&mut self, fill: impl FnOnce(&mut [u16])) {
        let start = self.cells.len();
        self.cells.resize(start + self.blocks, 0);
        let cells = &mut self.cells[start..];
        fill(cells);
        self.lo.push(cells.iter().copied().min().unwrap_or(0));
        self.hi.push(cells.iter().copied().max().unwrap_or(0));
    }

    /// Add rows `from..to` of `other`.
    fn extend_from(&mut self, other: &Rows, from: usize, to: usize) {
        self.cells
            .extend_from_slice(&other.cells[from * self.blocks..to * self.blocks]);
        self.lo.extend_from_slice(&other.lo[from..to]);
        self.hi.extend_from_slice(&other.hi[from..to]);
    }
}

#[cfg(test)]
mod tests {
    use super::weigh;

    /// The two-pixels-a-word sum is the plain one, alpha ignored, for every
    /// cell width a grid uses.
    #[test]
    fn weigh_is_r_plus_2g_plus_b() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as u8
        };
        for block in 4..=16 {
            for _ in 0..200 {
                let px: Vec<u8> = (0..block * 4).map(|_| next()).collect();
                let plain: u32 = px
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| p[0] as u32 + 2 * p[1] as u32 + p[2] as u32)
                    .sum();
                assert_eq!(weigh(&px) as u32, plain, "{block} px");
            }
            let white = vec![255u8; block * 4];
            assert_eq!(weigh(&white) as usize, block * 1020);
        }
    }
}
