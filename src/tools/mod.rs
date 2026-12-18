pub mod arrow;
pub mod circle;
pub mod highlight;
pub mod line;
pub mod measurement;
pub mod pencil;
pub mod pixelate;
pub mod rectangle;
pub mod redact;
pub mod rounded_rect;
pub mod spotlight;
pub mod step_marker;
pub mod text;

use crate::geometry::{Color, Point, Size};
use crate::view::View;
use tiny_skia::{Paint, PathBuilder, Pixmap, Stroke, Transform};

/// Maximum number of entries in the undo stack before oldest entries are dropped.
const UNDO_STACK_CAP: usize = 50;

/// A reversible action recorded on the undo/redo stacks.
#[derive(Debug, Clone)]
pub enum UndoAction {
    /// An annotation was added at the given index.
    Add(usize),
    /// An annotation was deleted from the given index (stores the deleted annotation).
    Delete(usize, Annotation),
    /// An annotation was modified at the given index (stores the OLD version).
    Modify(usize, Annotation),
    /// `count` annotations were added from the given index on, in one step
    /// (Redact all, from the check before a capture leaves).
    AddRun(usize, usize),
    /// Annotations were deleted from the given index on, in one step.
    DeleteRun(usize, Vec<Annotation>),
}

/// Apply one undo/redo step from `from_stack`, pushing the inverse onto `to_stack`.
/// Returns false if the stack is empty or the action references a stale index.
fn apply_stack_action(
    annotations: &mut Vec<Annotation>,
    from_stack: &mut Vec<UndoAction>,
    to_stack: &mut Vec<UndoAction>,
) -> bool {
    // Peek first — only pop if the action is applicable, so stale actions are
    // not silently lost.
    let actionable = match from_stack.last() {
        Some(UndoAction::Add(idx)) => *idx < annotations.len(),
        Some(UndoAction::Modify(idx, _)) => *idx < annotations.len(),
        Some(UndoAction::Delete(_, _) | UndoAction::DeleteRun(_, _)) => true,
        Some(UndoAction::AddRun(idx, count)) => idx.saturating_add(*count) <= annotations.len(),
        None => return false,
    };
    if !actionable {
        // Stale index — discard the action rather than silently losing it
        // with no inverse recorded. Log so it can be diagnosed.
        let _ = from_stack.pop();
        tracing::warn!("Discarded undo/redo action with stale index");
        return false;
    }
    let action = from_stack.pop().unwrap();
    match action {
        UndoAction::Add(idx) => {
            let removed = annotations.remove(idx);
            to_stack.push(UndoAction::Delete(idx, removed));
        }
        UndoAction::Delete(idx, ann) => {
            let idx = idx.min(annotations.len());
            annotations.insert(idx, ann);
            to_stack.push(UndoAction::Add(idx));
        }
        UndoAction::Modify(idx, old_ann) => {
            let current = annotations[idx].clone();
            annotations[idx] = old_ann;
            to_stack.push(UndoAction::Modify(idx, current));
        }
        UndoAction::AddRun(idx, count) => {
            let removed: Vec<Annotation> = annotations.drain(idx..idx + count).collect();
            to_stack.push(UndoAction::DeleteRun(idx, removed));
        }
        UndoAction::DeleteRun(idx, run) => {
            let idx = idx.min(annotations.len());
            let count = run.len();
            annotations.splice(idx..idx, run);
            to_stack.push(UndoAction::AddRun(idx, count));
        }
    }
    cap_undo_stack(to_stack);
    true
}

/// Apply one undo step: pop from `undo_stack`, reverse it, push the inverse onto `redo_stack`.
pub fn apply_undo(
    annotations: &mut Vec<Annotation>,
    undo_stack: &mut Vec<UndoAction>,
    redo_stack: &mut Vec<UndoAction>,
) -> bool {
    apply_stack_action(annotations, undo_stack, redo_stack)
}

/// Apply one redo step: pop from `redo_stack`, reverse it, push the inverse onto `undo_stack`.
pub fn apply_redo(
    annotations: &mut Vec<Annotation>,
    undo_stack: &mut Vec<UndoAction>,
    redo_stack: &mut Vec<UndoAction>,
) -> bool {
    apply_stack_action(annotations, redo_stack, undo_stack)
}

/// Record a new action on the undo stack, clearing the redo stack (new branch).
pub fn record_undo(
    undo_stack: &mut Vec<UndoAction>,
    redo_stack: &mut Vec<UndoAction>,
    action: UndoAction,
) {
    redo_stack.clear();
    undo_stack.push(action);
    cap_undo_stack(undo_stack);
}

/// Keep the undo stack within the cap by removing the oldest entries.
fn cap_undo_stack(stack: &mut Vec<UndoAction>) {
    if stack.len() > UNDO_STACK_CAP {
        let excess = stack.len() - UNDO_STACK_CAP;
        stack.drain(..excess);
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Annotation {
    Arrow {
        start: Point,
        end: Point,
        color: Color,
        thickness: f32,
        #[serde(default)]
        style: ShapeStyle,
    },
    Rectangle {
        top_left: Point,
        size: Size,
        color: Color,
        thickness: f32,
        #[serde(default)]
        style: ShapeStyle,
    },
    Pencil {
        points: Vec<Point>,
        color: Color,
        thickness: f32,
    },
    Text {
        position: Point,
        text: String,
        color: Color,
        font_size: f32,
    },
    Pixelate {
        top_left: Point,
        size: Size,
        block_size: u8,
    },
    Ellipse {
        center: Point,
        radius_x: f32,
        radius_y: f32,
        color: Color,
        thickness: f32,
        #[serde(default)]
        style: ShapeStyle,
    },
    Line {
        start: Point,
        end: Point,
        color: Color,
        thickness: f32,
        #[serde(default)]
        style: ShapeStyle,
    },
    Highlight {
        top_left: Point,
        size: Size,
        color: Color,
    },
    StepMarker {
        position: Point,
        number: u32,
        color: Color,
        size: f32,
    },
    RoundedRect {
        top_left: Point,
        size: Size,
        color: Color,
        thickness: f32,
        radius: f32,
        #[serde(default)]
        style: ShapeStyle,
    },
    Spotlight {
        top_left: Point,
        size: Size,
    },
    Measurement {
        start: Point,
        end: Point,
        color: Color,
    },
    /// A solid box that hides what is under it. Unlike Pixelate, nothing of
    /// the capture survives inside it.
    Redact {
        top_left: Point,
        size: Size,
        color: Color,
    },
}

/// How a shape is drawn: an outline, a dashed outline, or filled solid.
/// Lines and arrows are solid or dashed; `Filled` draws them solid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShapeStyle {
    #[default]
    Outline,
    Dashed,
    Filled,
}

impl ShapeStyle {
    /// The style after this one: Outline, Dashed, Filled, then Outline
    /// again. For a line or an arrow (`fillable` false) Filled is skipped.
    pub fn next(self, fillable: bool) -> Self {
        match self {
            ShapeStyle::Outline => ShapeStyle::Dashed,
            ShapeStyle::Dashed if fillable => ShapeStyle::Filled,
            ShapeStyle::Dashed | ShapeStyle::Filled => ShapeStyle::Outline,
        }
    }

    /// What Settings, the tooltip and a screen reader call it.
    pub fn label(self) -> &'static str {
        match self {
            ShapeStyle::Outline => "Outline",
            ShapeStyle::Dashed => "Dashed",
            ShapeStyle::Filled => "Filled",
        }
    }

    /// The style named in config.toml; anything else is Outline.
    pub fn parse(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "dashed" => ShapeStyle::Dashed,
            "filled" | "fill" => ShapeStyle::Filled,
            _ => ShapeStyle::Outline,
        }
    }
}

/// The stroke a shape of `thickness` is drawn with: solid, or dashes three
/// thicknesses long with gaps of two (never under 4 and 3 pixels).
fn shape_stroke(thickness: f32, style: ShapeStyle) -> Stroke {
    let dash = (style == ShapeStyle::Dashed)
        .then(|| {
            let on = (thickness * 3.0).max(4.0);
            let off = (thickness * 2.0).max(3.0);
            tiny_skia::StrokeDash::new(vec![on, off], 0.0)
        })
        .flatten();
    Stroke {
        width: thickness,
        dash,
        ..Stroke::default()
    }
}

