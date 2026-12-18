//! Drawing the capture overlay.
//!
//! A frame is the background (the capture, dimmed outside the selection
//! and around any spotlights) with everything else drawn over it:
//! crosshair, selection border, annotations, toolbar, magnifier. On a 4K
//! desktop the capture alone is 33 MB, and the pointer
//! moving is a new frame, so a frame is not drawn from scratch. `Frame`
//! remembers which areas the last one drew on; the next one puts the
//! background back in just those areas (and where the selection changed),
//! draws again, and reports the areas that differ, which is all the window
//! then has to be given. `render_overlay` draws a whole frame the plain way;
//! tests check that the two always agree.
//!
//! The frame is the window. Marking up an image, the image is seen through
//! the overlay's view (see `view`), zoomed and moved about, with the
//! backdrop colour around it; a capture is shown 1:1. The selection and
//! the annotations are in image pixels and go through the view; the
//! toolbar, the magnifier, the crosshair and the messages are in window
//! pixels.

use std::num::NonZeroU32;

use crate::capture::CapturedScreen;
use crate::geometry::Color;
use crate::icons::blend_pixmap;
use crate::overlay::selection::Selection;
use crate::overlay::toolbar::{ButtonAction, Toolbar, BUTTONS};
use crate::state::OverlayState;
use crate::tools::{
    annotation_bounding_box, annotation_reach, draw_annotations, measure_text_height,
    measure_text_width, spotlights, Annotation, Backdrop, ToolKind,
};
use crate::view::View;
use tiny_skia::{Paint, PathBuilder, Stroke, Transform};

/// A rectangle of whole pixels: `x0 <= x < x1` and `y0 <= y < y1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Area {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Area {
    pub fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    /// An area from wide coordinates (as `View::window_area` gives them),
    /// held to what an `i32` keeps.
    fn wide(x0: i64, y0: i64, x1: i64, y1: i64) -> Self {
        let c = |v: i64| v.clamp(i32::MIN as i64 / 2, i32::MAX as i64 / 2) as i32;
        Self::new(c(x0), c(y0), c(x1), c(y1))
    }

    /// Every pixel a rectangle given in fractions of a pixel touches, grown
    /// by `margin` on each side.
    pub fn around(x: f32, y: f32, w: f32, h: f32, margin: f32) -> Self {
        let (x0, x1) = (x.min(x + w), x.max(x + w));
        let (y0, y1) = (y.min(y + h), y.max(y + h));
        Self {
            x0: (x0 - margin).floor() as i32,
            y0: (y0 - margin).floor() as i32,
            x1: (x1 + margin).ceil() as i32,
            y1: (y1 + margin).ceil() as i32,
        }
    }

    pub fn is_empty(self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    pub fn width(self) -> i32 {
        (self.x1 - self.x0).max(0)
    }

    pub fn height(self) -> i32 {
        (self.y1 - self.y0).max(0)
    }

    /// How many pixels it holds.
    pub fn pixels(self) -> i64 {
        self.width() as i64 * self.height() as i64
    }

    /// The part of `self` that is also in `other` (possibly empty).
    pub fn intersect(self, other: Area) -> Area {
        Area {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }

    /// True if every pixel of `other` is in `self`.
    pub fn contains(self, other: Area) -> bool {
        other.is_empty()
            || (other.x0 >= self.x0
                && other.y0 >= self.y0
                && other.x1 <= self.x1
                && other.y1 <= self.y1)
    }

    /// `self` with `hole` cut out of it: up to four areas, none empty.
    pub fn without(self, hole: Area) -> Vec<Area> {
        if self.is_empty() {
            return Vec::new();
        }
        let hole = hole.intersect(self);
        if hole.is_empty() {
            return vec![self];
        }
        [
            // Above and below the hole, full width; then left and right of it.
            Area::new(self.x0, self.y0, self.x1, hole.y0),
            Area::new(self.x0, hole.y1, self.x1, self.y1),
            Area::new(self.x0, hole.y0, hole.x0, hole.y1),
            Area::new(hole.x1, hole.y0, self.x1, hole.y1),
        ]
        .into_iter()
        .filter(|a| !a.is_empty())
        .collect()
    }
}

/// What the last frame left in the pixmap, so the next one can change only
/// what differs. A new or invalidated `Frame` draws everything.
#[derive(Debug, Default)]
pub struct Frame {
    /// False until a frame has been drawn into this pixmap.
    drawn_once: bool,
    size: (u32, u32),
    /// The selection the background was painted for.
    bright: Area,
    /// The spotlights the background was painted for.
    spots: Vec<Area>,
    /// The view the background was painted through.
    view: View,
    /// Where the last frame drew over the background.
    drawn: Vec<Area>,
}

impl Frame {
    /// Draw the next frame from scratch.
    pub fn invalidate(&mut self) {
        self.drawn_once = false;
    }
}

/// The areas a frame draws on, collected while it is drawn.
struct Drawn {
    bounds: Area,
    areas: Vec<Area>,
}

impl Drawn {
    fn add(&mut self, area: Area) {
        let area = area.intersect(self.bounds);
        if !area.is_empty() {
            self.areas.push(area);
        }
    }
}

/// Draw a whole overlay frame: the capture, dimmed outside the selection,
/// and everything on top of it.
pub fn render_overlay(state: &mut OverlayState, pixmap: &mut tiny_skia::Pixmap) {
    render_frame(state, pixmap, &mut Frame::default());
}

/// Bring `pixmap` from the last frame (as `frame` remembers it) to the
/// current one, redrawing only what changed. Returns the areas whose pixels
/// may differ from the last frame; the first time, that is all of it.
pub fn render_frame(
    state: &mut OverlayState,
    pixmap: &mut tiny_skia::Pixmap,
    frame: &mut Frame,
) -> Vec<Area> {
    let size = (pixmap.width(), pixmap.height());
    let bounds = Area::new(0, 0, size.0 as i32, size.1 as i32);
    let view = state.view;
    let bright = bright_area(state.selection.as_ref(), view, bounds);

    // The annotation being drawn right now, or the text being typed.
    let (typed, _) = state.text_for_display();
    let preview = if state.text_input_active {
        (!typed.is_empty()).then_some(Annotation::Text {
            position: state.text_input_position,
            text: typed,
            color: state.current_color,
            font_size: state.text_input_font_size,
        })
    } else {
        state
            .tool(state.active_tool)
            .and_then(|tool| tool.in_progress_annotation())
            .map(|mut a| {
                crate::tools::restyle_annotation(&mut a, state.shape_style);
                a
            })
    };
    // Spotlights belong to the background: they change every pixel, but
    // only when one is added, moved or removed.
    let spots: Vec<Area> = spotlights(&state.annotations, preview.as_ref())
        .into_iter()
        .map(|(x, y, w, h)| {
            let px = |v: usize| v.min(i32::MAX as usize) as i64;
            let (x0, y0, x1, y1) = view.window_area(
                px(x),
                px(y),
                px(x.saturating_add(w)),
                px(y.saturating_add(h)),
            );
            Area::wide(x0, y0, x1, y1).intersect(bounds)
        })
        .collect();

    // What has to go back to plain background: everything the last frame
    // drew, and the edges the selection moved over. A new view (a zoom, or
    // the image moved) changes every pixel.
    let from_scratch =
        !frame.drawn_once || frame.size != size || frame.spots != spots || frame.view != view;
    let mut changed = if from_scratch {
        vec![bounds]
    } else {
        let mut stale = std::mem::take(&mut frame.drawn);
        stale.extend(frame.bright.without(bright));
        stale.extend(bright.without(frame.bright));
        stale
    };
    let scene = Scene {
        capture: &state.screenshot,
        view,
        backdrop: [state.backdrop.0, state.backdrop.1, state.backdrop.2, 255],
    };
    for area in &changed {
        paint_background(pixmap, &scene, bright, &spots, *area);
    }

    // Everything else is drawn over background, old or just put back, so a
    // translucent toolbar never lands on a copy of itself.
    let mut drawn = Drawn {
        bounds,
        areas: Vec::new(),
    };
    draw_elements(state, pixmap, preview.as_ref(), &mut drawn);

    changed.extend(drawn.areas.iter().copied());
    *frame = Frame {
        drawn_once: true,
        size,
        bright,
        spots,
        view,
        drawn: drawn.areas,
    };
    tidy(changed, bounds)
}

/// The window pixels that show the selection, as the background shows
/// them bright.
fn bright_area(selection: Option<&Selection>, view: View, bounds: Area) -> Area {
    let Some(sel) = selection else {
        return Area::default();
    };
    // Truncated like a pixel index: -0.5 is pixel 0, 3.9 is pixel 3.
    let pixel = |v: f32| (v as usize).min(i32::MAX as usize) as i64;
    let (x0, y0, x1, y1) = view.window_area(
        pixel(sel.x),
        pixel(sel.y),
        pixel(sel.x + sel.width),
        pixel(sel.y + sel.height),
    );
    Area::wide(x0, y0, x1, y1).intersect(bounds)
}

/// What the background is painted from: the image, where the view puts
/// it, and the backdrop colour (opaque, premultiplied) around it.
struct Scene<'a> {
    capture: &'a CapturedScreen,
    view: View,
    backdrop: [u8; 4],
}

