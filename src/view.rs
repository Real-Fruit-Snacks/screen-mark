//! Where the image is in the overlay window.
//!
//! The capture overlay shows the screen as it is, so its view is the
//! identity. The editor (marking up an image that is already there) keeps
//! the image at its own size and shows it through a view: `zoom` window
//! pixels to an image pixel, with the image's top left corner at (`x`, `y`)
//! in the window. What the overlay keeps (the selection, the annotations,
//! the text being typed) is in image pixels; the pointer, the toolbar and
//! the frame are in window pixels, and this is where the two meet.
//!
//! Which window pixel shows which image pixel is decided by `col` and
//! `image_col` (and their rows) alone, so the background, the selection
//! and a Spotlight's lit area always agree on the edge between two pixels.
//! A Redact box or a Pixelate cell covers those pixels too and, zoomed
//! out, any that average in a pixel under it (`covering`).

use crate::geometry::Point;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// Window pixels to one image pixel.
    pub zoom: f32,
    /// Where the image's top left corner is in the window.
    pub x: f32,
    pub y: f32,
}

impl Default for View {
    fn default() -> Self {
        View::IDENTITY
    }
}

/// What Ctrl+wheel steps through. A zoom between two of them (the one that
/// fits the image to the screen, say) steps to the next one along.
pub const ZOOM_LEVELS: [f32; 15] = [
    1.0 / 16.0,
    0.125,
    0.25,
    1.0 / 3.0,
    0.5,
    2.0 / 3.0,
    1.0,
    1.5,
    2.0,
    3.0,
    4.0,
    6.0,
    8.0,
    12.0,
    16.0,
];

/// How far past the window's edge the image can be moved, in window
/// pixels, so the toolbar never has to cover its last row or column.
pub const PAN_MARGIN: f32 = 48.0;

/// Window column (or row) `edge(i)` is the first that shows image pixel `i`
/// or one after it: the one whose centre is at or past where `i` starts.
fn edge(i: i64, zoom: f32, offset: f32) -> i64 {
    (i as f64 * zoom as f64 + offset as f64 - 0.5).ceil() as i64
}

/// The image pixel window pixel `w` shows: the last `i` with
/// `edge(i) <= w`. Worked out from `edge` itself, so the two never
/// disagree by a rounding.
fn owner(w: i64, zoom: f32, offset: f32) -> i64 {
    let mut i = ((w as f64 + 0.5 - offset as f64) / zoom as f64).floor() as i64;
    while edge(i + 1, zoom, offset) <= w {
        i += 1;
    }
    while edge(i, zoom, offset) > w {
        i -= 1;
    }
    i
}

impl View {
    pub const IDENTITY: View = View {
        zoom: 1.0,
        x: 0.0,
        y: 0.0,
    };

    pub fn is_identity(self) -> bool {
        self == View::IDENTITY
    }

    /// `self`, or the identity if it can't map anything (a zoom of zero,
    /// infinity or NaN).
    fn sane(self) -> View {
        let ok =
            self.zoom.is_finite() && self.zoom > 0.0 && self.x.is_finite() && self.y.is_finite();
        if ok {
            self
        } else {
            View::IDENTITY
        }
    }

    /// Where image position `p` is in the window.
    pub fn to_window(self, p: Point) -> Point {
        let v = self.sane();
        Point::new(p.x * v.zoom + v.x, p.y * v.zoom + v.y)
    }

    /// The image position under window position `p`.
    pub fn to_image(self, p: Point) -> Point {
        let v = self.sane();
        Point::new((p.x - v.x) / v.zoom, (p.y - v.y) / v.zoom)
    }