/// Draw a closed shape's `path` the way `style` says, through `ts`.
fn draw_shape(
    pixmap: &mut Pixmap,
    path: &tiny_skia::Path,
    paint: &Paint,
    thickness: f32,
    style: ShapeStyle,
    ts: Transform,
) {
    if style == ShapeStyle::Filled {
        pixmap.fill_path(path, paint, tiny_skia::FillRule::Winding, ts, None);
    }
    // A filled shape keeps its outline too, so it is as big as the outline
    // it was drawn with.
    let stroke = shape_stroke(thickness, style);
    pixmap.stroke_path(path, paint, &stroke, ts, None);
}

/// Whether `kind` draws a shape that a style applies to, and whether that
/// shape can be filled.
pub fn styled_tool(kind: ToolKind) -> Option<bool> {
    match kind {
        ToolKind::Rectangle | ToolKind::Circle | ToolKind::RoundedRect => Some(true),
        ToolKind::Line | ToolKind::Arrow => Some(false),
        _ => None,
    }
}

/// The style of a shape annotation; `None` for the others.
pub fn annotation_style(annotation: &Annotation) -> Option<ShapeStyle> {
    match annotation {
        Annotation::Arrow { style, .. }
        | Annotation::Rectangle { style, .. }
        | Annotation::Ellipse { style, .. }
        | Annotation::Line { style, .. }
        | Annotation::RoundedRect { style, .. } => Some(*style),
        _ => None,
    }
}

/// Whether a shape annotation can be filled (a line or an arrow can't).
pub fn annotation_fillable(annotation: &Annotation) -> bool {
    matches!(
        annotation,
        Annotation::Rectangle { .. } | Annotation::Ellipse { .. } | Annotation::RoundedRect { .. }
    )
}

/// Give a shape annotation `new_style`. Filled on a line or an arrow
/// draws it solid. Annotations with no style are left alone.
pub fn restyle_annotation(annotation: &mut Annotation, new_style: ShapeStyle) {
    let fillable = annotation_fillable(annotation);
    match annotation {
        Annotation::Arrow { style, .. }
        | Annotation::Rectangle { style, .. }
        | Annotation::Ellipse { style, .. }
        | Annotation::Line { style, .. }
        | Annotation::RoundedRect { style, .. } => {
            *style = match new_style {
                ShapeStyle::Filled if !fillable => ShapeStyle::Outline,
                s => s,
            };
        }
        _ => {}
    }
}

pub trait AnnotationTool {
    fn on_mouse_down(&mut self, pos: Point);
    fn on_mouse_move(&mut self, pos: Point);
    fn on_mouse_up(&mut self, pos: Point) -> Option<Annotation>;
    fn is_drawing(&self) -> bool;
    fn in_progress_annotation(&self) -> Option<Annotation>;
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ToolKind {
    Select,
    Arrow,
    Rectangle,
    Circle,
    Line,
    Pencil,
    Highlight,
    Text,
    Pixelate,
    StepMarker,
    Eyedropper,
    RoundedRect,
    Spotlight,
    Measurement,
    Redact,
}

/// Every tool, in the order of `ShortcutsConfig::entries()`, the toolbar and
/// the Keys tab: `KeyId::Tool(i)` picks `TOOL_ORDER[i]`.
pub const TOOL_ORDER: [ToolKind; 15] = [
    ToolKind::Select,
    ToolKind::Arrow,
    ToolKind::Rectangle,
    ToolKind::Circle,
    ToolKind::RoundedRect,
    ToolKind::Line,
    ToolKind::Pencil,
    ToolKind::Highlight,
    ToolKind::Spotlight,
    ToolKind::Text,
    ToolKind::Pixelate,
    ToolKind::StepMarker,
    ToolKind::Eyedropper,
    ToolKind::Measurement,
    ToolKind::Redact,
];

/// The capture the annotations are drawn over: what Pixelate averages and
/// what a Spotlight keeps bright. Straight RGBA8, row-major; its height is
/// `pixels.len() / (width * 4)`.
#[derive(Debug, Clone, Copy)]
pub struct Backdrop<'a> {
    pub pixels: &'a [u8],
    pub width: u32,
}

/// Draw a whole annotation list onto `pixmap`, which already holds the
/// capture: what is copied or saved.
///
/// Spotlights are not drawn in turn. Together they dim everything outside
/// them, and the other annotations then go on top at full strength, in
/// order. `preview` is the annotation being drawn right now, if any; it
/// goes last.
pub fn render_annotations(
    annotations: &[Annotation],
    preview: Option<&Annotation>,
    pixmap: &mut Pixmap,
    backdrop: Backdrop<'_>,
) {
    let lit = spotlights(annotations, preview);
    if !lit.is_empty() {
        dim_outside(pixmap, &lit, backdrop);
    }
    draw_annotations(annotations, preview, pixmap, backdrop, View::IDENTITY);
}

/// The lit rectangle of every Spotlight in the list, in whole pixels:
/// (x, y, width, height). A rectangle that starts off the top or left edge
/// is cut at the edge rather than slid onto the image.
pub fn spotlights(
    annotations: &[Annotation],
    preview: Option<&Annotation>,
) -> Vec<(usize, usize, usize, usize)> {
    annotations
        .iter()
        .chain(preview)
        .filter_map(|a| match a {
            Annotation::Spotlight { top_left, size } => Some((
                top_left.x.max(0.0) as usize,
                top_left.y.max(0.0) as usize,
                (size.width + top_left.x.min(0.0)).max(0.0) as usize,
                (size.height + top_left.y.min(0.0)).max(0.0) as usize,
            )),
            _ => None,
        })
        .collect()
}

/// Everything `render_annotations` draws except the Spotlights' dimming:
/// each annotation in order. The overlay uses this on a background that is
/// already dimmed around the spotlights (see `renderer`), so the picture
/// is the one `render_annotations` makes, seen through `view`: positions,
/// sizes and line widths are the image's, and `pixmap` is the window.
pub fn draw_annotations(
    annotations: &[Annotation],
    preview: Option<&Annotation>,
    pixmap: &mut Pixmap,
    backdrop: Backdrop<'_>,
    view: View,
) {
    let all = || annotations.iter().chain(preview);

    // Redacted areas count as part of the capture for anything that reads
    // it: a Pixelate drawn across a Redact box averages the box's colour,
    // never what the box hides, whichever of the two was drawn first.
    let redacted: Vec<Redacted> = all().filter_map(Redacted::of).collect();

    for annotation in all() {
        render_with(
            annotation,
            pixmap,
            Some(backdrop.pixels),
            Some(backdrop.width),
            &redacted,
            view,
        );
    }
}

/// The whole pixels a Redact box covers, and its colour.
#[derive(Debug, Clone, Copy)]
struct Redacted {
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
    rgb: [u8; 3],
}

impl Redacted {
    fn of(annotation: &Annotation) -> Option<Redacted> {
        let Annotation::Redact {
            top_left,
            size,
            color,
        } = annotation
        else {
            return None;
        };
        let to_u8 = |c: f32| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        Some(Redacted {
            // Outwards to whole pixels: a box edge that falls inside a
            // pixel hides the whole pixel.
            x0: top_left.x.floor() as i64,
            y0: top_left.y.floor() as i64,
            x1: (top_left.x + size.width).ceil() as i64,
            y1: (top_left.y + size.height).ceil() as i64,
            rgb: [to_u8(color.r), to_u8(color.g), to_u8(color.b)],
        })
    }

    fn covers(&self, x: usize, y: usize) -> bool {
        let (x, y) = (x as i64, y as i64);
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
}

/// A Pixelate box over the capture: `w` x `h` image pixels at (`x`, `y`),
/// in cells of `bs`, the last ones in each row and column cut by its edge.
/// A cell is drawn in the average colour of its pixels, over the window
/// pixels that show any of them (`fill_pixels`), one after another, row by
/// row.
struct Cells<'a> {
    pixels: &'a [u8],
    width: usize,
    redacted: &'a [Redacted],
    bs: usize,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl Cells<'_> {
    /// The cell at (`bx`, `by`) in the box, in image pixels, far edges
    /// exclusive.
    fn area(&self, bx: usize, by: usize) -> (i64, i64, i64, i64) {
        let (bw, bh) = (self.bs.min(self.w - bx), self.bs.min(self.h - by));
        let (x, y) = (self.x + bx, self.y + by);
        (x as i64, y as i64, (x + bw) as i64, (y + bh) as i64)
    }

