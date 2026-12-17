//! How big an image Screen Mark makes, opens and keeps: one budget for the
//! whole app, checked wherever an image is opened (a file, the clipboard,
//! History) and before one is written in a format that can't hold it.
//!
//! * A side: at most 65,535 pixels, the most a JPEG holds.
//! * An area: at most 134,217,728 pixels (2^27, 16,384 x 8,192, or
//!   2,048 x 65,535 and a little to spare).
//! * Memory: reading or keeping one image never takes a buffer over
//!   512 MiB. That is one RGBA copy at the largest area, and the `image`
//!   crate's own default limit for decoding, so a file that passes the
//!   check also decodes. A 16-bit image takes twice the memory per pixel,
//!   so it can only be half as big.
//!
//! 512 MiB also keeps every byte offset into an RGBA buffer far below
//! 4 GiB: `export::crop_and_flatten` does that arithmetic in `u32`.
//!
//! Consumers with smaller limits handle them where they use the image:
//! WebP holds 16,383 pixels a side (`format_holds`), and OCR reads a
//! bigger image than its engine takes in tiles (`ocr::tiles`): Tesseract
//! reads 32,767 pixels a side (`ocr::tesseract::MAX_SIDE`), Windows OCR
//! its `MaxImageDimension`.
//!
//! A screen grab is not checked: it is as big as the monitors, and a
//! desktop past the budget would take five 8K monitors.

use std::io::{BufRead, Seek};
use std::path::Path;

use image::ImageFormat;

/// The longest side, in pixels.
pub const MAX_SIDE: u32 = 65_535;
/// The most pixels in one image.
pub const MAX_AREA: u64 = 1 << 27;
/// The largest buffer reading or keeping one image takes, in bytes.
pub const MAX_BYTES: u64 = 512 * 1024 * 1024;

/// The longest side a JPEG holds: its header stores each side in 16 bits.
pub const JPEG_MAX_SIDE: u32 = 65_535;
/// The longest side a WebP holds. With the `image` crate in use (0.25.10),
/// 16,384 saves without an error but the file doesn't decode.
pub const WEBP_MAX_SIDE: u32 = 16_383;
/// The longest side a PNG holds (a signed 32-bit number in its header).
pub const PNG_MAX_SIDE: u32 = i32::MAX as u32;
/// The largest BMP file, in bytes: its header stores the size in 32 bits.
pub const BMP_MAX_FILE: u64 = u32::MAX as u64;
/// What a 32-bit BMP spends before its pixels: the file header and the
/// version 4 info header the `image` crate writes for RGBA.
const BMP_HEADERS: u64 = 14 + 108;

// The budget's RGBA copy fits in its memory, and stays far from 4 GiB.
const _: () = assert!(MAX_AREA * 4 <= MAX_BYTES);
const _: () = assert!(MAX_BYTES <= u32::MAX as u64 / 4);
// Tesseract reads less than the budget's longest side, so OCR reads a
// bigger image in tiles.
const _: () = assert!(crate::ocr::tesseract::MAX_SIDE < MAX_SIDE);

/// The tallest image the budget allows at `width`: the longest side, or
/// fewer rows when the area runs out first. 0 for a width past the budget.
/// Scrolling capture stops a page there (`stitch::Stitcher::new`).
pub fn max_height(width: u32) -> u32 {
    if width == 0 || width > MAX_SIDE {
        return 0;
    }
    (MAX_AREA / width as u64).min(MAX_SIDE as u64) as u32
}

/// Whether a `width` x `height` image is within the budget. The error
/// says why not, starting with the size: "70000 × 20: Screen Mark handles
/// up to 65,535 pixels a side".
pub fn check(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err(format!("{width} \u{00d7} {height}: the image is empty"));
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(format!(
            "{width} \u{00d7} {height}: Screen Mark handles up to {} pixels a side",
            thousands(MAX_SIDE as u64)
        ));
    }
    if width as u64 * height as u64 > MAX_AREA {
        return Err(format!(
            "{width} \u{00d7} {height}: Screen Mark handles up to {} million pixels",
            MAX_AREA / 1_000_000
        ));
    }
    Ok(())
}

