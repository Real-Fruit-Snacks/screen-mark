//! Marking up an image that is already there (a file, the clipboard, a
//! capture in History) instead of a new capture.
//!
//! The overlay opens on the image itself, at its own size, with all of it
//! selected (see `OverlayState::canvas`), and shows it through a view that
//! fits it to the screen (see `view`): Ctrl+wheel zooms, Space+drag or the
//! middle button moves it about, and copy, save, pin and the rest get the
//! image at its own size. Everything else is the capture overlay as it is:
//! the same tools, keys and toolbar, and cropping is shrinking the
//! selection.

use std::path::Path;

use crate::history::Editable;
use crate::overlay::selection::Selection;
use crate::state::OverlayState;
use crate::tools::Annotation;
use crate::view::View;

/// An image laid out for the overlay.
#[derive(Debug, Clone)]
pub struct Layout {
    /// The image at its own size, straight RGBA8, `width` x `height`, with
    /// the backdrop colour showing through anything transparent.
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The whole image: what is selected when it opens.
    pub canvas: Selection,
    /// The image's annotations, as they are.
    pub annotations: Vec<Annotation>,
    /// The UI elements recorded with it, for a History capture that kept
    /// them (see `anchors`).
    pub anchors: Option<crate::anchors::Snapshot>,
    /// How it is first shown on a `screen_w` x `screen_h` screen: in the
    /// middle, zoomed out to fit when it is bigger.
    pub view: View,
}

/// Lay `image` out for a `screen_w` x `screen_h` overlay with a backdrop of
/// colour `rgb`. The image keeps its size; one bigger than the screen is
/// shown zoomed out, and copied and saved at its own size all the same.
pub fn lay_out(image: Editable, screen_w: u32, screen_h: u32, rgb: (u8, u8, u8)) -> Layout {
    let (width, height) = (image.width, image.height);
    let mut pixels = image.pixels;
    pixels.resize(width as usize * height as usize * 4, 0);
    // Transparent parts of the image show the backdrop through them, as
    // they would on screen, and as they are copied and saved: the overlay
    // draws opaque pixels only.
    for px in pixels.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a == 255 {
            continue;
        }
        for (c, under) in px[..3].iter_mut().zip([rgb.0, rgb.1, rgb.2]) {
            *c = ((*c as u32 * a + under as u32 * (255 - a)) / 255) as u8;
        }
        px[3] = 255;
    }
    Layout {
        pixels,
        width,
        height,
        canvas: Selection {
            x: 0.0,
            y: 0.0,
            width: width as f32,
            height: height as f32,
        },
        annotations: image.annotations,
        anchors: image.anchors,
        view: View::fit((width, height), (screen_w.max(1), screen_h.max(1))),
    }
}

/// The overlay for marking up `image` in a `screen_w` x `screen_h` window:
/// the image at its own size, all of it selected, shown to fit. The caller
/// places the window (`screenshot.x_offset` and `y_offset`).
pub fn open(
    image: Editable,
    screen_w: u32,
    screen_h: u32,
    rgb: (u8, u8, u8),
    config: &crate::config::Config,
) -> OverlayState {
    let layout = lay_out(image, screen_w, screen_h, rgb);
    let shot = crate::capture::CapturedScreen {
        pixels: layout.pixels,
        width: layout.width,
        height: layout.height,
        x_offset: 0,
        y_offset: 0,
        scale_factor: 1.0,
    };
    let mut overlay = OverlayState::new(shot, config);
    overlay.window = (screen_w.max(1), screen_h.max(1));
    overlay.view = layout.view;
    overlay.backdrop = rgb;
    overlay.canvas = Some(layout.canvas);
    overlay.selection = Some(layout.canvas);
    overlay.annotations = layout.annotations;
    overlay.anchoring = layout.anchors.map(crate::anchors::Anchoring::Stored);
    overlay.sync_step_counter();
    overlay.finish_on_release = false;
    // Scrolling capture grabs the screen, so it has no place here.
    overlay.visible_buttons.retain(|i| {
        crate::overlay::toolbar::BUTTONS.get(*i).map(|b| b.action)
            != Some(crate::overlay::toolbar::ButtonAction::Scroll)
    });
    overlay
}

/// Read an image file to mark up: PNG, JPEG, WebP or BMP, within the size
/// budget (`budget`), which is checked before the image is decoded.
pub fn open_file(path: &Path) -> Result<Editable, String> {
    use crate::budget::ReadError;
    let image = crate::budget::open(path).map_err(|e| match e {
        ReadError::Io(e) => format!("Couldn't open {}: {}", path.display(), short(&e)),
        ReadError::Format => format!(
            "{} isn't an image Screen Mark can open ({})",
            path.display(),
            crate::export::SAVE_FORMATS
        ),
        ReadError::TooBig(why) => format!("{} is too big to mark up ({why})", path.display()),
        ReadError::Decode(e) => format!("Couldn't read {}: {e}", path.display()),
    })?;
    let (width, height) = image.dimensions();
    Ok(Editable {
        pixels: image.into_raw(),
        width,
        height,
        anchors: None,
        annotations: Vec::new(),
    })
}

/// The image on the clipboard, to mark up.
pub fn from_clipboard() -> Result<Editable, String> {
    let mut clipboard =
        arboard::Clipboard::new().map_err(|e| format!("Couldn't open the clipboard: {e}"))?;
    let image = clipboard.get_image().map_err(|e| match e {
        arboard::Error::ContentNotAvailable => "There's no image on the clipboard".to_string(),
        e => format!("Couldn't read the clipboard: {e}"),
    })?;
    let (width, height) = (image.width as u32, image.height as u32);
    if width == 0 || height == 0 {
        return Err("The image on the clipboard is empty".into());
    }
    crate::budget::check(width, height)
        .map_err(|why| format!("The image on the clipboard is too big to mark up ({why})"))?;
    Ok(Editable {
        pixels: image.bytes.into_owned(),
        width,
        height,
        anchors: None,
        annotations: Vec::new(),
    })
}

/// What the save dialog suggests for a marked-up copy of `path`:
/// `photo.png` becomes `photo (marked up)`.
pub fn suggested_name(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_string_lossy();
    Some(format!("{stem} (marked up)"))
}

fn short(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "no such file".into(),
        std::io::ErrorKind::PermissionDenied => "permission denied".into(),
        _ => e.to_string(),
    }
}