    /// The cell's colour: the average of its pixels on the image, a pixel
    /// under a Redact box counting as the box's colour. `None` for a cell
    /// off the image, which draws nothing.
    fn average(&self, bx: usize, by: usize) -> Option<[u8; 3]> {
        let (x0, y0, x1, y1) = self.area(bx, by);
        let hiding: Vec<&Redacted> = self
            .redacted
            .iter()
            .filter(|r| r.x0 < x1 && x0 < r.x1 && r.y0 < y1 && y0 < r.y1)
            .collect();
        let (x0, x1) = (x0 as usize, (x1 as usize).min(self.width));
        let (mut sum, mut count) = ([0u64; 3], 0u64);
        for sy in y0 as usize..y1 as usize {
            // The pixels of this row of the cell that are on the image.
            let start = (sy * self.width + x0) * 4;
            let end = ((sy * self.width + x1) * 4).min(self.pixels.len() / 4 * 4);
            let Some(row) = self.pixels.get(start..end.max(start)) else {
                continue;
            };
            for (sx, px) in (x0..).zip(row.as_chunks::<4>().0) {
                // A redacted pixel is its box's colour.
                let rgb = match hiding.iter().find(|r| r.covers(sx, sy)) {
                    Some(r) => r.rgb,
                    None => [px[0], px[1], px[2]],
                };
                for (s, c) in sum.iter_mut().zip(rgb) {
                    *s += c as u64;
                }
                count += 1;
            }
        }
        (count > 0).then(|| sum.map(|s| (s / count) as u8))
    }

    /// Every cell in view, in turn. At 1:1 or zoomed in, cells don't
    /// share window pixels, so each is drawn once.
    fn draw(&self, pixmap: &mut Pixmap, view: View) {
        let bs = self.bs;
        // Only the cells that show in the pixmap: zoomed in on a large
        // image, a few of them.
        let (shown_x0, shown_x1) = (
            view.image_col(0),
            view.image_col(pixmap.width() as i64 - 1) + 1,
        );
        let (shown_y0, shown_y1) = (
            view.image_row(0),
            view.image_row(pixmap.height() as i64 - 1) + 1,
        );
        let first = |shown: i64, origin: usize| (shown - origin as i64).max(0) as usize / bs * bs;
        let mut by = first(shown_y0, self.y);
        while by < self.h && ((self.y + by) as i64) < shown_y1 {
            let mut bx = first(shown_x0, self.x);
            while bx < self.w && ((self.x + bx) as i64) < shown_x1 {
                if let Some(rgb) = self.average(bx, by) {
                    fill_pixels(pixmap, view, self.area(bx, by), rgb);
                }
                bx += bs;
            }
            by += bs;
        }
    }

    /// Zoomed out, one window pixel takes in many cells, and only the last
    /// of them drawn there shows. Work out that one for each window column
    /// and row and average it alone: the same picture as drawing every
    /// cell, for the cost of the pixels in view, not of the whole box (a
    /// box over a whole scrolled page is a hundred million pixels).
    fn draw_zoomed_out(&self, pixmap: &mut Pixmap, view: View) {
        if self.w == 0 || self.h == 0 || self.width == 0 {
            return;
        }
        let (pw, ph) = (pixmap.width() as i64, pixmap.height() as i64);
        let (x0, y0, x1, y1) = view.covering(
            self.x as i64,
            self.y as i64,
            (self.x + self.w) as i64,
            (self.y + self.h) as i64,
        );
        let (x0, x1) = (x0.clamp(0, pw), x1.clamp(0, pw));
        let (y0, y1) = (y0.clamp(0, ph), y1.clamp(0, ph));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let rows_on_image = (self.pixels.len() / 4).div_ceil(self.width);
        let columns: Vec<Option<usize>> = (x0..x1)
            .map(|w| {
                let edge = |i| view.col(i);
                last_cell(
                    w,
                    view.image_col(w),
                    edge,
                    self.x,
                    self.w,
                    self.bs,
                    self.width,
                )
            })
            .collect();
        let stride = pw as usize * 4;
        let mut line: Vec<Option<[u8; 3]>> = vec![None; columns.len()];
        let mut line_of = None;
        for wy in y0..y1 {
            let edge = |i| view.row(i);
            let shown = view.image_row(wy);
            let Some(by) = last_cell(wy, shown, edge, self.y, self.h, self.bs, rows_on_image)
            else {
                continue;
            };
            if line_of != Some(by) {
                let mut last: Option<(usize, Option<[u8; 3]>)> = None;
                for (out, column) in line.iter_mut().zip(&columns) {
                    *out = column.and_then(|bx| match last {
                        Some((b, rgb)) if b == bx => rgb,
                        _ => {
                            let rgb = self.average(bx, by);
                            last = Some((bx, rgb));
                            rgb
                        }
                    });
                }
                line_of = Some(by);
            }
            let start = wy as usize * stride + x0 as usize * 4;
            let row = &mut pixmap.data_mut()[start..start + line.len() * 4];
            for (px, rgb) in row.as_chunks_mut::<4>().0.iter_mut().zip(&line) {
                if let Some([r, g, b]) = *rgb {
                    *px = [r, g, b, 255];
                }
            }
        }
    }
}

/// Of the cells `bs` long that split `len` image pixels from `origin`,
/// the one (its offset from `origin`) drawn last over window column (or
/// row) `w`, which shows image pixel `shown`; `edge` is `View::col` (or
/// `row`). Cells are drawn in order, each over the window pixels from
/// `edge` of its first pixel to `edge` of its last, inclusive, when
/// zoomed out (`View::covering`). Cells from `limit` on are off the image
/// and draw nothing. `None` when no cell that draws reaches `w`.
fn last_cell(
    w: i64,
    shown: i64,
    edge: impl Fn(i64) -> i64,
    origin: usize,
    len: usize,
    bs: usize,
    limit: usize,
) -> Option<usize> {
    if len == 0 || origin >= limit {
        return None;
    }
    // The last cell starting at or before `shown` starts at or before `w`
    // (`edge` never decreases); the next one starts after it. Of the
    // cells that draw, the last is the one holding the image's last pixel.
    let last_starting = (shown - origin as i64).clamp(0, len as i64 - 1) as usize / bs * bs;
    let last_drawing = (len - 1).min(limit - 1 - origin) / bs * bs;
    let cell = last_starting.min(last_drawing);
    let end = origin + cell + bs.min(len - cell) - 1;
    (edge(origin as i64 + cell as i64) <= w && w <= edge(end as i64)).then_some(cell)
}

/// The whole pixels a Redact box hides, as `(x0, y0, x1, y1)` with the far
/// edges exclusive: its edges rounded outwards, as it is drawn. `None` for
/// anything but a Redact box.
pub fn redacted_area(annotation: &Annotation) -> Option<(i64, i64, i64, i64)> {
    Redacted::of(annotation).map(|r| (r.x0, r.y0, r.x1, r.y1))
}