/// The image pixels, at most `most` of them spread evenly, that window
/// pixel `w` stands for zoomed out: those from the one after what `w - 1`
/// shows to the one `w` shows, inside `0..len`.
fn footprint(view_owner: impl Fn(i64) -> i64, w: i64, len: i64, most: i64) -> Vec<i64> {
    let hi = view_owner(w).min(len - 1);
    let lo = (view_owner(w - 1) + 1).max(0);
    let n = hi - lo + 1;
    if n <= 0 {
        return Vec::new();
    }
    if n <= most {
        return (lo..=hi).collect();
    }
    (0..most)
        .map(|k| lo + (2 * k + 1) * n / (2 * most))
        .collect()
}

/// How many image pixels along each side one window pixel averages, at
/// most, zoomed out: enough to keep text readable, few enough that a frame
/// of a very large image costs no more than sixteen reads a pixel.
const MOST_SAMPLES: i64 = 4;

/// How much of a capture pixel is left outside the selection: 153/256, or
/// 60 %.
const DIM: u32 = 153;

/// Paint the background into `area`: the image as it is inside `bright`,
/// dimmed everywhere else. With spotlights, all of that is halved again
/// except inside `spots`, where the image shows as it is; the same sum
/// the export does (`tools::render_annotations`), so the two agree.
///
/// The image is seen through the scene's view: 1:1 for a capture, each
/// image pixel over several window pixels zoomed in, and zoomed out each
/// window pixel the average of the image pixels it stands for. Window
/// pixels the image doesn't reach show the backdrop colour, dimmed the
/// same way.
///
/// This is the only place the image reaches the frame from, so no dimmed
/// or zoomed copy of it has to be kept.
fn paint_background(
    pixmap: &mut tiny_skia::Pixmap,
    scene: &Scene,
    bright: Area,
    spots: &[Area],
    area: Area,
) {
    let frame_w = pixmap.width() as usize;
    let capture = scene.capture;
    let capture_w = capture.width as usize;
    let capture_h = (capture.pixels.len() / 4)
        .checked_div(capture_w)
        .unwrap_or(0)
        .min(capture.height as usize);
    let area = area.intersect(Area::new(0, 0, frame_w as i32, pixmap.height() as i32));
    if area.is_empty() {
        return;
    }
    let (x0, x1) = (area.x0 as usize, area.x1 as usize);
    // A capture, or an image shown 1:1 that covers the area, is copied as
    // it is; anything else is looked up a pixel at a time (`source_row`).
    let direct = scene.view.is_identity() && x1 <= capture_w && area.y1 as usize <= capture_h;
    let columns = if direct {
        Vec::new()
    } else {
        source_columns(scene.view, x0, x1, capture_w)
    };
    let mut row = Vec::new();
    // The stretch of each row that is inside the selection, counted from x0.
    let lit = bright.intersect(area);
    let (lit0, lit1) = if lit.is_empty() {
        (0, 0)
    } else {
        (lit.x0 as usize - x0, lit.x1 as usize - x0)
    };
    let out = pixmap.data_mut();
    for y in area.y0 as usize..area.y1 as usize {
        let src: &[u8] = if direct {
            &capture.pixels[(y * capture_w + x0) * 4..(y * capture_w + x1) * 4]
        } else {
            source_row(scene, &columns, y, capture_w, capture_h, &mut row);
            &row
        };
        let dst = &mut out[(y * frame_w + x0) * 4..(y * frame_w + x1) * 4];
        let (a, b) = if (lit.y0..lit.y1).contains(&(y as i32)) {
            (lit0 * 4, lit1 * 4)
        } else {
            (0, 0)
        };
        dim_into(&mut dst[..a], &src[..a]);
        // A capture is opaque, so its bytes are already what tiny-skia
        // keeps (premultiplied) and can be copied as they are.
        dst[a..b].copy_from_slice(&src[a..b]);
        dim_into(&mut dst[b..], &src[b..]);

        if spots.is_empty() {
            continue;
        }
        for px in dst.as_chunks_mut::<4>().0 {
            let pixel = u32::from_le_bytes(*px);
            *px = (((pixel >> 1) & 0x007f_7f7f) | 0xff00_0000).to_le_bytes();
        }
        let row = Area::new(area.x0, y as i32, area.x1, y as i32 + 1);
        for spot in spots {
            let lit = spot.intersect(row);
            if !lit.is_empty() {
                let (from, to) = ((lit.x0 as usize - x0) * 4, (lit.x1 as usize - x0) * 4);
                dst[from..to].copy_from_slice(&src[from..to]);
            }
        }
    }
}