    /// An image rectangle (x, y, w, h) in the window.
    pub fn rect_to_window(self, (x, y, w, h): (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
        let v = self.sane();
        (x * v.zoom + v.x, y * v.zoom + v.y, w * v.zoom, h * v.zoom)
    }

    /// The transform that draws image positions where they are in the
    /// window.
    pub fn transform(self) -> tiny_skia::Transform {
        let v = self.sane();
        tiny_skia::Transform::from_row(v.zoom, 0.0, 0.0, v.zoom, v.x, v.y)
    }

    /// The first window column that shows image column `i` or one right
    /// of it.
    pub fn col(self, i: i64) -> i64 {
        let v = self.sane();
        edge(i, v.zoom, v.x)
    }

    /// The first window row that shows image row `i` or one below it.
    pub fn row(self, i: i64) -> i64 {
        let v = self.sane();
        edge(i, v.zoom, v.y)
    }

    /// The image column window column `w` shows (possibly off the image).
    pub fn image_col(self, w: i64) -> i64 {
        let v = self.sane();
        owner(w, v.zoom, v.x)
    }

    /// The image row window row `w` shows (possibly off the image).
    pub fn image_row(self, w: i64) -> i64 {
        let v = self.sane();
        owner(w, v.zoom, v.y)
    }

    /// The window pixels that show image pixels `x0..x1` by `y0..y1`, as
    /// (x0, y0, x1, y1) with the far edges exclusive.
    pub fn window_area(self, x0: i64, y0: i64, x1: i64, y1: i64) -> (i64, i64, i64, i64) {
        (self.col(x0), self.row(y0), self.col(x1), self.row(y1))
    }

    /// The window pixels that show anything of image pixels `x0..x1` by
    /// `y0..y1`. Zoomed in or at 1:1 that is `window_area`. Zoomed out, a
    /// window pixel averages the image pixels after the one the pixel
    /// before it shows, up to its own (see the renderer), so the one past
    /// each far edge can take in the last column or row too; it is
    /// included, and a box narrower than a window pixel still covers one.
    pub fn covering(self, x0: i64, y0: i64, x1: i64, y1: i64) -> (i64, i64, i64, i64) {
        if self.sane().zoom >= 1.0 || x1 <= x0 || y1 <= y0 {
            return self.window_area(x0, y0, x1, y1);
        }
        (
            self.col(x0),
            self.row(y0),
            self.col(x1 - 1) + 1,
            self.row(y1 - 1) + 1,
        )
    }

    /// The whole of an image `image` big in a `window` big window, as large
    /// as it fits but never larger than its own size, in the middle.
    pub fn fit(image: (u32, u32), window: (u32, u32)) -> View {
        let (iw, ih) = (image.0.max(1) as f32, image.1.max(1) as f32);
        let (ww, wh) = (window.0.max(1) as f32, window.1.max(1) as f32);
        let zoom = (ww / iw).min(wh / ih).min(1.0);
        View {
            zoom,
            x: ((ww - iw * zoom) / 2.0).round(),
            y: ((wh - ih * zoom) / 2.0).round(),
        }
    }

    /// The image at `zoom`, with the image point under window position
    /// `anchor` staying where it is.
    pub fn zoomed(self, zoom: f32, anchor: Point, image: (u32, u32), window: (u32, u32)) -> View {
        let v = self.sane();
        let zoom = zoom.clamp(
            self.min_zoom(image, window),
            ZOOM_LEVELS[ZOOM_LEVELS.len() - 1],
        );
        let at = v.to_image(anchor);
        View {
            zoom,
            x: (anchor.x - at.x * zoom).round(),
            y: (anchor.y - at.y * zoom).round(),
        }
        .clamped(image, window)
    }

    /// `steps` zoom levels in (positive) or out, about `anchor`.
    pub fn stepped(self, steps: i32, anchor: Point, image: (u32, u32), window: (u32, u32)) -> View {
        let mut zoom = self.sane().zoom;
        for _ in 0..steps.unsigned_abs() {
            let next = if steps > 0 {
                ZOOM_LEVELS.iter().copied().find(|z| *z > zoom * 1.001)
            } else {
                ZOOM_LEVELS
                    .iter()
                    .rev()
                    .copied()
                    .find(|z| *z < zoom * 0.999)
            };
            zoom = match next {
                Some(z) => z,
                // Past the smallest level: the image fitting the window,
                // when that is smaller still.
                None => self.min_zoom(image, window).min(zoom),
            };
        }
        self.zoomed(zoom, anchor, image, window)
    }

    /// The smallest zoom: the smallest level, or the one that fits the
    /// image to the window when that is smaller.
    fn min_zoom(self, image: (u32, u32), window: (u32, u32)) -> f32 {
        View::fit(image, window).zoom.min(ZOOM_LEVELS[0])
    }

    /// The image moved by (`dx`, `dy`) window pixels.
    pub fn panned(self, dx: f32, dy: f32, image: (u32, u32), window: (u32, u32)) -> View {
        let v = self.sane();
        View {
            x: v.x + dx,
            y: v.y + dy,
            ..v
        }
        .clamped(image, window)
    }

    /// `self`, moved as little as it takes to keep the image in the
    /// window: one smaller than the window stays inside it, one larger
    /// covers it, each with `PAN_MARGIN` to spare.
    pub fn clamped(self, image: (u32, u32), window: (u32, u32)) -> View {
        let v = self.sane();
        let keep = |at: f32, shown: f32, room: f32| {
            let lo = (room - shown).min(0.0) - PAN_MARGIN;
            let hi = (room - shown).max(0.0) + PAN_MARGIN;
            at.clamp(lo, hi)
        };
        View {
            zoom: v.zoom,
            x: keep(v.x, image.0 as f32 * v.zoom, window.0 as f32),
            y: keep(v.y, image.1 as f32 * v.zoom, window.1 as f32),
        }
    }

    /// The zoom as a whole percentage, as the overlay says it.
    pub fn percent(self) -> u32 {
        (self.sane().zoom * 100.0).round() as u32
    }
}