/// Darken the whole pixmap, then copy the capture back inside each
/// rectangle.
fn dim_outside(pixmap: &mut Pixmap, lit: &[(usize, usize, usize, usize)], backdrop: Backdrop<'_>) {
    let pm_w = pixmap.width() as usize;
    let pm_h = pixmap.height() as usize;
    let src_w = backdrop.width as usize;
    let out = pixmap.data_mut();

    // Half-transparent black over every pixel: colour halved, and alpha
    // halfway to opaque (a capture is opaque and stays so). The overlay's
    // background does the same sum (`renderer::paint_background`), so the
    // screen and the export agree.
    for px in out.as_chunks_mut::<4>().0 {
        let pixel = u32::from_le_bytes(*px);
        let colour = (pixel >> 1) & 0x007f_7f7f;
        let alpha = ((pixel >> 25) + 128).min(255);
        *px = (colour | (alpha << 24)).to_le_bytes();
    }
    for &(x, y0, w, h) in lit {
        let copy_w = w.min(src_w.saturating_sub(x)).min(pm_w.saturating_sub(x));
        if copy_w == 0 {
            continue;
        }
        for y in y0..(y0 + h).min(pm_h) {
            let src = (y * src_w + x) * 4;
            let dst = (y * pm_w + x) * 4;
            let (Some(from), Some(to)) = (
                backdrop.pixels.get(src..src + copy_w * 4),
                out.get_mut(dst..dst + copy_w * 4),
            ) else {
                break;
            };
            to.copy_from_slice(from);
            // The pixmap is premultiplied; a capture is opaque, so this
            // only does work for hand-made translucent input.
            for px in to
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .filter(|px| px[3] != 255)
            {
                let a = px[3] as u16;
                for c in &mut px[..3] {
                    *c = ((*c as u16 * a + 127) / 255) as u8;
                }
            }
        }
    }
}

/// Compute the three vertices of an arrowhead triangle.
///
/// The tip is at `end`. The two base vertices are placed at `4 * thickness`
/// distance from the tip along the shaft, spread at +/- 30 degrees.
pub fn arrowhead_points(start: Point, end: Point, thickness: f32) -> Vec<Point> {
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-6 {
        return vec![end, end, end];
    }

    let ux = dx / len;
    let uy = dy / len;

    let side_length = 4.0 * thickness;
    let half_angle: f32 = std::f32::consts::PI / 6.0; // 30 degrees
    let back_dist = side_length * half_angle.cos();
    let perp_offset = side_length * half_angle.sin();

    // Perpendicular direction (rotate unit vector 90 degrees)
    let px = -uy;
    let py = ux;

    let base_x = end.x - ux * back_dist;
    let base_y = end.y - uy * back_dist;

    let p1 = Point::new(base_x + px * perp_offset, base_y + py * perp_offset);
    let p2 = Point::new(base_x - px * perp_offset, base_y - py * perp_offset);

    vec![end, p1, p2]
}

/// Build a rounded rectangle path with the given corner radius.
fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Render one annotation onto a tiny_skia::Pixmap.
///
/// A Spotlight draws nothing here: it affects the whole image, so it is
/// handled by [`render_annotations`], which the overlay and the export use.
pub fn render_annotation(
    annotation: &Annotation,
    pixmap: &mut Pixmap,
    screenshot_pixels: Option<&[u8]>,
    screenshot_width: Option<u32>,
) {
    render_with(
        annotation,
        pixmap,
        screenshot_pixels,
        screenshot_width,
        &[],
        View::IDENTITY,
    );
}