/// What each window column `x0..x1` shows of an image `capture_w` wide:
/// the image column (outside `0..capture_w` for the backdrop), and zoomed
/// out, the columns it averages.
fn source_columns(view: View, x0: usize, x1: usize, capture_w: usize) -> Vec<(i64, Vec<i64>)> {
    let zoomed_out = view.zoom < 1.0;
    (x0..x1)
        .map(|x| {
            let x = x as i64;
            let shown = view.image_col(x);
            let average = if zoomed_out && (0..capture_w as i64).contains(&shown) {
                footprint(|w| view.image_col(w), x, capture_w as i64, MOST_SAMPLES)
            } else {
                Vec::new()
            };
            (shown, average)
        })
        .collect()
}

/// Window row `y` of the image as the scene shows it, over the columns
/// `source_columns` gave, into `row` (opaque, premultiplied).
fn source_row(
    scene: &Scene,
    columns: &[(i64, Vec<i64>)],
    y: usize,
    capture_w: usize,
    capture_h: usize,
    row: &mut Vec<u8>,
) {
    row.clear();
    let view = scene.view;
    let shown_row = view.image_row(y as i64);
    let on_image = (0..capture_h as i64).contains(&shown_row);
    let rows = if on_image && view.zoom < 1.0 {
        footprint(
            |w| view.image_row(w),
            y as i64,
            capture_h as i64,
            MOST_SAMPLES,
        )
    } else {
        Vec::new()
    };
    let pixels = &scene.capture.pixels;
    let at = |x: i64, y: i64| {
        let i = (y as usize * capture_w + x as usize) * 4;
        [pixels[i], pixels[i + 1], pixels[i + 2]]
    };
    for (shown, average) in columns {
        if !on_image || !(0..capture_w as i64).contains(shown) {
            row.extend_from_slice(&scene.backdrop);
        } else if average.is_empty() || rows.is_empty() {
            let [r, g, b] = at(*shown, shown_row);
            row.extend_from_slice(&[r, g, b, 255]);
        } else {
            let mut sum = [0u32; 3];
            for &sy in &rows {
                for &sx in average {
                    let p = at(sx, sy);
                    for c in 0..3 {
                        sum[c] += p[c] as u32;
                    }
                }
            }
            let n = (rows.len() * average.len()) as u32;
            let avg = |c: usize| ((sum[c] + n / 2) / n) as u8;
            row.extend_from_slice(&[avg(0), avg(1), avg(2), 255]);
        }
    }
}

/// `src` at 60 % brightness, opaque. A whole pixel at a time (red and blue
/// in one multiplication, green in another), which the compiler turns into
/// vector code; this runs over the whole desktop for a frame from scratch.
fn dim_into(dst: &mut [u8], src: &[u8]) {
    for (d, s) in dst
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(src.as_chunks::<4>().0)
    {
        let pixel = u32::from_le_bytes(*s);
        let red_blue = (((pixel & 0x00ff_00ff) * DIM) >> 8) & 0x00ff_00ff;
        let green = (((pixel & 0x0000_ff00) * DIM) >> 8) & 0x0000_ff00;
        *d = (red_blue | green | 0xff00_0000).to_le_bytes();
    }
}

/// Clip a list of changed areas to the frame, drop the ones inside others,
/// and fall back to the whole frame when the list no longer saves anything.
fn tidy(areas: Vec<Area>, bounds: Area) -> Vec<Area> {
    let mut kept: Vec<Area> = Vec::with_capacity(areas.len());
    for area in areas {
        let area = area.intersect(bounds);
        if area.is_empty() || kept.iter().any(|k| k.contains(area)) {
            continue;
        }
        kept.retain(|k| !area.contains(*k));
        kept.push(area);
    }
    let total: i64 = kept.iter().map(|a| a.pixels()).sum();
    if total >= bounds.pixels() || kept.len() > 96 {
        return vec![bounds];
    }
    kept
}

/// Copy the changed areas of a frame into a window's buffer, which holds one
/// `0x00RRGGBB` word per pixel in rows of `stride`. Returns those areas as
/// the window wants to be told about them.
///
/// The overlay is opaque (it is drawn over an opaque capture), so the bytes
/// tiny-skia keeps are the colours themselves.
pub fn to_window_pixels(
    pixmap: &tiny_skia::Pixmap,
    out: &mut [u32],
    stride: usize,
    areas: &[Area],
) -> Vec<softbuffer::Rect> {
    let rows = out.len().checked_div(stride).unwrap_or(0);
    let frame_stride = pixmap.width() as usize * 4;
    let bounds = Area::new(
        0,
        0,
        (pixmap.width() as usize).min(stride) as i32,
        (pixmap.height() as usize).min(rows) as i32,
    );
    let src = pixmap.data();
    let mut told = Vec::with_capacity(areas.len());
    for area in areas {
        let area = area.intersect(bounds);
        let (Some(w), Some(h)) = (
            NonZeroU32::new(area.width() as u32),
            NonZeroU32::new(area.height() as u32),
        ) else {
            continue;
        };
        let (x0, x1) = (area.x0 as usize, area.x1 as usize);
        for y in area.y0 as usize..area.y1 as usize {
            let from = &src[y * frame_stride + x0 * 4..y * frame_stride + x1 * 4];
            let to = &mut out[y * stride + x0..y * stride + x1];
            for (word, rgba) in to.iter_mut().zip(from.as_chunks::<4>().0) {
                *word = u32::from_be_bytes([0, rgba[0], rgba[1], rgba[2]]);
            }
        }
        told.push(softbuffer::Rect {
            x: area.x0 as u32,
            y: area.y0 as u32,
            width: w,
            height: h,
        });
    }
    told
}

