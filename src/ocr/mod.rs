//! OCR: the words in an image, and where each one is.
//!
//! On Windows the engine built into Windows 10 and later
//! (`Windows.Media.Ocr`) is called in-process, so the pixels never leave
//! Screen Mark. Earlier versions wrote the image to a temp file and ran a
//! PowerShell script on it with `-ExecutionPolicy Bypass`: a quarter of a
//! second just to start PowerShell, a copy of the capture on disk, and
//! nothing at all on a machine where PowerShell is locked down.
//!
//! On Linux a system Tesseract reads it (`tesseract.rs`). The image is piped
//! to it, so no copy lands on disk, but it is read by another program.
//!
//! Both engines have a largest image they take. A bigger one is read in
//! overlapping tiles and the words are put back together (`tiles.rs`).
//!
//! Recognised text never goes to the log: `Word` and `Line` print their
//! length, not their text, when formatted with `{:?}`.

pub mod tesseract;
pub mod tiles;

use std::fmt;

/// A rectangle in image pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Bounds {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn area(&self) -> f32 {
        self.width.max(0.0) * self.height.max(0.0)
    }

    /// The smallest rectangle holding both.
    pub fn union(&self, other: &Bounds) -> Bounds {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Bounds::new(
            x,
            y,
            self.right().max(other.right()) - x,
            self.bottom().max(other.bottom()) - y,
        )
    }

    /// How much of the two lies in both.
    pub fn overlap_area(&self, other: &Bounds) -> f32 {
        let w = self.right().min(other.right()) - self.x.max(other.x);
        let h = self.bottom().min(other.bottom()) - self.y.max(other.y);
        if w <= 0.0 || h <= 0.0 {
            0.0
        } else {
            w * h
        }
    }

    /// The same rectangle `dx` right and `dy` down.
    pub fn moved(&self, dx: f32, dy: f32) -> Bounds {
        Bounds::new(self.x + dx, self.y + dy, self.width, self.height)
    }

    /// The rectangle in an image `sx` times as wide and `sy` times as tall.
    pub fn scaled(&self, sx: f32, sy: f32) -> Bounds {
        Bounds::new(self.x * sx, self.y * sy, self.width * sx, self.height * sy)
    }
}

/// One recognised word and where it is.
#[derive(Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub bounds: Bounds,
}

impl Word {
    pub fn new(text: impl Into<String>, bounds: Bounds) -> Self {
        Self {
            text: text.into(),
            bounds,
        }
    }
}

impl fmt::Debug for Word {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Word")
            .field("chars", &self.text.chars().count())
            .field("bounds", &self.bounds)
            .finish()
    }
}

/// A line of words in reading order, and its text as the engine gave it
/// (some languages put no spaces between words).
#[derive(Clone, PartialEq, Default)]
pub struct Line {
    pub text: String,
    pub words: Vec<Word>,
}

impl Line {
    /// A line whose text is its words with a space between each.
    pub fn from_words(words: Vec<Word>) -> Self {
        let text = join(&words, " ");
        Self { text, words }
    }

    /// The space around every word, `None` for a line with no words.
    pub fn bounds(&self) -> Option<Bounds> {
        let mut words = self.words.iter().map(|w| w.bounds);
        let first = words.next()?;
        Some(words.fold(first, |all, b| all.union(&b)))
    }
}

impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Line")
            .field("chars", &self.text.chars().count())
            .field("words", &self.words)
            .finish()
    }
}

/// `words`' text with `between` between each.
pub(crate) fn join(words: &[Word], between: &str) -> String {
    let mut text = String::new();
    for (i, word) in words.iter().enumerate() {
        if i > 0 {
            text.push_str(between);
        }
        text.push_str(&word.text);
    }
    text
}

/// Everything read from one image, line by line, in reading order.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Page {
    pub lines: Vec<Line>,
}

impl Page {
    /// The text, a line at a time, as the OCR action copies it.
    pub fn text(&self) -> String {
        let lines: Vec<&str> = self.lines.iter().map(|l| l.text.as_str()).collect();
        lines.join("\n")
    }

    pub fn word_count(&self) -> usize {
        self.lines.iter().map(|l| l.words.len()).sum()
    }
}

/// Why an image couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OcrError {
    /// There is no engine to read with (none installed, or no language for
    /// it). The message says what to install. It holds until the user
    /// installs something, so once is enough to say it.
    NoEngine(String),
    /// The engine is there but couldn't read this image.
    Failed(String),
}

impl OcrError {
    pub fn message(&self) -> &str {
        match self {
            OcrError::NoEngine(m) | OcrError::Failed(m) => m,
        }
    }
}

impl fmt::Display for OcrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for OcrError {}

/// Read the words in an image, with their places in it. `pixels` is
/// straight RGBA8, `width` x `height`. An image with no text is an empty
/// page, not an error.
pub fn recognize(pixels: &[u8], width: u32, height: u32) -> Result<Page, OcrError> {
    check_size(pixels, width, height)?;
    let started = std::time::Instant::now();
    let page = engine_recognize(pixels, width, height)?;
    tracing::debug!(
        "OCR read {width} x {height} in {} ms: {} lines, {} words",
        started.elapsed().as_millis(),
        page.lines.len(),
        page.word_count()
    );
    Ok(page)
}

#[cfg(target_os = "windows")]
fn engine_recognize(pixels: &[u8], width: u32, height: u32) -> Result<Page, OcrError> {
    win::recognize(pixels, width, height)
}

#[cfg(not(target_os = "windows"))]
fn engine_recognize(pixels: &[u8], width: u32, height: u32) -> Result<Page, OcrError> {
    tesseract::recognize(pixels, width, height)
}