/// `render_annotation`, given the areas the annotation list redacts, and
/// seen through `view` (see `draw_annotations`).
fn render_with(
    annotation: &Annotation,
    pixmap: &mut Pixmap,
    screenshot_pixels: Option<&[u8]>,
    screenshot_width: Option<u32>,
    redacted: &[Redacted],
    view: View,
) {
    let ts = view.transform();
    match annotation {
        Annotation::Rectangle {
            top_left,
            size,
            color,
            thickness,
            style,
        } => {
            let mut paint = Paint::default();
            let c: tiny_skia::Color = (*color).into();
            paint.set_color(c);
            paint.anti_alias = true;

            let rect = tiny_skia::Rect::from_xywh(top_left.x, top_left.y, size.width, size.height);
            if let Some(rect) = rect {
                let path = PathBuilder::from_rect(rect);
                draw_shape(pixmap, &path, &paint, *thickness, *style, ts);
            }
        }
        Annotation::Arrow {
            start,
            end,
            color,
            thickness,
            style,
        } => {
            let mut paint = Paint::default();
            let c: tiny_skia::Color = (*color).into();
            paint.set_color(c);
            paint.anti_alias = true;

            // Draw shaft
            let mut pb = PathBuilder::new();
            pb.move_to(start.x, start.y);
            pb.line_to(end.x, end.y);
            if let Some(path) = pb.finish() {
                let stroke = shape_stroke(*thickness, *style);
                pixmap.stroke_path(&path, &paint, &stroke, ts, None);
            }

            // Draw arrowhead (filled triangle)
            let points = arrowhead_points(*start, *end, *thickness);
            if points.len() == 3 {
                let mut pb = PathBuilder::new();
                pb.move_to(points[0].x, points[0].y);
                pb.line_to(points[1].x, points[1].y);
                pb.line_to(points[2].x, points[2].y);
                pb.close();
                if let Some(path) = pb.finish() {
                    pixmap.fill_path(&path, &paint, tiny_skia::FillRule::Winding, ts, None);
                }
            }
        }
        Annotation::Pencil {
            points,
            color,
            thickness,
        } => {
            if points.len() < 2 {
                return;
            }
            let mut pb = PathBuilder::new();
            pb.move_to(points[0].x, points[0].y);
            for p in &points[1..] {
                pb.line_to(p.x, p.y);
            }
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color((*color).into());
                paint.anti_alias = true;
                let stroke = Stroke {
                    width: *thickness,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, ts, None);
            }
        }
        Annotation::Text {
            position,
            text,
            color,
            font_size,
        } => {
            render_text_viewed(pixmap, view, position, text, color, *font_size);
        }
        Annotation::Ellipse {
            center,
            radius_x,
            radius_y,
            color,
            thickness,
            style,
        } => {
            let mut paint = Paint::default();
            let c: tiny_skia::Color = (*color).into();
            paint.set_color(c);
            paint.anti_alias = true;

            let cx = center.x;
            let cy = center.y;
            let rx = *radius_x;
            let ry = *radius_y;
            let k: f32 = 0.5522848;
            let kx = rx * k;
            let ky = ry * k;

            let mut pb = PathBuilder::new();
            pb.move_to(cx + rx, cy);
            pb.cubic_to(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry);
            pb.cubic_to(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy);
            pb.cubic_to(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry);
            pb.cubic_to(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy);
            pb.close();
            if let Some(path) = pb.finish() {
                draw_shape(pixmap, &path, &paint, *thickness, *style, ts);
            }
        }
        Annotation::Line {
            start,
            end,
            color,
            thickness,
            style,
        } => {
            let mut paint = Paint::default();
            let c: tiny_skia::Color = (*color).into();
            paint.set_color(c);
            paint.anti_alias = true;

            let mut pb = PathBuilder::new();
            pb.move_to(start.x, start.y);
            pb.line_to(end.x, end.y);
            if let Some(path) = pb.finish() {
                let stroke = shape_stroke(*thickness, *style);
                pixmap.stroke_path(&path, &paint, &stroke, ts, None);
            }
        }
        Annotation::Highlight {
            top_left,
            size,
            color,
        } => {
            let rect = tiny_skia::Rect::from_xywh(top_left.x, top_left.y, size.width, size.height);
            if let Some(rect) = rect {
                let mut paint = Paint::default();
                let c = tiny_skia::Color::from_rgba(color.r, color.g, color.b, 1.0);
                if let Some(c) = c {
                    paint.set_color(c);
                }
                // Multiply blend like a real highlighter: dark ink stays readable,
                // light backgrounds take the tint, and overlaps don't wash out.
                paint.blend_mode = tiny_skia::BlendMode::Multiply;
                paint.anti_alias = false;
                pixmap.fill_rect(rect, &paint, ts, None);
            }
        }
        Annotation::StepMarker {
            position,
            number,
            color,
            size,
        } => {
            let radius = size / 2.0;

            // Draw filled circle using bezier approximation
            let k: f32 = 0.5522848;
            let kr = radius * k;
            let mut pb = PathBuilder::new();
            pb.move_to(position.x + radius, position.y);
            pb.cubic_to(
                position.x + radius,
                position.y + kr,
                position.x + kr,
                position.y + radius,
                position.x,
                position.y + radius,
            );
            pb.cubic_to(
                position.x - kr,
                position.y + radius,
                position.x - radius,
                position.y + kr,
                position.x - radius,
                position.y,
            );
            pb.cubic_to(
                position.x - radius,
                position.y - kr,
                position.x - kr,
                position.y - radius,
                position.x,
                position.y - radius,
            );
            pb.cubic_to(
                position.x + kr,
                position.y - radius,
                position.x + radius,
                position.y - kr,
                position.x + radius,
                position.y,
            );
            pb.close();

            if let Some(path) = pb.finish() {
                // Fill with annotation color
                let mut paint = Paint::default();
                paint.set_color((*color).into());
                paint.anti_alias = true;
                pixmap.fill_path(&path, &paint, tiny_skia::FillRule::Winding, ts, None);

                // White border
                let mut border = Paint::default();
                border.set_color(tiny_skia::Color::WHITE);
                border.anti_alias = true;
                let stroke = Stroke {
                    width: 2.0,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &border, &stroke, ts, None);
            }

            // Black text for consistent readability on all circle colors
            let text_color = Color::new(0.0, 0.0, 0.0, 1.0);
            let num_str = number.to_string();
            let fs = size * 0.55;

            // Measure the number with the font's own metrics for precise centering
            let total_width = measure_text_width(&num_str, fs);
            let text_height = measure_text_height(fs);

            // Center horizontally and vertically in the circle
            // render_text_annotation treats position as the TOP of the text
            let text_x = position.x - total_width * 0.5;
            let text_y = position.y - text_height * 0.5;
            render_text_viewed(
                pixmap,
                view,
                &Point::new(text_x, text_y),
                &num_str,
                &text_color,
                fs,
            );
        }
        Annotation::Pixelate {
            top_left,
            size,
            block_size,
        } => {
            let src_pixels = match screenshot_pixels {
                Some(p) => p,
                None => return,
            };
            let src_width = match screenshot_width {
                Some(w) => w as usize,
                None => return,
            };

            // Shrink the region when the origin is clamped to 0 so the pixelated
            // area matches the annotation rect instead of extending right/down.
            let cells = Cells {
                pixels: src_pixels,
                width: src_width,
                redacted,
                bs: (*block_size).max(1) as usize,
                x: top_left.x.max(0.0) as usize,
                y: top_left.y.max(0.0) as usize,
                w: (size.width + top_left.x.min(0.0)).max(0.0) as usize,
                h: (size.height + top_left.y.min(0.0)).max(0.0) as usize,
            };
            if view.zoom.is_finite() && view.zoom > 0.0 && view.zoom < 1.0 {
                cells.draw_zoomed_out(pixmap, view);
            } else {
                cells.draw(pixmap, view);
            }
        }
        Annotation::RoundedRect {
            top_left,
            size,
            color,
            thickness,
            radius,
            style,
        } => {
            if let Some(path) =
                rounded_rect_path(top_left.x, top_left.y, size.width, size.height, *radius)
            {
                let mut paint = Paint::default();
                paint.set_color((*color).into());
                paint.anti_alias = true;
                draw_shape(pixmap, &path, &paint, *thickness, *style, ts);
            }
        }
        Annotation::Redact { .. } => {
            if let Some(r) = Redacted::of(annotation) {
                // Whole pixels, and the colour replaces what is there
                // instead of blending with it. Zoomed, every window pixel
                // that shows a hidden pixel is covered (see `view`).
                fill_pixels(pixmap, view, (r.x0, r.y0, r.x1, r.y1), r.rgb);
            }
        }
        Annotation::Spotlight { .. } => {
            // See `render_annotations`.
        }
        Annotation::Measurement { start, end, color } => {
            let mut paint = Paint::default();
            paint.set_color((*color).into());
            paint.anti_alias = true;

            // Solid measurement line (2px, clearly visible)
            let mut pb = PathBuilder::new();
            pb.move_to(start.x, start.y);
            pb.line_to(end.x, end.y);
            if let Some(path) = pb.finish() {
                let stroke = Stroke {
                    width: 2.0,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, ts, None);
            }

            // Perpendicular end caps (crossbars at each endpoint, like a ruler)
            let dx = end.x - start.x;
            let dy = end.y - start.y;
            let len = (dx * dx + dy * dy).sqrt();
            if len > 0.1 {
                let px = -dy / len * 7.0;
                let py = dx / len * 7.0;
                for pt in [start, end] {
                    let mut pb = PathBuilder::new();
                    pb.move_to(pt.x + px, pt.y + py);
                    pb.line_to(pt.x - px, pt.y - py);
                    if let Some(path) = pb.finish() {
                        let stroke = Stroke {
                            width: 2.0,
                            ..Stroke::default()
                        };
                        pixmap.stroke_path(&path, &paint, &stroke, ts, None);
                    }
                }
            }

            // Endpoint dots (small filled circles for extra visibility)
            for pt in [start, end] {
                let r = 3.0;
                let k: f32 = 0.5522848;
                let mut pb = PathBuilder::new();
                pb.move_to(pt.x + r, pt.y);
                pb.cubic_to(
                    pt.x + r,
                    pt.y + r * k,
                    pt.x + r * k,
                    pt.y + r,
                    pt.x,
                    pt.y + r,
                );
                pb.cubic_to(
                    pt.x - r * k,
                    pt.y + r,
                    pt.x - r,
                    pt.y + r * k,
                    pt.x - r,
                    pt.y,
                );
                pb.cubic_to(
                    pt.x - r,
                    pt.y - r * k,
                    pt.x - r * k,
                    pt.y - r,
                    pt.x,
                    pt.y - r,
                );
                pb.cubic_to(
                    pt.x + r * k,
                    pt.y - r,
                    pt.x + r,
                    pt.y - r * k,
                    pt.x + r,
                    pt.y,
                );
                pb.close();
                if let Some(path) = pb.finish() {
                    pixmap.fill_path(&path, &paint, tiny_skia::FillRule::Winding, ts, None);
                }
            }

            // Distance label at midpoint
            let dx = end.x - start.x;
            let dy = end.y - start.y;
            let distance = (dx * dx + dy * dy).sqrt();
            let label = format!("{:.0} px", distance);
            let mid_x = (start.x + end.x) / 2.0;
            let mid_y = (start.y + end.y) / 2.0;

            // Offset label slightly above the line
            let label_y = mid_y - 12.0;

            // Background pill for readability
            let font_size = 12.0;
            let label_w = label.len() as f32 * font_size * 0.6 + 8.0;
            let label_h = font_size + 6.0;
            let pill_x = mid_x - label_w / 2.0;
            let pill_y = label_y - 2.0;

            // Draw background pill
            if let Some(pill) = tiny_skia::Rect::from_xywh(pill_x, pill_y, label_w, label_h) {
                let mut bg = Paint::default();
                bg.set_color(crate::theme::skia(crate::theme::bg_1(), 0.85));
                bg.anti_alias = false;
                pixmap.fill_rect(pill, &bg, ts, None);
            }

            // Draw text
            render_text_viewed(
                pixmap,
                view,
                &Point::new(pill_x + 4.0, pill_y + 2.0),
                &label,
                &crate::theme::gcolor(crate::theme::text_normal(), 1.0),
                font_size,
            );
        }
    }
}

/// Set every window pixel that shows anything of image pixels `x0..x1` by
/// `y0..y1` (far edges exclusive, see `View::covering`) to the opaque
/// colour `rgb`, replacing what is there. A Redact box and a Pixelate cell
/// are drawn this way, so at any zoom nothing under them shows through,
/// not even averaged into a neighbour, and a box narrower than a window
/// pixel still shows. At 1:1 (an export) that is exactly the box.
fn fill_pixels(
    pixmap: &mut Pixmap,
    view: View,
    (x0, y0, x1, y1): (i64, i64, i64, i64),
    rgb: [u8; 3],
) {
    let (pw, ph) = (pixmap.width() as i64, pixmap.height() as i64);
    let (wx0, wy0, wx1, wy1) = view.covering(x0, y0, x1, y1);
    let (wx0, wx1) = (wx0.clamp(0, pw) as usize, wx1.clamp(0, pw) as usize);
    let (wy0, wy1) = (wy0.clamp(0, ph) as usize, wy1.clamp(0, ph) as usize);
    if wx1 <= wx0 || wy1 <= wy0 {
        return;
    }
    let stride = pw as usize * 4;
    let pixel = [rgb[0], rgb[1], rgb[2], 255];
    let data = pixmap.data_mut();
    for y in wy0..wy1 {
        for px in data[y * stride + wx0 * 4..y * stride + wx1 * 4]
            .as_chunks_mut::<4>()
            .0
        {
            *px = pixel;
        }
    }
}