/// Draw everything that goes over the background, noting where. `preview`
/// is the annotation being drawn right now, if any.
fn draw_elements(
    state: &mut OverlayState,
    pixmap: &mut tiny_skia::Pixmap,
    preview: Option<&Annotation>,
    drawn: &mut Drawn,
) {
    // 2b. Crosshair guide lines through cursor for precise alignment
    let show_crosshair = state.selection.is_none() || state.is_selecting;
    if show_crosshair {
        let mx = state.last_mouse_pos.x;
        let my = state.last_mouse_pos.y;
        let pw = pixmap.width() as f32;
        let ph = pixmap.height() as f32;

        let mut paint = Paint::default();
        paint.set_color(crate::theme::skia(crate::theme::accent(), 0.5));
        paint.anti_alias = true;
        let stroke = Stroke {
            width: 1.0,
            ..Stroke::default()
        };

        // Vertical line
        let mut pb = PathBuilder::new();
        pb.move_to(mx, 0.0);
        pb.line_to(mx, ph);
        if let Some(path) = pb.finish() {
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }

        // Horizontal line
        let mut pb = PathBuilder::new();
        pb.move_to(0.0, my);
        pb.line_to(pw, my);
        if let Some(path) = pb.finish() {
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
        drawn.add(Area::around(mx, 0.0, 0.0, ph, 2.0));
        drawn.add(Area::around(0.0, my, pw, 0.0, 2.0));
    }

    // 3. (The selection is bright because the background was painted so.)
    let view = state.view;
    if let Some(sel) = state.selection_on_window() {
        // 4. Selection border
        if let Some(rect) = tiny_skia::Rect::from_xywh(sel.x, sel.y, sel.width, sel.height) {
            let path = PathBuilder::from_rect(rect);
            let mut paint = Paint::default();
            paint.set_color(crate::theme::skia(crate::theme::accent(), 0.9));
            paint.anti_alias = true;
            let stroke = Stroke {
                width: 1.5,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            // Its four edges, not the rectangle: nothing is drawn inside.
            let (x, y, w, h) = (sel.x, sel.y, sel.width, sel.height);
            drawn.add(Area::around(x, y, w, 0.0, 3.0));
            drawn.add(Area::around(x, y + h, w, 0.0, 3.0));
            drawn.add(Area::around(x, y, 0.0, h, 3.0));
            drawn.add(Area::around(x + w, y, 0.0, h, 3.0));
        }
    }

    // 5. Annotations, plus the one being drawn or the text being typed,
    //    with the code the export draws them with. (A spotlight draws
    //    nothing here: its dimming is already in the background.)
    draw_annotations(
        &state.annotations,
        preview,
        pixmap,
        Backdrop {
            pixels: &state.screenshot.pixels,
            width: state.screenshot.width,
        },
        view,
    );
    // Through a view, positions and line widths are rounded once more, and
    // a line thinner than a pixel is drawn a pixel wide.
    let margin = if view.is_identity() { 1.0 } else { 3.0 };
    for annotation in state.annotations.iter().chain(preview) {
        if let Some(reach) = annotation_reach(annotation) {
            let (x, y, w, h) = view.rect_to_window(reach);
            drawn.add(Area::around(x, y, w, h, margin));
        }
    }

    // 6b. Selection highlight around selected annotation, a few window
    //     pixels outside it at any zoom.
    if let Some(idx) = state.selected_index {
        if let Some(ann) = state.annotations.get(idx) {
            if let Some(bbox) = annotation_bounding_box(ann) {
                let (bx, by, bw, bh) = view.rect_to_window(bbox);
                render_selection_highlight(pixmap, bx - 4.0, by - 4.0, bw + 8.0, bh + 8.0);
                // The dashed box, and the corner handles that straddle it.
                drawn.add(Area::around(bx - 4.0, by - 4.0, bw + 8.0, bh + 8.0, 7.0));
            }
        }
    }

    // 6c. What the check before a capture leaves found, outlined.
    render_flags(state, pixmap, drawn);

    // 7. The caret, in the text's own colour so it shows on any background,
    //    and a line under text an input method is still composing.
    if let Some((cx, cy, ch)) = state.text_caret_on_window() {
        let mut paint = Paint::default();
        paint.set_color(state.current_color.into());
        paint.anti_alias = true;
        let mut line = |x0: f32, y0: f32, x1: f32, y1: f32, width: f32| {
            let mut pb = PathBuilder::new();
            pb.move_to(x0, y0);
            pb.line_to(x1, y1);
            if let Some(path) = pb.finish() {
                let stroke = Stroke {
                    width,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        };
        line(cx, cy, cx, cy + ch, 1.5);
        let (mut left, mut bottom) = (cx, cy + ch);
        if !state.text_preedit.is_empty() {
            let size = state.text_input_font_size;
            let w = measure_text_width(&state.text_preedit, size) * view.zoom;
            let y = cy + measure_text_height(size) * view.zoom + 1.0;
            line(cx - w, y, cx, y, 1.0);
            (left, bottom) = (cx - w, bottom.max(y));
        }
        drawn.add(Area::around(left, cy, cx - left, bottom - cy, 3.0));
    }

    // 8. Toolbar (only if there is a selection). The size it gives is the
    //    image's, in image pixels.
    if let (Some(sel), Some(on_window), Some(toolbar)) = (
        state.selection,
        state.selection_on_window(),
        state.toolbar(),
    ) {
        if let Some(label) = render_size_label(pixmap, &on_window, &sel, &toolbar) {
            drawn.add(label);
        }
        render_toolbar(state, &toolbar, pixmap, drawn);
    }

    // 8b. Magnifier, while a region is being placed, dragged out or resized
    if state.magnifier_visible() {
        drawn.add(render_magnifier(state, pixmap));
    }

    // 9. Eyedropper preview (color swatch + hex near cursor)
    if state.active_tool == ToolKind::Eyedropper {
        if let Some(color) = state.eyedropper_preview {
            let mx = state.last_mouse_pos.x;
            let my = state.last_mouse_pos.y;

            // Small filled square showing the color
            let swatch_size = 24.0_f32;
            let swatch_x = mx + 16.0;
            let swatch_y = my + 16.0;

            if let Some(rect) =
                tiny_skia::Rect::from_xywh(swatch_x, swatch_y, swatch_size, swatch_size)
            {
                let mut paint = Paint::default();
                if let Some(c) = tiny_skia::Color::from_rgba(color.r, color.g, color.b, 1.0) {
                    paint.set_color(c);
                }
                paint.anti_alias = false;
                pixmap.fill_rect(rect, &paint, Transform::identity(), None);

                // White border around swatch
                let path = PathBuilder::from_rect(rect);
                let mut border = Paint::default();
                border.set_color(tiny_skia::Color::WHITE);
                border.anti_alias = true;
                let stroke = Stroke {
                    width: 1.5,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &border, &stroke, Transform::identity(), None);
            }

            // Hex code label below swatch (round, don't truncate)
            let r8 = (color.r * 255.0 + 0.5) as u8;
            let g8 = (color.g * 255.0 + 0.5) as u8;
            let b8 = (color.b * 255.0 + 0.5) as u8;
            let hex = format!("#{:02x}{:02x}{:02x}", r8, g8, b8);

            let font_size = 12.0_f32;
            let text_width = measure_text_width(&hex, font_size);

            let pad_x = 4.0_f32;
            let pad_y = 2.0_f32;
            let pill_w = text_width + pad_x * 2.0;
            let pill_h = font_size + pad_y * 2.0;
            let pill_x = swatch_x;
            let pill_y = swatch_y + swatch_size + 2.0;

            if let Some(bg) = rounded_rect_path(pill_x, pill_y, pill_w, pill_h, 3.0) {
                let mut bg_paint = Paint::default();
                bg_paint.set_color(crate::theme::skia(crate::theme::bg_1(), 0.9));
                bg_paint.anti_alias = true;
                pixmap.fill_path(
                    &bg,
                    &bg_paint,
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }

            use crate::tools::render_text_annotation;
            let text_pos = crate::geometry::Point::new(pill_x + pad_x, pill_y + pad_y);
            let white = crate::theme::gcolor(crate::theme::text_normal(), 1.0);
            render_text_annotation(pixmap, &text_pos, &hex, &white, font_size);
            // The swatch and the label under it.
            drawn.add(Area::around(
                swatch_x,
                swatch_y,
                swatch_size.max(pill_w),
                swatch_size + 2.0 + pill_h,
                4.0,
            ));
        }
    }

    // 9b. The check's prompt, beside the toolbar.
    render_prompt(state, pixmap, drawn);

    // 10. In-overlay toast notification. Drawing never reads the clock:
    // the caller lets the toast run out before a frame, so two pictures of
    // one state always agree.
    if let Some(ref msg) = state.toast_message {
        let font_size = 14.0_f32;
        let text_width = measure_text_width(msg, font_size);

        let pad_x = 16.0_f32;
        let pad_y = 10.0_f32;
        let toast_w = text_width + pad_x * 2.0;
        let toast_h = font_size + pad_y * 2.0;
        let toast_x = (pixmap.width() as f32 - toast_w) / 2.0;
        let toast_y = pixmap.height() as f32 - 80.0;

        // Background pill
        if let Some(bg) = rounded_rect_path(toast_x, toast_y, toast_w, toast_h, 8.0) {
            let mut bg_paint = Paint::default();
            bg_paint.set_color(crate::theme::skia(crate::theme::bg_1(), 0.92));
            bg_paint.anti_alias = true;
            pixmap.fill_path(
                &bg,
                &bg_paint,
                tiny_skia::FillRule::Winding,
                Transform::identity(),
                None,
            );
            // Border
            let mut border = Paint::default();
            border.set_color(crate::theme::skia(crate::theme::accent(), 0.6));
            border.anti_alias = true;
            let stroke = Stroke {
                width: 1.0,
                ..Stroke::default()
            };
            pixmap.stroke_path(&bg, &border, &stroke, Transform::identity(), None);
        }

        // Text
        use crate::tools::render_text_annotation;
        let text_pos = crate::geometry::Point::new(toast_x + pad_x, toast_y + pad_y);
        let text_color = crate::theme::gcolor(crate::theme::text_normal(), 1.0);
        render_text_annotation(pixmap, &text_pos, msg, &text_color, font_size);
        drawn.add(Area::around(toast_x, toast_y, toast_w, toast_h, 4.0));
    }
}

/// What the check before a capture leaves found: a crimson box around each,
/// a few window pixels outside the area a Redact box would cover, at any
/// zoom. A capture Retake with marks took again also has its Redact and
/// Pixelate boxes outlined, dashed in amber, until it is let go. Part of
/// the overlay only, never of what is copied or saved.
fn render_flags(state: &OverlayState, pixmap: &mut tiny_skia::Pixmap, drawn: &mut Drawn) {
    render_retake_outlines(state, pixmap, drawn);
    if state.hold.outlines.is_empty() {
        return;
    }
    let view = state.view;
    let mut fill = Paint::default();
    fill.set_color(crate::theme::skia(crate::theme::red(), 0.14));
    fill.anti_alias = true;
    let mut line = Paint::default();
    line.set_color(crate::theme::skia(crate::theme::red(), 0.95));
    line.anti_alias = true;
    let stroke = Stroke {
        width: 2.0,
        ..Stroke::default()
    };
    for flag in &state.hold.outlines {
        let a = flag.area;
        let (x, y, w, h) = view.rect_to_window((a.x, a.y, a.width, a.height));
        let (x, y, w, h) = (x - 2.0, y - 2.0, w + 4.0, h + 4.0);
        let Some(rect) = tiny_skia::Rect::from_xywh(x, y, w.max(1.0), h.max(1.0)) else {
            continue;
        };
        pixmap.fill_rect(rect, &fill, Transform::identity(), None);
        pixmap.stroke_path(
            &PathBuilder::from_rect(rect),
            &line,
            &stroke,
            Transform::identity(),
            None,
        );
        drawn.add(Area::around(x, y, w, h, 3.0));
    }
}

/// The Redact and Pixelate boxes of a capture Retake with marks took again
/// (`OverlayState::retake_outlines`): they stayed where they were.
fn render_retake_outlines(state: &OverlayState, pixmap: &mut tiny_skia::Pixmap, drawn: &mut Drawn) {
    let boxes = state.retake_outlines();
    if boxes.is_empty() {
        return;
    }
    let view = state.view;
    let mut line = Paint::default();
    line.set_color(crate::theme::skia(crate::theme::warm(), 0.95));
    line.anti_alias = true;
    let stroke = Stroke {
        width: 2.0,
        dash: tiny_skia::StrokeDash::new(vec![6.0, 4.0], 0.0),
        ..Stroke::default()
    };
    for a in boxes {
        let (x, y, w, h) = view.rect_to_window((a.x, a.y, a.width, a.height));
        let (x, y, w, h) = (x - 3.0, y - 3.0, w + 6.0, h + 6.0);
        let Some(rect) = tiny_skia::Rect::from_xywh(x, y, w.max(1.0), h.max(1.0)) else {
            continue;
        };
        pixmap.stroke_path(
            &PathBuilder::from_rect(rect),
            &line,
            &stroke,
            Transform::identity(),
            None,
        );
        drawn.add(Area::around(x, y, w, h, 3.0));
    }
}

/// The prompt of the check before a capture leaves (see `overlay::hold`):
/// a card beside the toolbar that says what is waiting and why, the keys,
/// and its buttons.
fn render_prompt(state: &OverlayState, pixmap: &mut tiny_skia::Pixmap, drawn: &mut Drawn) {
    use crate::tools::render_text_annotation;
    let Some(layout) = state.prompt_layout() else {
        return;
    };
    let (x, y, w, h) = layout.rect;
    let held = matches!(state.hold.stage, crate::overlay::hold::Stage::Held { .. });
    if let Some(card) = rounded_rect_path(x, y, w, h, 8.0) {
        let mut bg = Paint::default();
        bg.set_color(crate::theme::skia(crate::theme::bg_1(), 0.96));
        bg.anti_alias = true;
        pixmap.fill_path(
            &card,
            &bg,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
        let mut border = Paint::default();
        let edge = if held {
            crate::theme::red()
        } else {
            crate::theme::accent()
        };
        border.set_color(crate::theme::skia(edge, 0.9));
        border.anti_alias = true;
        let stroke = Stroke {
            width: 1.5,
            ..Stroke::default()
        };
        pixmap.stroke_path(&card, &border, &stroke, Transform::identity(), None);
    }
    for text in &layout.texts {
        let color = if text.title {
            crate::theme::text_normal()
        } else {
            crate::theme::text_soft()
        };
        render_text_annotation(
            pixmap,
            &crate::geometry::Point::new(text.x, text.y),
            &text.text,
            &crate::theme::gcolor(color, 1.0),
            text.size,
        );
    }
    let size = crate::overlay::hold::BUTTON_TEXT;
    for (i, (_, label, (bx, by, bw, bh))) in layout.buttons.iter().enumerate() {
        // The first button is the one the prompt suggests.
        let (fill, ink) = if i == 0 && layout.buttons.len() > 1 {
            (crate::theme::steel(), crate::theme::CTA_INK)
        } else {
            (crate::theme::bg_3(), crate::theme::text_normal())
        };
        if let Some(path) = rounded_rect_path(*bx, *by, *bw, *bh, 6.0) {
            let mut paint = Paint::default();
            paint.set_color(crate::theme::skia(fill, 1.0));
            paint.anti_alias = true;
            pixmap.fill_path(
                &path,
                &paint,
                tiny_skia::FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        let tw = measure_text_width(label, size);
        render_text_annotation(
            pixmap,
            &crate::geometry::Point::new(bx + (bw - tw) / 2.0, by + (bh - size) / 2.0 - 1.0),
            label,
            &crate::theme::gcolor(ink, 1.0),
            size,
        );
    }
    drawn.add(Area::around(x, y, w, h, 3.0));
}

/// Capture pixels shown along each side of the magnifier (odd, so one is
/// in the middle), and how many times larger each is drawn.
const MAGNIFIER_CELLS: i32 = 15;
const MAGNIFIER_ZOOM: i32 = 8;

/// A magnified view of the capture around the pointer, with the pixel under
/// it outlined and its screen position underneath, so a region can start
/// and end on an exact pixel. Marking up an image, it shows the image's own
/// pixels at any zoom, and the position on the image. It is part of the
/// overlay only, never of what is copied or saved. Returns the area it
/// covers.
fn render_magnifier(state: &OverlayState, pixmap: &mut tiny_skia::Pixmap) -> Area {
    let pw = pixmap.width() as i32;
    let ph = pixmap.height() as i32;
    let size = MAGNIFIER_CELLS * MAGNIFIER_ZOOM;
    let half = MAGNIFIER_CELLS / 2;
    let label_h = 22;
    let gap = 24;
    // Placed by the pointer on the window; showing the image pixel under it.
    let mx = state.last_mouse_pos.x.floor() as i32;
    let my = state.last_mouse_pos.y.floor() as i32;
    let under = state.pointer();
    let (ix, iy) = (under.x.floor() as i32, under.y.floor() as i32);

    // Below and to the right of the pointer; on the other side near an edge.
    let mut x = mx + gap;
    if x + size + 2 > pw {
        x = mx - gap - size;
    }
    let mut y = my + gap;
    if y + size + label_h + 2 > ph {
        y = my - gap - size - label_h;
    }
    let x = x.clamp(1, (pw - size - 1).max(1));
    let y = y.clamp(1, (ph - size - label_h - 1).max(1));

    // The capture's own pixels (not the dimmed ones on screen), enlarged.
    let src = &state.screenshot.pixels;
    let sw = state.screenshot.width as i32;
    let sh = state.screenshot.height as i32;
    let off_capture = crate::theme::bg_1();
    let out = pixmap.data_mut();
    for row in 0..size {
        let py = y + row;
        if py < 0 || py >= ph {
            continue;
        }
        let sy = iy - half + row / MAGNIFIER_ZOOM;
        for col in 0..size {
            let px = x + col;
            if px < 0 || px >= pw {
                continue;
            }
            let sx = ix - half + col / MAGNIFIER_ZOOM;
            let rgb = (sx >= 0 && sy >= 0 && sx < sw && sy < sh)
                .then(|| ((sy * sw + sx) * 4) as usize)
                .and_then(|i| src.get(i..i + 3))
                .map_or([off_capture.0, off_capture.1, off_capture.2], |p| {
                    [p[0], p[1], p[2]]
                });
            let o = ((py * pw + px) * 4) as usize;
            if let Some(dst) = out.get_mut(o..o + 4) {
                dst.copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
    }

    // A one-pixel square outline just outside (x, y, side, side).
    let outline = |pixmap: &mut tiny_skia::Pixmap, x: i32, y: i32, side: i32, color| {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = false;
        let (x, y, side) = (x as f32, y as f32, side as f32);
        for (rx, ry, rw, rh) in [
            (x - 1.0, y - 1.0, side + 2.0, 1.0),
            (x - 1.0, y + side, side + 2.0, 1.0),
            (x - 1.0, y, 1.0, side),
            (x + side, y, 1.0, side),
        ] {
            if let Some(rect) = tiny_skia::Rect::from_xywh(rx, ry, rw, rh) {
                pixmap.fill_rect(rect, &paint, Transform::identity(), None);
            }
        }
    };
    // The pixel under the pointer, then the frame: accent with a dark line
    // outside it, so both show on any colour.
    let cx = x + half * MAGNIFIER_ZOOM;
    let cy = y + half * MAGNIFIER_ZOOM;
    let dark = tiny_skia::Color::from_rgba8(0, 0, 0, 200);
    let accent = crate::theme::skia(crate::theme::accent(), 1.0);
    outline(pixmap, cx - 1, cy - 1, MAGNIFIER_ZOOM + 2, dark);
    outline(pixmap, cx, cy, MAGNIFIER_ZOOM, accent);
    outline(pixmap, x - 1, y - 1, size + 2, dark);
    outline(pixmap, x, y, size, accent);

    // The pointer's position on the screen (not in the capture: with a
    // monitor to the left of the main one these differ), or on the image
    // being marked up.
    let label = if state.canvas.is_some() {
        format!("{ix}, {iy}")
    } else {
        format!(
            "{}, {}",
            ix + state.screenshot.x_offset,
            iy + state.screenshot.y_offset
        )
    };
    let font_size = 12.0;
    let pill_w = measure_text_width(&label, font_size) + 12.0;
    let pill_y = (y + size + 3) as f32;
    if let Some(pill) = rounded_rect_path(x as f32, pill_y, pill_w, 18.0, 4.0) {
        let mut paint = Paint::default();
        paint.set_color(crate::theme::skia(crate::theme::bg_1(), 0.9));
        paint.anti_alias = true;
        pixmap.fill_path(
            &pill,
            &paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    crate::tools::render_text_annotation(
        pixmap,
        &crate::geometry::Point::new(x as f32 + 6.0, pill_y + 2.0),
        &label,
        &crate::theme::gcolor(crate::theme::text_normal(), 1.0),
        font_size,
    );
    // The frame's two outlines, the pixels, and the label under them.
    Area::new(
        x - 3,
        y - 3,
        x + size.max(pill_w.ceil() as i32) + 4,
        y + size + label_h + 4,
    )
}

/// Build a rounded rectangle path with given corner radius.
fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut pb = PathBuilder::new();
    // Top edge (starting after top-left corner)
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    // Top-right corner
    pb.quad_to(x + w, y, x + w, y + r);
    // Right edge
    pb.line_to(x + w, y + h - r);
    // Bottom-right corner
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    // Bottom edge
    pb.line_to(x + r, y + h);
    // Bottom-left corner
    pb.quad_to(x, y + h, x, y + h - r);
    // Left edge
    pb.line_to(x, y + r);
    // Top-left corner
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Draw a dashed selection highlight rectangle around a selected annotation,
/// plus resize handles at the four corners.
fn render_selection_highlight(pixmap: &mut tiny_skia::Pixmap, x: f32, y: f32, w: f32, h: f32) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let highlight_color = crate::theme::skia(crate::theme::accent(), 0.8);
    if let Some(rect) = tiny_skia::Rect::from_xywh(x, y, w, h) {
        let path = PathBuilder::from_rect(rect);
        let mut paint = Paint::default();
        paint.set_color(highlight_color);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: 1.5,
            dash: tiny_skia::StrokeDash::new(vec![4.0, 4.0], 0.0),
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    // Draw resize handles at the four corners
    let handles = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)];
    for (hx, hy) in &handles {
        let hs = 4.0; // half-size
        if let Some(rect) = tiny_skia::Rect::from_xywh(hx - hs, hy - hs, hs * 2.0, hs * 2.0) {
            // White filled square
            let mut fill = Paint::default();
            fill.set_color(tiny_skia::Color::WHITE);
            fill.anti_alias = false;
            pixmap.fill_rect(rect, &fill, Transform::identity(), None);

            // Accent border to match the dashed selection border
            let path = PathBuilder::from_rect(rect);
            let mut border = Paint::default();
            border.set_color(highlight_color);
            border.anti_alias = true;
            let stroke = Stroke {
                width: 1.0,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &border, &stroke, Transform::identity(), None);
        }
    }
}

fn render_toolbar(
    state: &mut OverlayState,
    toolbar: &Toolbar,
    pixmap: &mut tiny_skia::Pixmap,
    drawn: &mut Drawn,
) {
    let visible = &state.visible_buttons;
    let visible_count = visible.len();
    let presets = Color::presets();
    // The bar and the shadow that sits a pixel right of it and two below.
    drawn.add(Area::around(
        toolbar.x,
        toolbar.y,
        toolbar.width + 1.0,
        toolbar.height + 2.0,
        3.0,
    ));

    // --- Toolbar background: rounded rect with subtle border ---
    if let Some(bg_path) =
        rounded_rect_path(toolbar.x, toolbar.y, toolbar.width, toolbar.height, 8.0)
    {
        // Shadow (offset dark rect behind)
        if let Some(shadow_path) = rounded_rect_path(
            toolbar.x + 1.0,
            toolbar.y + 2.0,
            toolbar.width,
            toolbar.height,
            8.0,
        ) {
            let mut shadow_paint = Paint::default();
            shadow_paint.set_color(tiny_skia::Color::from_rgba(0.0, 0.0, 0.0, 0.4).unwrap());
            shadow_paint.anti_alias = true;
            pixmap.fill_path(
                &shadow_path,
                &shadow_paint,
                tiny_skia::FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        // Background fill
        let mut bg_paint = Paint::default();
        bg_paint.set_color(crate::theme::skia(crate::theme::bg_1(), 0.95));
        bg_paint.anti_alias = true;
        pixmap.fill_path(
            &bg_path,
            &bg_paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
        // 2px Cyclorama Dawn horizon rule inset clear of the rounded corners.
        if toolbar.width > 16.0 {
            crate::theme::draw_horizon_rule(
                pixmap,
                toolbar.x + 8.0,
                toolbar.y + 0.5,
                toolbar.width - 16.0,
                2.0,
            );
        }
        // Subtle border
        let mut border_paint = Paint::default();
        border_paint.set_color(crate::theme::skia(crate::theme::text_normal(), 0.12));
        border_paint.anti_alias = true;
        let border_stroke = Stroke {
            width: 1.0,
            ..Stroke::default()
        };
        pixmap.stroke_path(
            &bg_path,
            &border_paint,
            &border_stroke,
            Transform::identity(),
            None,
        );
    }

    // --- Separators between button groups (tools | colours | actions) ---
    let group = |button: usize| {
        BUTTONS.get(button).map(|def| match def.action {
            ButtonAction::Tool(_) => 0,
            ButtonAction::Color(_) | ButtonAction::Style => 1,
            _ => 2,
        })
    };
    let sep_color = crate::theme::skia(crate::theme::text_normal(), 0.15);
    for (vis_idx, pair) in visible.windows(2).enumerate() {
        if group(pair[0]) == group(pair[1]) {
            continue;
        }
        let (bx, by, bw, bh) = toolbar.button_rect(vis_idx);
        if toolbar.button_rect(vis_idx + 1).1 != by {
            continue;
        }
        let sep_x = bx + bw + TOOLBAR_PADDING / 2.0;
        let mut pb = PathBuilder::new();
        pb.move_to(sep_x, by + 4.);
        pb.line_to(sep_x, by + bh - 4.);
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(sep_color);
            paint.anti_alias = true;
            let stroke = Stroke {
                width: 1.0,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }

    let hovered = toolbar.hit_test_dynamic(state.last_mouse_pos, visible_count);
    // --- Render each button ---
    for (vis_idx, &i) in visible.iter().enumerate() {
        let (bx, by, bw, bh) = toolbar.button_rect(vis_idx);
        let Some(def) = BUTTONS.get(i) else { continue };

        let is_active = match def.action {
            ButtonAction::Tool(kind) => state.active_tool == kind,
            ButtonAction::Color(idx) => idx < presets.len() && state.current_color == presets[idx],
            _ => false,
        };

        // A solid selection stays visible over both bright and dark captures.
        if let Some(path) = rounded_rect_path(bx, by, bw, bh, 5.0) {
            let color = if is_active {
                crate::theme::accent()
            } else if hovered == Some(vis_idx) {
                crate::theme::bg_4()
            } else {
                crate::theme::bg_3()
            };
            let mut fill = Paint::default();
            fill.set_color(crate::theme::skia(color, 1.0));
            pixmap.fill_path(
                &path,
                &fill,
                tiny_skia::FillRule::Winding,
                Transform::identity(),
                None,
            );
        }

        // --- SVG icon rendering for tool buttons and action buttons ---
        let icon = match def.action {
            ButtonAction::Style => Some(match state.shape_style {
                crate::tools::ShapeStyle::Outline => "style-outline",
                crate::tools::ShapeStyle::Dashed => "style-dashed",
                crate::tools::ShapeStyle::Filled => "style-filled",
            }),
            _ => def.icon,
        };
        if let Some(name) = icon {
            let icon_size = (bw - 12.0).max(12.0) as u32;
            let active_hex = crate::theme::hex(crate::theme::text_on_accent());
            let inactive_hex = crate::theme::hex(crate::theme::text_normal());
            let color_hex = if is_active {
                active_hex.as_str()
            } else {
                inactive_hex.as_str()
            };
            if let Some(icon_pixmap) = state.icon_cache.get_or_render(name, icon_size, color_hex) {
                let icon_x = (bx + (bw - icon_size as f32) / 2.0) as i32;
                let icon_y = (by + (bh - icon_size as f32) / 2.0) as i32;
                blend_pixmap(pixmap, icon_pixmap, icon_x, icon_y);
            }
        }

        if let ButtonAction::Color(idx) = def.action {
            // Color swatch: rounded filled rect with border
            if let Some(c) = presets.get(idx) {
                let (r, g, b) = (c.r, c.g, c.b);
                let inset = 6.0;
                if let Some(swatch_path) = rounded_rect_path(
                    bx + inset,
                    by + inset,
                    bw - inset * 2.0,
                    bh - inset * 2.0,
                    3.0,
                ) {
                    // Fill with color
                    let mut paint = Paint::default();
                    paint.set_color(
                        tiny_skia::Color::from_rgba(r, g, b, 1.0)
                            .unwrap_or(tiny_skia::Color::WHITE),
                    );
                    paint.anti_alias = true;
                    pixmap.fill_path(
                        &swatch_path,
                        &paint,
                        tiny_skia::FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                    if is_active {
                        let mut tick = PathBuilder::new();
                        tick.move_to(bx + 11., by + 16.);
                        tick.line_to(bx + 15., by + 20.);
                        tick.line_to(bx + 22., by + 12.);
                        if let Some(path) = tick.finish() {
                            paint.set_color(tiny_skia::Color::BLACK);
                            pixmap.stroke_path(
                                &path,
                                &paint,
                                &Stroke {
                                    width: 2.,
                                    ..Default::default()
                                },
                                Transform::identity(),
                                None,
                            );
                        }
                    }
                    // Keep a visible rim on the swatch.
                    let border_alpha = if r + g + b > 2.0 { 0.3 } else { 0.5 };
                    let mut border = Paint::default();
                    border.set_color(
                        tiny_skia::Color::from_rgba(1.0, 1.0, 1.0, border_alpha)
                            .unwrap_or(tiny_skia::Color::WHITE),
                    );
                    border.anti_alias = true;
                    let stroke = Stroke {
                        width: 1.0,
                        ..Stroke::default()
                    };
                    pixmap.stroke_path(&swatch_path, &border, &stroke, Transform::identity(), None);
                }
            }
        }
    }

    // --- Tooltip for hovered button ---
    if let Some(vis_idx) = hovered {
        let btn_idx = visible[vis_idx];
        let label = state.tooltips[btn_idx].as_str();

        if !label.is_empty() {
            let (btn_x, _btn_y, btn_w, _btn_h) = toolbar.button_rect(vis_idx);

            let font_size = 12.0;
            let text_width = measure_text_width(label, font_size);

            let pad_x = 6.0;
            let pad_y = 4.0;
            let tip_w = text_width + pad_x * 2.0;
            let tip_h = font_size + pad_y * 2.0;

            // Center tooltip above the button
            let tip_x = (btn_x + btn_w / 2.0 - tip_w / 2.0)
                .max(toolbar.x)
                .min(toolbar.x + toolbar.width - tip_w);
            let tip_y = if toolbar.y >= tip_h + 6. {
                toolbar.y - tip_h - 6.
            } else {
                toolbar.y + toolbar.height + 6.
            };

            // Background pill
            if let Some(bg) = rounded_rect_path(tip_x, tip_y, tip_w, tip_h, 4.0) {
                let mut bg_paint = Paint::default();
                bg_paint.set_color(crate::theme::skia(crate::theme::bg_1(), 0.95));
                bg_paint.anti_alias = true;
                pixmap.fill_path(
                    &bg,
                    &bg_paint,
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );

                // Border
                let mut border_paint = Paint::default();
                border_paint.set_color(crate::theme::skia(crate::theme::text_normal(), 0.2));
                border_paint.anti_alias = true;
                let border_stroke = Stroke {
                    width: 0.5,
                    ..Stroke::default()
                };
                pixmap.stroke_path(
                    &bg,
                    &border_paint,
                    &border_stroke,
                    Transform::identity(),
                    None,
                );
            }

            // Text
            use crate::tools::render_text_annotation;
            let text_pos = crate::geometry::Point::new(tip_x + pad_x, tip_y + pad_y);
            let white = crate::theme::gcolor(crate::theme::text_normal(), 1.0);
            render_text_annotation(pixmap, &text_pos, label, &white, font_size);
            drawn.add(Area::around(tip_x, tip_y, tip_w, tip_h, 4.0));
        }
    }
}

use crate::overlay::toolbar::TOOLBAR_PADDING;

/// Prefer the top edge, then try the other open margins. Never obscure
/// captured pixels or toolbar controls when the selection fills the screen.
fn label_position(
    sel: &Selection,
    bar: &Toolbar,
    screen: (f32, f32),
    size: (f32, f32),
) -> Option<(f32, f32)> {
    let (w, h) = size;
    let gap = 6.;
    let x = sel.x.round().clamp(0., (screen.0 - w).max(0.));
    let y = (sel.y + (sel.height - h) * 0.5)
        .round()
        .clamp(0., (screen.1 - h).max(0.));
    let positions = [
        (x, sel.y - h - gap),
        (x, sel.y + sel.height + gap),
        (sel.x + sel.width + gap, y),
        (sel.x - w - gap, y),
        (x, bar.y + bar.height + gap),
        (x, bar.y - h - gap),
    ];
    positions
        .into_iter()
        .map(|(x, y)| (x.round(), y.round()))
        .find(|&(x, y)| {
            let clear = |left: f32, top: f32, width: f32, height: f32| {
                x + w + 2. <= left
                    || x >= left + width + 2.
                    || y + h + 2. <= top
                    || y >= top + height + 2.
            };
            x >= 0.
                && y >= 0.
                && x + w <= screen.0
                && y + h <= screen.1
                && clear(bar.x, bar.y, bar.width, bar.height)
                && clear(sel.x, sel.y, sel.width, sel.height)
        })
}

/// The selection's size, in image pixels (`size`), beside where it is on
/// the window (`sel`).
fn render_size_label(
    pixmap: &mut tiny_skia::Pixmap,
    sel: &Selection,
    size: &Selection,
    bar: &Toolbar,
) -> Option<Area> {
    let font_size = 14.0;

    let label = format!("{} \u{00D7} {}", size.width as u32, size.height as u32);
    let text_width = measure_text_width(&label, font_size);

    let pad_x: f32 = 8.0;
    let pad_y: f32 = 4.0;
    let pill_w = text_width + pad_x * 2.0;
    let pill_h = font_size + pad_y * 2.0;
    let screen = (pixmap.width() as f32, pixmap.height() as f32);
    let (pill_x, pill_y) = label_position(sel, bar, screen, (pill_w, pill_h))?;

    if let Some(bg_path) = rounded_rect_path(pill_x, pill_y, pill_w, pill_h, 4.0) {
        let mut paint = Paint::default();
        paint.set_color(crate::theme::skia(crate::theme::bg_1(), 0.85));
        paint.anti_alias = true;
        pixmap.fill_path(
            &bg_path,
            &paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    // Render text on top via the shared single-line text path
    use crate::tools::render_text_annotation;
    let text_pos = crate::geometry::Point::new(pill_x + pad_x, pill_y + pad_y);
    let white = crate::theme::gcolor(crate::theme::text_normal(), 1.0);
    render_text_annotation(pixmap, &text_pos, &label, &white, font_size);
    Some(Area::around(pill_x, pill_y, pill_w, pill_h, 4.0))
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    #[test]
    fn dimensions_clear_the_toolbar_above_below_and_at_screen_edges() {
        for width in [640., 1140., 1920.] {
            for (y, height) in [(0., 190.), (56., 252.), (200., 220.), (0., 420.)] {
                let sel = Selection {
                    x: width - 494.,
                    y,
                    width: 494.,
                    height,
                };
                let bar = Toolbar::position_in(&sel, width, 420., 26);
                let (x, top) = label_position(&sel, &bar, (width, 420.), (92., 22.)).unwrap();
                assert!(x >= 0. && x + 92. <= width && top >= 0. && top + 22. <= 420.);
                assert!(top + 22. <= bar.y || top >= bar.y + bar.height || x + 92. <= bar.x);
                assert!(top + 22. <= y || top >= y + height || x + 92. <= sel.x);
            }
        }
    }
}