/// The limits Screen Mark decodes with: the budget's memory. The sides
/// and area are checked from the header first (`check`), so a refusal
/// names the size.
pub fn decode_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_BYTES);
    limits
}

/// Why an image couldn't be read.
#[derive(Debug)]
pub enum ReadError {
    /// The file couldn't be opened or read.
    Io(std::io::Error),
    /// Not an image in a format Screen Mark reads.
    Format,
    /// Over the budget; says how, starting with the size.
    TooBig(String),
    /// Damaged, or uses something the decoder doesn't support.
    Decode(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Io(e) => write!(f, "{e}"),
            ReadError::Format => write!(f, "it isn't an image Screen Mark can open"),
            ReadError::TooBig(why) => write!(f, "it is too big ({why})"),
            ReadError::Decode(e) => write!(f, "{e}"),
        }
    }
}

/// Read the image file at `path` as RGBA8, within the budget. Its size is
/// read from the header and checked before anything is decoded.
pub fn open(path: &Path) -> Result<image::RgbaImage, ReadError> {
    let reader = image::ImageReader::open(path).map_err(ReadError::Io)?;
    decode(reader)
}

/// Read an image held in memory (a PNG in a markup file) as RGBA8,
/// within the budget.
pub fn decode_bytes(bytes: &[u8]) -> Result<image::RgbaImage, ReadError> {
    decode(image::ImageReader::new(std::io::Cursor::new(bytes)))
}

fn decode<R: BufRead + Seek>(reader: image::ImageReader<R>) -> Result<image::RgbaImage, ReadError> {
    use image::ImageDecoder;
    let mut reader = reader.with_guessed_format().map_err(ReadError::Io)?;
    if reader.format().is_none() {
        return Err(ReadError::Format);
    }
    reader.limits(decode_limits());
    let decoder = reader.into_decoder().map_err(read_error)?;
    let (width, height) = decoder.dimensions();
    check(width, height).map_err(ReadError::TooBig)?;
    if decoder.total_bytes() > MAX_BYTES {
        return Err(ReadError::TooBig(format!(
            "{width} \u{00d7} {height}: reading it takes more than {} MB",
            MAX_BYTES / 1024 / 1024
        )));
    }
    let image = image::DynamicImage::from_decoder(decoder).map_err(read_error)?;
    Ok(image.into_rgba8())
}

fn read_error(e: image::ImageError) -> ReadError {
    match e {
        image::ImageError::IoError(e) => ReadError::Io(e),
        image::ImageError::Limits(_) => ReadError::TooBig(format!(
            "reading it takes more than {} MB",
            MAX_BYTES / 1024 / 1024
        )),
        image::ImageError::Unsupported(_) => ReadError::Format,
        e => ReadError::Decode(e.to_string()),
    }
}

/// What a format is called in a message.
pub fn format_name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "PNG",
        ImageFormat::Jpeg => "JPEG",
        ImageFormat::WebP => "WebP",
        ImageFormat::Bmp => "BMP",
        _ => "that format",
    }
}

/// Whether a `width` x `height` image fits in `format`, as Screen Mark
/// writes it (RGBA, or RGB for JPEG). The error offers PNG instead.
pub fn format_holds(format: ImageFormat, width: u32, height: u32) -> Result<(), String> {
    let name = format_name(format);
    let side = match format {
        ImageFormat::Png => PNG_MAX_SIDE,
        ImageFormat::Jpeg => JPEG_MAX_SIDE,
        ImageFormat::WebP => WEBP_MAX_SIDE,
        ImageFormat::Bmp => i32::MAX as u32,
        _ => return Err(format!("Screen Mark doesn't write {name}")),
    };
    let instead = if format == ImageFormat::Png {
        ""
    } else {
        " Save it as PNG instead."
    };
    if width > side || height > side {
        return Err(format!(
            "{name} holds at most {} pixels a side, and this image is {width} \u{00d7} {height}.{instead}",
            thousands(side as u64)
        ));
    }
    if format == ImageFormat::Bmp && BMP_HEADERS + width as u64 * 4 * height as u64 > BMP_MAX_FILE {
        return Err(format!(
            "A BMP file holds at most 4 GB, and this image is {width} \u{00d7} {height}.{instead}"
        ));
    }
    Ok(())
}

/// `65535` as "65,535".
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