/// Measure the rendered width of text using the fonts' advance metrics —
/// matches exactly what `render_text_annotation` produces. For text with
/// several lines this is the width of the longest.
pub fn measure_text_width(text: &str, font_size: f32) -> f32 {
    text.split('\n')
        .map(|line| {
            line.chars()
                .map(|ch| crate::font::metrics(ch, font_size).advance_width)
                .sum::<f32>()
        })
        .fold(0.0, f32::max)
}

/// Measure the height of one line (ascent + descent) at a size.
pub fn measure_text_height(font_size: f32) -> f32 {
    crate::font::text_height(font_size)
}

/// Distance from the top of one line to the top of the next.
pub fn text_line_height(font_size: f32) -> f32 {
    crate::font::line_height(font_size)
}

/// Width and height of a block of text, which may have several lines.
pub fn measure_text_block(text: &str, font_size: f32) -> (f32, f32) {
    let lines = text.split('\n').count().max(1);
    (
        measure_text_width(text, font_size),
        (lines - 1) as f32 * text_line_height(font_size) + measure_text_height(font_size),
    )
}

/// Rasterize text onto a pixmap using fontdue. `position` is the top-left
/// of the first line; a `\n` starts the next line below it.
pub fn render_text_annotation(
    pixmap: &mut Pixmap,
    position: &Point,
    text: &str,
    color: &Color,
    font_size: f32,
) {
    render_text_viewed(pixmap, View::IDENTITY, position, text, color, font_size);
}

/// `render_text_annotation` for text at an image position, seen through
/// `view`: each line where the view puts it, at the size the view makes
/// it. The glyphs are drawn at that size, not drawn small and enlarged, so
/// zoomed in they stay sharp.
fn render_text_viewed(
    pixmap: &mut Pixmap,
    view: View,
    position: &Point,
    text: &str,
    color: &Color,
    font_size: f32,
) {
    let line_height = text_line_height(font_size);
    let size = font_size * view.zoom;
    for (i, line) in text.split('\n').enumerate() {
        let top = view.to_window(Point::new(position.x, position.y + i as f32 * line_height));
        render_text_line(pixmap, &top, line, color, size);
    }
}

/// One line of `render_text_annotation`.
fn render_text_line(
    pixmap: &mut Pixmap,
    position: &Point,
    text: &str,
    color: &Color,
    font_size: f32,
) {
    let pw = pixmap.width() as i32;
    let ph = pixmap.height() as i32;
    // Not a glyph of a line this far above or below lands in the pixmap
    // (zoomed in, most of a long text is off the window).
    let off = position.y - font_size > ph as f32 || position.y + font_size * 2.0 < 0.0;
    if font_size.is_nan() || font_size <= 0.0 || off {
        return;
    }

    let sr = (color.r * 255.0 + 0.5) as u8;
    let sg = (color.g * 255.0 + 0.5) as u8;
    let sb = (color.b * 255.0 + 0.5) as u8;
    let sa = color.a;

    let mut cursor_x = position.x;
    // Treat the position as the TOP of the text line.
    // Compute baseline from font metrics: baseline = top + ascent
    let baseline_y = position.y + crate::font::ascent(font_size);

    let pixels = pixmap.data_mut();

    for ch in text.chars() {
        // A glyph wholly off the pixmap isn't rasterized: zoomed in, one
        // can be hundreds of pixels across.
        let m = crate::font::metrics(ch, font_size);
        let left = cursor_x.round() as i32 + m.xmin;
        let top = baseline_y.round() as i32 - m.height as i32 - m.ymin;
        let (right, bottom) = (left + m.width as i32, top + m.height as i32);
        if right < -1 || bottom < -1 || left > pw + 1 || top > ph + 1 {
            cursor_x += m.advance_width;
            continue;
        }
        let (metrics, bitmap) = crate::font::rasterize(ch, font_size);
        if metrics.width == 0 || metrics.height == 0 {
            cursor_x += metrics.advance_width;
            continue;
        }

        // fontdue: ymin is the distance from baseline to the bottom of the glyph bitmap
        // glyph top = baseline - (height + ymin) ... but we use the standard formula:
        // glyph_y = baseline - glyph_top_offset, where glyph_top_offset = height + ymin
        let glyph_x = cursor_x.round() as i32 + metrics.xmin;
        let glyph_y = baseline_y.round() as i32 - metrics.height as i32 - metrics.ymin;

        for row in 0..metrics.height {
            for col in 0..metrics.width {
                let px_x = glyph_x + col as i32;
                let px_y = glyph_y + row as i32;

                if px_x < 0 || px_x >= pw || px_y < 0 || px_y >= ph {
                    continue;
                }

                let coverage = bitmap[row * metrics.width + col] as f32 / 255.0;
                let alpha = coverage * sa;
                if alpha < 1.0 / 255.0 {
                    continue;
                }

                let idx = ((px_y as u32 * pw as u32 + px_x as u32) * 4) as usize;

                // Alpha-blend: source (straight) over destination (premultiplied).
                // Keep everything in f32 to avoid precision loss at low alpha.
                let src_r_f = sr as f32 * alpha;
                let src_g_f = sg as f32 * alpha;
                let src_b_f = sb as f32 * alpha;
                let src_a_f = alpha * 255.0;

                let inv_alpha = 1.0 - alpha;
                let out_r = src_r_f + pixels[idx] as f32 * inv_alpha;
                let out_g = src_g_f + pixels[idx + 1] as f32 * inv_alpha;
                let out_b = src_b_f + pixels[idx + 2] as f32 * inv_alpha;
                let out_a = src_a_f + pixels[idx + 3] as f32 * inv_alpha;

                pixels[idx] = (out_r + 0.5).min(255.0) as u8;
                pixels[idx + 1] = (out_g + 0.5).min(255.0) as u8;
                pixels[idx + 2] = (out_b + 0.5).min(255.0) as u8;
                pixels[idx + 3] = (out_a + 0.5).min(255.0) as u8;
            }
        }

        cursor_x += metrics.advance_width;
    }
}

/// Distance from a point to a line segment.
fn point_to_segment_distance(point: &Point, a: &Point, b: &Point) -> f32 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len_sq = dx * dx + dy * dy;
    if len_sq < 0.001 {
        return ((point.x - a.x).powi(2) + (point.y - a.y).powi(2)).sqrt();
    }
    let t = ((point.x - a.x) * dx + (point.y - a.y) * dy) / len_sq;
    let t = t.clamp(0.0, 1.0);
    let proj_x = a.x + t * dx;
    let proj_y = a.y + t * dy;
    ((point.x - proj_x).powi(2) + (point.y - proj_y).powi(2)).sqrt()
}