/// Read the text in an image. `pixels` is straight RGBA8, `width` x
/// `height`. Lines of text come back separated by `\n`.
pub fn extract_text(pixels: &[u8], width: u32, height: u32) -> Result<String, String> {
    let text = recognize(pixels, width, height)
        .map_err(|e| e.to_string())?
        .text();
    if text.trim().is_empty() {
        Err("No text found in the selected region".to_string())
    } else {
        Ok(text)
    }
}

/// An error unless `pixels` holds a `width` x `height` RGBA image.
pub(crate) fn check_size(pixels: &[u8], width: u32, height: u32) -> Result<(), OcrError> {
    let expected = width as usize * height as usize * 4;
    if width == 0 || height == 0 || pixels.len() < expected {
        Err(OcrError::Failed("Invalid image data".to_string()))
    } else {
        Ok(())
    }
}

/// `pixels` as BGRA (what the engine takes), scaled down if either side is
/// longer than `max_side`. Returns the bytes and the size they describe.
/// `None` if the buffer is too short for the size.
pub fn to_bgra_within(
    pixels: &[u8],
    width: u32,
    height: u32,
    max_side: u32,
) -> Option<(Vec<u8>, u32, u32)> {
    let expected = width as usize * height as usize * 4;
    if width == 0 || height == 0 || pixels.len() < expected {
        return None;
    }
    let max_side = max_side.max(1);
    let (mut out, w, h) = if width > max_side || height > max_side {
        let scale = max_side as f64 / width.max(height) as f64;
        let w = ((width as f64 * scale) as u32).clamp(1, max_side);
        let h = ((height as f64 * scale) as u32).clamp(1, max_side);
        let image = image::RgbaImage::from_raw(width, height, pixels[..expected].to_vec())?;
        let small = image::imageops::resize(&image, w, h, image::imageops::FilterType::Triangle);
        (small.into_raw(), w, h)
    } else {
        (pixels[..expected].to_vec(), width, height)
    };
    for px in out.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Some((out, w, h))
}

/// Read an RGBA image with `read`, which takes BGRA no longer than
/// `max_side` a side. An image bigger than that is scaled down first
/// (`to_bgra_within`), and the words' places are scaled back up, so they
/// come back in `pixels`' own coordinates either way.
pub fn read_within(
    pixels: &[u8],
    width: u32,
    height: u32,
    max_side: u32,
    read: impl FnOnce(&[u8], u32, u32) -> Result<Vec<Line>, OcrError>,
) -> Result<Vec<Line>, OcrError> {
    let (bgra, w, h) = to_bgra_within(pixels, width, height, max_side)
        .ok_or_else(|| OcrError::Failed("Invalid image data".to_string()))?;
    let mut lines = read(&bgra, w, h)?;
    if (w, h) != (width, height) {
        let (sx, sy) = (width as f32 / w as f32, height as f32 / h as f32);
        for word in lines.iter_mut().flat_map(|l| l.words.iter_mut()) {
            word.bounds = word.bounds.scaled(sx, sy);
        }
    }
    Ok(lines)
}

#[cfg(target_os = "windows")]
mod win {
    use super::{Bounds, Line, OcrError, Page, Word};
    use windows::core::HRESULT;
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;

    /// A null object from a WinRT call that "tries" to make one.
    const E_POINTER: HRESULT = HRESULT(0x80004003_u32 as i32);

    pub fn recognize(pixels: &[u8], width: u32, height: u32) -> Result<Page, OcrError> {
        let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|e| {
            if e.code().is_ok() || e.code() == E_POINTER {
                OcrError::NoEngine(
                    "Windows has no text recognition for your languages. Add one under \
                     Settings > Time & language > Language & region (a language with \
                     \"Optical character recognition\")."
                        .to_string(),
                )
            } else {
                OcrError::Failed(format!("Couldn't start Windows OCR: {}", e.message()))
            }
        })?;

        // The engine refuses images over a few thousand pixels a side; a
        // capture across several monitors is read in tiles.
        let max_side = OcrEngine::MaxImageDimension().unwrap_or(4096);
        let tile = super::tiles::tile_side(max_side);
        super::tiles::read_tiled(
            pixels,
            width,
            height,
            tile,
            super::tiles::overlap_for(tile),
            &mut |rgba, w, h| {
                super::read_within(rgba, w, h, max_side, |bgra, w, h| {
                    read_bgra(&engine, bgra, w, h)
                })
            },
        )
    }

    fn read_bgra(engine: &OcrEngine, bgra: &[u8], w: u32, h: u32) -> Result<Vec<Line>, OcrError> {
        let read = || -> windows::core::Result<Vec<Line>> {
            let writer = DataWriter::new()?;
            writer.WriteBytes(bgra)?;
            let buffer = writer.DetachBuffer()?;
            let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
                &buffer,
                BitmapPixelFormat::Bgra8,
                w as i32,
                h as i32,
            )?;
            // This is a worker thread, so waiting here blocks nothing.
            let result = engine.RecognizeAsync(&bitmap)?.join()?;
            let mut lines = Vec::new();
            for line in result.Lines()? {
                let mut words = Vec::new();
                for word in line.Words()? {
                    // In the image's pixels; text Windows found at an angle
                    // would be in the straightened image's, but screen text
                    // is level.
                    let r = word.BoundingRect()?;
                    words.push(Word::new(
                        word.Text()?.to_string(),
                        Bounds::new(r.X, r.Y, r.Width, r.Height),
                    ));
                }
                lines.push(Line {
                    text: line.Text()?.to_string(),
                    words,
                });
            }
            Ok(lines)
        };
        read().map_err(|e| OcrError::Failed(format!("OCR failed: {}", e.message())))
    }
}