/// Test if a point is close enough to an annotation to "hit" it.
/// Returns true if the point is within `threshold` pixels of the annotation.
pub fn hit_test_annotation(annotation: &Annotation, point: &Point, threshold: f32) -> bool {
    match annotation {
        Annotation::Arrow {
            start,
            end,
            thickness,
            ..
        }
        | Annotation::Line {
            start,
            end,
            thickness,
            ..
        } => point_to_segment_distance(point, start, end) < threshold + thickness / 2.0,
        Annotation::Measurement { start, end, .. } => {
            point_to_segment_distance(point, start, end) < threshold + 1.0
        }
        Annotation::Rectangle {
            top_left,
            size,
            style,
            ..
        }
        | Annotation::RoundedRect {
            top_left,
            size,
            style,
            ..
        } => {
            let r = tiny_skia::Rect::from_xywh(top_left.x, top_left.y, size.width, size.height);
            if let Some(r) = r {
                // A filled box can be picked up anywhere on it.
                if *style == ShapeStyle::Filled
                    && point.x >= r.left()
                    && point.x <= r.right()
                    && point.y >= r.top()
                    && point.y <= r.bottom()
                {
                    return true;
                }
                let near_left = (point.x - r.left()).abs() < threshold
                    && point.y >= r.top() - threshold
                    && point.y <= r.bottom() + threshold;
                let near_right = (point.x - r.right()).abs() < threshold
                    && point.y >= r.top() - threshold
                    && point.y <= r.bottom() + threshold;
                let near_top = (point.y - r.top()).abs() < threshold
                    && point.x >= r.left() - threshold
                    && point.x <= r.right() + threshold;
                let near_bottom = (point.y - r.bottom()).abs() < threshold
                    && point.x >= r.left() - threshold
                    && point.x <= r.right() + threshold;
                near_left || near_right || near_top || near_bottom
            } else {
                false
            }
        }
        Annotation::Ellipse {
            center,
            radius_x,
            radius_y,
            thickness,
            style,
            ..
        } => {
            if *radius_x < 0.001 || *radius_y < 0.001 {
                return false;
            }
            let nx = (point.x - center.x) / radius_x;
            let ny = (point.y - center.y) / radius_y;
            let dist = (nx * nx + ny * ny).sqrt();
            if *style == ShapeStyle::Filled && dist <= 1.0 {
                return true;
            }
            (dist - 1.0).abs()
                < threshold / radius_x.min(*radius_y) + thickness / (2.0 * radius_x.min(*radius_y))
        }
        Annotation::Highlight { top_left, size, .. }
        | Annotation::Pixelate { top_left, size, .. }
        | Annotation::Redact { top_left, size, .. }
        | Annotation::Spotlight { top_left, size } => {
            point.x >= top_left.x
                && point.x <= top_left.x + size.width
                && point.y >= top_left.y
                && point.y <= top_left.y + size.height
        }
        Annotation::Pencil {
            points, thickness, ..
        } => points.windows(2).any(|seg| {
            point_to_segment_distance(point, &seg[0], &seg[1]) < threshold + thickness / 2.0
        }),
        Annotation::Text {
            position,
            font_size,
            text,
            ..
        } => {
            let (text_width, text_height) = measure_text_block(text, *font_size);
            point.x >= position.x - threshold
                && point.x <= position.x + text_width + threshold
                && point.y >= position.y - threshold
                && point.y <= position.y + text_height + threshold
        }
        Annotation::StepMarker { position, size, .. } => {
            let dx = point.x - position.x;
            let dy = point.y - position.y;
            (dx * dx + dy * dy).sqrt() < size / 2.0 + threshold
        }
    }
}

/// Move an annotation by (dx, dy).
pub fn move_annotation(annotation: &mut Annotation, dx: f32, dy: f32) {
    match annotation {
        Annotation::Arrow { start, end, .. }
        | Annotation::Line { start, end, .. }
        | Annotation::Measurement { start, end, .. } => {
            start.x += dx;
            start.y += dy;
            end.x += dx;
            end.y += dy;
        }
        Annotation::Rectangle { top_left, .. }
        | Annotation::RoundedRect { top_left, .. }
        | Annotation::Highlight { top_left, .. }
        | Annotation::Pixelate { top_left, .. }
        | Annotation::Redact { top_left, .. }
        | Annotation::Spotlight { top_left, .. } => {
            top_left.x += dx;
            top_left.y += dy;
        }
        Annotation::Ellipse { center, .. } => {
            center.x += dx;
            center.y += dy;
        }
        Annotation::Pencil { points, .. } => {
            for p in points.iter_mut() {
                p.x += dx;
                p.y += dy;
            }
        }
        Annotation::Text { position, .. } | Annotation::StepMarker { position, .. } => {
            position.x += dx;
            position.y += dy;
        }
    }
}

/// Scale an annotation about the origin by `s`: positions, sizes, line
/// widths and text together, as when the image under it is scaled.
pub fn scale_annotation(annotation: &mut Annotation, s: f32) {
    if (s - 1.0).abs() < f32::EPSILON || s <= 0.0 {
        return;
    }
    let p = |p: &mut Point| {
        p.x *= s;
        p.y *= s;
    };
    let width = |t: &mut f32| *t = (*t * s).max(1.0);
    match annotation {
        Annotation::Arrow {
            start,
            end,
            thickness,
            ..
        }
        | Annotation::Line {
            start,
            end,
            thickness,
            ..
        } => {
            p(start);
            p(end);
            width(thickness);
        }
        Annotation::Measurement { start, end, .. } => {
            p(start);
            p(end);
        }
        Annotation::Rectangle {
            top_left,
            size,
            thickness,
            ..
        } => {
            p(top_left);
            size.width *= s;
            size.height *= s;
            width(thickness);
        }
        Annotation::RoundedRect {
            top_left,
            size,
            thickness,
            radius,
            ..
        } => {
            p(top_left);
            size.width *= s;
            size.height *= s;
            *radius *= s;
            width(thickness);
        }
        Annotation::Highlight { top_left, size, .. }
        | Annotation::Redact { top_left, size, .. }
        | Annotation::Spotlight { top_left, size } => {
            p(top_left);
            size.width *= s;
            size.height *= s;
        }
        Annotation::Pixelate {
            top_left,
            size,
            block_size,
        } => {
            p(top_left);
            size.width *= s;
            size.height *= s;
            *block_size = ((*block_size as f32 * s).round() as u8).max(1);
        }
        Annotation::Ellipse {
            center,
            radius_x,
            radius_y,
            thickness,
            ..
        } => {
            p(center);
            *radius_x *= s;
            *radius_y *= s;
            width(thickness);
        }
        Annotation::Pencil {
            points, thickness, ..
        } => {
            points.iter_mut().for_each(p);
            width(thickness);
        }
        Annotation::Text {
            position,
            font_size,
            ..
        } => {
            p(position);
            *font_size = (*font_size * s).max(6.0);
        }
        Annotation::StepMarker { position, size, .. } => {
            p(position);
            *size = (*size * s).max(8.0);
        }
    }
}

/// Update the color of an annotation.
pub fn recolor_annotation(annotation: &mut Annotation, new_color: Color) {
    match annotation {
        Annotation::Arrow { color, .. }
        | Annotation::Rectangle { color, .. }
        | Annotation::RoundedRect { color, .. }
        | Annotation::Ellipse { color, .. }
        | Annotation::Line { color, .. }
        | Annotation::Pencil { color, .. }
        | Annotation::Highlight { color, .. }
        | Annotation::Text { color, .. }
        | Annotation::StepMarker { color, .. }
        | Annotation::Redact { color, .. }
        | Annotation::Measurement { color, .. } => {
            *color = new_color;
        }
        Annotation::Pixelate { .. } | Annotation::Spotlight { .. } => {} // no color
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResizeHandle {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Resize an annotation by dragging a corner handle to a new position.
pub fn resize_annotation(annotation: &mut Annotation, handle: ResizeHandle, new_pos: Point) {
    if let Some((bx, by, bw, bh)) = annotation_bounding_box(annotation) {
        // Compute the new bounding box based on which corner was dragged
        let (new_x, new_y, new_w, new_h) = match handle {
            ResizeHandle::TopLeft => {
                let new_w = (bx + bw) - new_pos.x;
                let new_h = (by + bh) - new_pos.y;
                (new_pos.x, new_pos.y, new_w, new_h)
            }
            ResizeHandle::TopRight => {
                let new_w = new_pos.x - bx;
                let new_h = (by + bh) - new_pos.y;
                (bx, new_pos.y, new_w, new_h)
            }
            ResizeHandle::BottomLeft => {
                let new_w = (bx + bw) - new_pos.x;
                let new_h = new_pos.y - by;
                (new_pos.x, by, new_w, new_h)
            }
            ResizeHandle::BottomRight => {
                let new_w = new_pos.x - bx;
                let new_h = new_pos.y - by;
                (bx, by, new_w, new_h)
            }
        };

        // Don't allow negative/zero size
        if new_w < 4.0 || new_h < 4.0 {
            return;
        }

        // Guard against degenerate bounding box (division by zero)
        if bw < 0.001 || bh < 0.001 {
            return;
        }

        // Scale the annotation to fit the new bounding box
        let sx = new_w / bw;
        let sy = new_h / bh;

        // Apply transform based on annotation type
        match annotation {
            Annotation::Arrow { start, end, .. }
            | Annotation::Line { start, end, .. }
            | Annotation::Measurement { start, end, .. } => {
                start.x = new_x + (start.x - bx) * sx;
                start.y = new_y + (start.y - by) * sy;
                end.x = new_x + (end.x - bx) * sx;
                end.y = new_y + (end.y - by) * sy;
            }
            Annotation::Rectangle { top_left, size, .. }
            | Annotation::RoundedRect { top_left, size, .. }
            | Annotation::Highlight { top_left, size, .. }
            | Annotation::Pixelate { top_left, size, .. }
            | Annotation::Redact { top_left, size, .. }
            | Annotation::Spotlight { top_left, size } => {
                top_left.x = new_x;
                top_left.y = new_y;
                size.width = new_w;
                size.height = new_h;
            }
            Annotation::Ellipse {
                center,
                radius_x,
                radius_y,
                ..
            } => {
                *center = Point::new(new_x + new_w / 2.0, new_y + new_h / 2.0);
                *radius_x = new_w / 2.0;
                *radius_y = new_h / 2.0;
            }
            Annotation::Pencil { points, .. } => {
                for p in points.iter_mut() {
                    p.x = new_x + (p.x - bx) * sx;
                    p.y = new_y + (p.y - by) * sy;
                }
            }
            Annotation::Text {
                position,
                font_size,
                ..
            } => {
                position.x = new_x;
                position.y = new_y;
                *font_size *= sy; // scale font size vertically
            }
            Annotation::StepMarker { position, size, .. } => {
                *position = Point::new(new_x + new_w / 2.0, new_y + new_h / 2.0);
                *size = new_w.min(new_h);
            }
        }
    }
}

/// Everywhere an annotation can put a pixel, as (x, y, w, h): its bounding
/// box and whatever sticks out of it (the stroke, an arrowhead, a
/// measurement's label). It errs on the large side; the overlay uses it to
/// know which part of a frame to redraw. `None` for a Spotlight, which
/// changes the whole image.
pub fn annotation_reach(annotation: &Annotation) -> Option<(f32, f32, f32, f32)> {
    let grow =
        |(x, y, w, h): (f32, f32, f32, f32), by: f32| (x - by, y - by, w + by * 2.0, h + by * 2.0);
    let span = |a: &Point, b: &Point| {
        (
            a.x.min(b.x),
            a.y.min(b.y),
            (a.x - b.x).abs(),
            (a.y - b.y).abs(),
        )
    };
    Some(match annotation {
        Annotation::Spotlight { .. } => return None,
        // The head's corners are within four stroke widths of the tip.
        Annotation::Arrow {
            start,
            end,
            thickness,
            ..
        } => grow(span(start, end), 4.0 * thickness + 2.0),
        Annotation::Line {
            start,
            end,
            thickness,
            ..
        } => grow(span(start, end), thickness + 2.0),
        Annotation::Rectangle {
            top_left,
            size,
            thickness,
            ..
        }
        | Annotation::RoundedRect {
            top_left,
            size,
            thickness,
            ..
        } => grow(
            (top_left.x, top_left.y, size.width, size.height),
            thickness + 2.0,
        ),
        Annotation::Ellipse {
            center,
            radius_x,
            radius_y,
            thickness,
            ..
        } => grow(
            (
                center.x - radius_x,
                center.y - radius_y,
                radius_x * 2.0,
                radius_y * 2.0,
            ),
            thickness + 2.0,
        ),
        Annotation::Pencil {
            points, thickness, ..
        } => {
            let first = points.first()?;
            let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x, first.y);
            for p in points {
                x0 = x0.min(p.x);
                y0 = y0.min(p.y);
                x1 = x1.max(p.x);
                y1 = y1.max(p.y);
            }
            // A sharp turn in the stroke has a mitred point up to two
            // stroke widths long.
            grow((x0, y0, x1 - x0, y1 - y0), 2.0 * thickness + 2.0)
        }
        Annotation::Text {
            position,
            text,
            font_size,
            ..
        } => {
            let (w, h) = measure_text_block(text, *font_size);
            grow((position.x, position.y, w, h), font_size * 0.5 + 3.0)
        }
        Annotation::Highlight { top_left, size, .. }
        | Annotation::Pixelate { top_left, size, .. }
        | Annotation::Redact { top_left, size, .. } => {
            grow((top_left.x, top_left.y, size.width, size.height), 2.0)
        }
        Annotation::StepMarker { position, size, .. } => grow(
            (
                position.x - size / 2.0,
                position.y - size / 2.0,
                *size,
                *size,
            ),
            3.0,
        ),
        Annotation::Measurement { start, end, .. } => {
            // The end caps reach seven pixels either side of the line, and
            // the distance label sits above its middle.
            let (x, y, w, h) = grow(span(start, end), 9.0);
            let (mid_x, mid_y) = ((start.x + end.x) / 2.0, (start.y + end.y) / 2.0);
            let (lx0, ly0, lx1, ly1) = (mid_x - 80.0, mid_y - 20.0, mid_x + 80.0, mid_y + 12.0);
            let (x0, y0) = (x.min(lx0), y.min(ly0));
            ((x0), (y0), (x + w).max(lx1) - x0, (y + h).max(ly1) - y0)
        }
    })
}

/// Compute the bounding box of an annotation as (x, y, w, h).
pub fn annotation_bounding_box(annotation: &Annotation) -> Option<(f32, f32, f32, f32)> {
    match annotation {
        Annotation::Arrow {
            start,
            end,
            thickness,
            ..
        }
        | Annotation::Line {
            start,
            end,
            thickness,
            ..
        } => {
            let min_x = start.x.min(end.x) - thickness / 2.0;
            let min_y = start.y.min(end.y) - thickness / 2.0;
            let max_x = start.x.max(end.x) + thickness / 2.0;
            let max_y = start.y.max(end.y) + thickness / 2.0;
            Some((min_x, min_y, max_x - min_x, max_y - min_y))
        }
        Annotation::Measurement { start, end, .. } => {
            let pad = 3.0; // endpoint circle radius
            let min_x = start.x.min(end.x) - pad;
            let min_y = start.y.min(end.y) - pad;
            let max_x = start.x.max(end.x) + pad;
            let max_y = start.y.max(end.y) + pad;
            Some((min_x, min_y, max_x - min_x, max_y - min_y))
        }
        Annotation::Rectangle { top_left, size, .. }
        | Annotation::RoundedRect { top_left, size, .. } => {
            Some((top_left.x, top_left.y, size.width, size.height))
        }
        Annotation::Ellipse {
            center,
            radius_x,
            radius_y,
            ..
        } => Some((
            center.x - radius_x,
            center.y - radius_y,
            radius_x * 2.0,
            radius_y * 2.0,
        )),
        Annotation::Highlight { top_left, size, .. }
        | Annotation::Pixelate { top_left, size, .. }
        | Annotation::Redact { top_left, size, .. }
        | Annotation::Spotlight { top_left, size } => {
            Some((top_left.x, top_left.y, size.width, size.height))
        }
        Annotation::Pencil {
            points, thickness, ..
        } => {
            if points.is_empty() {
                return None;
            }
            let mut min_x = f32::MAX;
            let mut min_y = f32::MAX;
            let mut max_x = f32::MIN;
            let mut max_y = f32::MIN;
            for p in points {
                min_x = min_x.min(p.x);
                min_y = min_y.min(p.y);
                max_x = max_x.max(p.x);
                max_y = max_y.max(p.y);
            }
            let half = thickness / 2.0;
            Some((
                min_x - half,
                min_y - half,
                max_x - min_x + *thickness,
                max_y - min_y + *thickness,
            ))
        }
        Annotation::Text {
            position,
            font_size,
            text,
            ..
        } => {
            let (text_width, text_height) = measure_text_block(text, *font_size);
            Some((position.x, position.y, text_width, text_height))
        }
        Annotation::StepMarker { position, size, .. } => {
            let half = size / 2.0;
            Some((position.x - half, position.y - half, *size, *size))
        }
    }
}
