//! Living screenshots, second half: taking a marked-up capture again on a
//! screen that has changed, with its marks moved to where their UI elements
//! went.
//!
//! A capture kept with anchors (see `anchors`) knows the elements its marks
//! point at, the windows they were in, and where the capture was relative
//! to the window that held most of it. A retake finds those windows again
//! on the screen as it is now, reads their elements afresh, and places the
//! marks: a mark with an anchor follows its element; the rest move with the
//! region. Everything here is pure, over the stored snapshot and the fresh
//! one, so tests feed it made-up trees.
//!
//! Nothing is guessed:
//! * a window is found by its program's file name and its class: the one
//!   at the stored position, or else the only one. Two or more, none of
//!   them where it was, are "several windows";
//! * an element is found by its path from its window, its control type and,
//!   where they were kept, its name and AutomationId. Where its path has
//!   changed (a row added above it), one with the same kinds of ancestors
//!   and the same name is it; two such are "matches twice";
//! * a change of DPI scales the region and the marks by the ratio of the
//!   window's DPI now to its DPI then.
//!
//! What couldn't be found is listed by mark number, kind and control type,
//! never by name or AutomationId: a command-line run's log can be public.

use crate::anchors::{Element, Rect, Snapshot};
use crate::tools::Annotation;

/// Why a window recorded with a capture couldn't be found on the screen
/// now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowProblem {
    /// No window of that program and class is open.
    NotFound,
    /// Several are, and none of them is where it was.
    Several,
}

impl WindowProblem {
    pub fn describe(self) -> &'static str {
        match self {
            WindowProblem::NotFound => "its window isn't open",
            WindowProblem::Several => "several windows could be it",
        }
    }
}

/// Why a mark's element wasn't found again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lost {
    /// Its window wasn't found.
    Window(WindowProblem),
    /// Nothing in its window is it.
    Missing,
    /// Two or more elements could be it.
    Twice,
}

impl Lost {
    pub fn describe(self) -> &'static str {
        match self {
            Lost::Window(problem) => problem.describe(),
            Lost::Missing => "not found",
            Lost::Twice => "matches more than one element",
        }
    }
}

/// A mark that couldn't follow its element. It moved with the region
/// instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unplaced {
    /// Its number among the capture's marks, from 1.
    pub mark: usize,
    /// What kind of mark it is: "Arrow".
    pub kind: &'static str,
    /// The UI Automation control type of its element.
    pub control_type: i32,
    pub why: Lost,
}

impl Unplaced {
    /// "mark 2 (Arrow on a Button): not found". Never a name.
    pub fn describe(&self) -> String {
        format!(
            "mark {} ({} on {}): {}",
            self.mark,
            self.kind,
            with_article(&control_type_name(self.control_type)),
            self.why.describe()
        )
    }
}

/// Why a capture can't be taken again at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The window the region was in wasn't found.
    Window(WindowProblem),
    /// The region would be partly off the screens.
    OffScreen,
}

impl Refusal {
    pub fn describe(self) -> String {
        match self {
            Refusal::Window(WindowProblem::NotFound) => {
                "the window it was taken from isn't open".to_string()
            }
            Refusal::Window(WindowProblem::Several) => {
                "several windows could be the one it was taken from".to_string()
            }
            Refusal::OffScreen => "its window is partly off the screens".to_string(),
        }
    }
}

/// Where a capture is taken again, and its marks there.
#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    /// The region on the virtual desktop.
    pub region: Rect,
    /// The marks, in the new picture's pixels, in the order they were.
    pub annotations: Vec<Annotation>,
    /// How much bigger the region is than before: the DPI of its window
    /// now over its DPI then; 1 for a region placed on the screen.
    pub scale: f32,
    /// Where each stored window was found, as an index into the fresh
    /// snapshot's windows: `None` for one that wasn't looked for or found.
    pub windows: Vec<Option<usize>>,
    /// The window the region is placed by, as an index into the fresh
    /// snapshot's windows.
    pub region_window: Option<usize>,
    /// Marks that couldn't follow their element, in order.
    pub unplaced: Vec<Unplaced>,
    /// How many marks followed their element.
    pub followed: usize,
}

/// Where the stored window `window` is on the screen now, as an index into
/// `fresh.windows`: of the windows of its program and class, the one whose
/// frame's corner is where it was, or the only one. The program's file
/// name is compared without regard to case.
pub fn find_window(
    stored: &Snapshot,
    window: usize,
    fresh: &Snapshot,
) -> Result<usize, WindowProblem> {
    let Some(was) = stored.windows.get(window) else {
        return Err(WindowProblem::NotFound);
    };
    let Some(identity) = &was.identity else {
        return Err(WindowProblem::NotFound);
    };
    let candidates: Vec<usize> = fresh
        .windows
        .iter()
        .enumerate()
        .filter(|(_, w)| {
            w.identity.as_ref().is_some_and(|id| {
                id.process.eq_ignore_ascii_case(&identity.process) && id.class == identity.class
            })
        })
        .map(|(i, _)| i)
        .collect();
    // Where it was on the desktop.
    let (x, y) = (
        was.frame.x.saturating_add(stored.origin.0),
        was.frame.y.saturating_add(stored.origin.1),
    );
    let fresh_corner = |i: usize| {
        let f = fresh.windows[i].frame;
        (
            f.x.saturating_add(fresh.origin.0),
            f.y.saturating_add(fresh.origin.1),
        )
    };
    let in_place: Vec<usize> = candidates
        .iter()
        .copied()
        .filter(|&i| fresh_corner(i) == (x, y))
        .collect();
    match (in_place.as_slice(), candidates.as_slice()) {
        ([one], _) | ([], [one]) => Ok(*one),
        (_, []) => Err(WindowProblem::NotFound),
        _ => Err(WindowProblem::Several),
    }
}

/// Whether `fresh` has every name `stored` kept.
fn names_match(stored: &Element, fresh: &Element) -> bool {
    let same = |a: &Option<crate::anchors::Private>, b: &Option<crate::anchors::Private>| {
        a.as_ref().is_none_or(|a| b.as_ref() == Some(a))
    };
    same(&stored.name, &fresh.name) && same(&stored.automation_id, &fresh.automation_id)
}

/// Whether a kept name or AutomationId can tell the element apart.
fn named(e: &Element) -> bool {
    let some = |p: &Option<crate::anchors::Private>| p.as_ref().is_some_and(|p| !p.is_empty());
    some(&e.name) || some(&e.automation_id)
}

/// The control types along a path, without the places among siblings.
fn shape(e: &Element) -> impl Iterator<Item = i32> + '_ {
    e.path.iter().map(|s| s.control_type)
}

/// The element of window `window` in `fresh` that is `stored` again: by
/// its path, control type and the names it kept; or, where nothing has
/// that path any more, by the kinds of its ancestors and its names, if it
/// kept any. One that is offscreen now is not it.
pub fn find_element(stored: &Element, fresh: &Snapshot, window: usize) -> Result<usize, Lost> {
    let alike = |e: &&Element| {
        e.window == window
            && !e.offscreen
            && e.control_type == stored.control_type
            && names_match(stored, e)
    };
    let one = |found: Vec<usize>| match found.as_slice() {
        [one] => Ok(*one),
        [] => Err(Lost::Missing),
        _ => Err(Lost::Twice),
    };
    let exact: Vec<usize> = fresh
        .elements
        .iter()
        .enumerate()
        .filter(|(_, e)| alike(e) && e.path == stored.path)
        .map(|(i, _)| i)
        .collect();
    if !exact.is_empty() || !named(stored) {
        return one(exact);
    }
    let moved: Vec<usize> = fresh
        .elements
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            alike(e) && e.path.len() == stored.path.len() && shape(e).eq(shape(stored))
        })
        .map(|(i, _)| i)
        .collect();
    one(moved)
}

/// The DPI of a fresh window over its DPI then; 1 when either is unknown.
fn dpi_ratio(stored: &Snapshot, window: usize, fresh: &Snapshot, found: usize) -> f32 {
    let then = stored.windows[window]
        .identity
        .as_ref()
        .map_or(0, |i| i.dpi);
    let now = fresh.windows[found].identity.as_ref().map_or(0, |i| i.dpi);
    if then == 0 || now == 0 {
        1.0
    } else {
        now as f32 / then as f32
    }
}

/// Take a capture again: where its region is on the screen now, and its
/// marks there.
///
/// `width` x `height` is the stored image, `annotations` its marks and
/// `stored` the anchors kept with it, in its pixels. `fresh` is a walk of
/// the screen as it is now, in virtual-desktop pixels, and `desktop` the
/// part of the desktop the screens cover. The region is found by the
/// window that held most of it (`Snapshot::region`), or is the same part of
/// the screen. Each mark with an anchor follows its element, scaled with
/// the element's bounds; every other mark, and one whose element isn't
/// found, moves and scales with the region.
pub fn place(
    width: u32,
    height: u32,
    annotations: &[Annotation],
    stored: &Snapshot,
    fresh: &Snapshot,
    desktop: Rect,
) -> Result<Placement, Refusal> {
    let mut windows: Vec<Option<Result<usize, WindowProblem>>> = vec![None; stored.windows.len()];
    let mut locate = |w: usize| -> Result<usize, WindowProblem> {
        match windows.get(w) {
            Some(Some(found)) => *found,
            Some(None) => {
                let found = find_window(stored, w, fresh);
                windows[w] = Some(found);
                found
            }
            None => Err(WindowProblem::NotFound),
        }
    };

    let region = stored.region(width, height);
    let (region_rect, scale, region_window) = match region.window {
        Some(w) => {
            let found = locate(w).map_err(Refusal::Window)?;
            let scale = dpi_ratio(stored, w, fresh, found);
            let frame = fresh.windows[found]
                .frame
                .moved(fresh.origin.0, fresh.origin.1);
            let r = region.rect;
            let at = |v: i32| (v as f32 * scale).round() as i32;
            (
                Rect::new(
                    frame.x.saturating_add(at(r.x)),
                    frame.y.saturating_add(at(r.y)),
                    at(r.width).max(1),
                    at(r.height).max(1),
                ),
                scale,
                Some(found),
            )
        }
        None => (region.rect, 1.0, None),
    };
    if region_rect.is_empty() || !desktop.contains_rect(&region_rect) {
        return Err(Refusal::OffScreen);
    }

    let anchored = stored.resolve(annotations);
    let mut placed = Vec::with_capacity(annotations.len());
    let mut unplaced = Vec::new();
    let mut followed = 0;
    for (i, (annotation, anchor)) in annotations.iter().zip(anchored).enumerate() {
        let mut with_region = annotation.clone();
        crate::tools::scale_annotation(&mut with_region, scale);
        let Some(e) = anchor.map(|a| &stored.elements[a]) else {
            placed.push(with_region);
            continue;
        };
        let found = locate(e.window)
            .map_err(Lost::Window)
            .and_then(|w| find_element(e, fresh, w));
        match found {
            Ok(f) => {
                let to = fresh.elements[f]
                    .bounds
                    .moved(fresh.origin.0, fresh.origin.1)
                    .moved(-region_rect.x, -region_rect.y);
                placed.push(follow(annotation, scale, e.bounds, to));
                followed += 1;
            }
            Err(why) => {
                unplaced.push(Unplaced {
                    mark: i + 1,
                    kind: kind_name(annotation),
                    control_type: e.control_type,
                    why,
                });
                placed.push(with_region);
            }
        }
    }
    Ok(Placement {
        region: region_rect,
        annotations: placed,
        scale,
        windows: windows
            .into_iter()
            .map(|w| w.and_then(Result::ok))
            .collect(),
        region_window,
        unplaced,
        followed,
    })
}

/// Where a point of an element's old bounds `from` is in its new bounds
/// `to`: at the same fraction across and down.
fn map_point(x: f32, y: f32, from: Rect, to: Rect) -> (f32, f32) {
    let across = |v: f32, a: i32, aw: i32, b: i32, bw: i32| {
        if aw <= 0 {
            b as f32 + (v - a as f32)
        } else {
            b as f32 + (v - a as f32) * bw as f32 / aw as f32
        }
    };
    (
        across(x, from.x, from.width, to.x, to.width),
        across(y, from.y, from.height, to.y, to.height),
    )
}

/// A mark anchored to an element whose bounds were `from` and are `to`
/// now. An arrow and a step marker keep their shape, scaled with the
/// region, and are moved so the head or centre is on the same spot of the
/// element. A rectangle, ellipse or highlight is fitted to the element's
/// new bounds as it fitted the old.
fn follow(annotation: &Annotation, scale: f32, from: Rect, to: Rect) -> Annotation {
    let mut a = annotation.clone();
    let shift = |a: &mut Annotation, (ox, oy): (f32, f32)| {
        let (nx, ny) = map_point(ox, oy, from, to);
        crate::tools::scale_annotation(a, scale);
        let (sx, sy) = (ox * scale, oy * scale);
        crate::tools::move_annotation(a, nx - sx, ny - sy);
    };
    let fit = |x: f32, y: f32, w: f32, h: f32| {
        let (x0, y0) = map_point(x, y, from, to);
        let (x1, y1) = map_point(x + w, y + h, from, to);
        (x0, y0, x1 - x0, y1 - y0)
    };
    let widths = |t: &mut f32| *t = (*t * scale).max(1.0);
    match &mut a {
        Annotation::Arrow { end, .. } => {
            let head = (end.x, end.y);
            shift(&mut a, head);
        }
        Annotation::StepMarker { position, .. } => {
            let centre = (position.x, position.y);
            shift(&mut a, centre);
        }
        Annotation::Rectangle {
            top_left,
            size,
            thickness,
            ..
        } => {
            let (x, y, w, h) = fit(top_left.x, top_left.y, size.width, size.height);
            *top_left = crate::geometry::Point::new(x, y);
            *size = crate::geometry::Size::new(w, h);
            widths(thickness);
        }
        Annotation::RoundedRect {
            top_left,
            size,
            thickness,
            radius,
            ..
        } => {
            let (x, y, w, h) = fit(top_left.x, top_left.y, size.width, size.height);
            *top_left = crate::geometry::Point::new(x, y);
            *size = crate::geometry::Size::new(w, h);
            *radius *= scale;
            widths(thickness);
        }
        Annotation::Highlight { top_left, size, .. } => {
            let (x, y, w, h) = fit(top_left.x, top_left.y, size.width, size.height);
            *top_left = crate::geometry::Point::new(x, y);
            *size = crate::geometry::Size::new(w, h);
        }
        Annotation::Ellipse {
            center,
            radius_x,
            radius_y,
            thickness,
            ..
        } => {
            let (x, y, w, h) = fit(
                center.x - *radius_x,
                center.y - *radius_y,
                *radius_x * 2.0,
                *radius_y * 2.0,
            );
            *center = crate::geometry::Point::new(x + w / 2.0, y + h / 2.0);
            *radius_x = w / 2.0;
            *radius_y = h / 2.0;
            widths(thickness);
        }
        // Not anchored (see `anchors`): they move with the region.
        _ => crate::tools::scale_annotation(&mut a, scale),
    }
    a
}

/// What a mark is called in a list of what couldn't be placed.
pub fn kind_name(annotation: &Annotation) -> &'static str {
    match annotation {
        Annotation::Arrow { .. } => "Arrow",
        Annotation::Rectangle { .. } => "Rectangle",
        Annotation::RoundedRect { .. } => "Rounded rectangle",
        Annotation::Ellipse { .. } => "Ellipse",
        Annotation::Line { .. } => "Line",
        Annotation::Pencil { .. } => "Pencil",
        Annotation::Highlight { .. } => "Highlight",
        Annotation::Text { .. } => "Text",
        Annotation::StepMarker { .. } => "Step marker",
        Annotation::Pixelate { .. } => "Pixelate",
        Annotation::Spotlight { .. } => "Spotlight",
        Annotation::Measurement { .. } => "Measurement",
        Annotation::Redact { .. } => "Redact",
    }
}

/// UI Automation's name for a control type id (`UIA_ButtonControlTypeId`
/// is 50000): "Button".
pub fn control_type_name(id: i32) -> String {
    const NAMES: [&str; 41] = [
        "Button",
        "Calendar",
        "CheckBox",
        "ComboBox",
        "Edit",
        "Hyperlink",
        "Image",
        "ListItem",
        "List",
        "Menu",
        "MenuBar",
        "MenuItem",
        "ProgressBar",
        "RadioButton",
        "ScrollBar",
        "Slider",
        "Spinner",
        "StatusBar",
        "Tab",
        "TabItem",
        "Text",
        "ToolBar",
        "ToolTip",
        "Tree",
        "TreeItem",
        "Custom",
        "Group",
        "Thumb",
        "DataGrid",
        "DataItem",
        "Document",
        "SplitButton",
        "Window",
        "Pane",
        "Header",
        "HeaderItem",
        "Table",
        "TitleBar",
        "Separator",
        "SemanticZoom",
        "AppBar",
    ];
    usize::try_from(id - 50000)
        .ok()
        .and_then(|i| NAMES.get(i))
        .map(|n| n.to_string())
        .unwrap_or_else(|| format!("control type {id}"))
}

/// "a Button", "an Edit".
fn with_article(noun: &str) -> String {
    let vowel = noun
        .chars()
        .next()
        .is_some_and(|c| "AEIOUaeiou".contains(c));
    format!("{} {noun}", if vowel { "an" } else { "a" })
}

/// Whether a top-level window of a program other than the capture's is
/// over the region now. `windows` are the windows on screen, front to back,
/// as `(frame, process id)`, the same list as the fresh snapshot's; the
/// capture's own windows are those `placement` found. Only windows in
/// front of the region's window count (any, for a region placed on the
/// screen with no window found): what is behind it doesn't show.
pub fn window_over(placement: &Placement, windows: &[(Rect, u32)]) -> bool {
    let found: Vec<usize> = placement.windows.iter().flatten().copied().collect();
    let ours: Vec<u32> = found
        .iter()
        .filter_map(|&i| windows.get(i).map(|w| w.1))
        .collect();
    let limit = placement
        .region_window
        .or_else(|| found.iter().copied().max())
        .unwrap_or(windows.len());
    windows
        .iter()
        .take(limit)
        .any(|(frame, pid)| !ours.contains(pid) && frame.intersects(&placement.region))
}

/// The windows `window_over` looks at: each one's frame and process id,
/// front to back.
pub fn frames(seen: &[Seen]) -> Vec<(Rect, u32)> {
    seen.iter()
        .map(|s| (rect_of(s.window.rect), s.window.pid))
        .collect()
}

// ───────────── the recording `screen-mark reshoot` reads ─────────────

/// How a recording's file name ends, beside its image: `login.png` and
/// `login.retake.json`.
pub const RECORDING_SUFFIX: &str = ".retake.json";

/// The recording format's version. A reader refuses any other.
pub const RECORDING_VERSION: u32 = 1;

/// A capture's marks and what they are anchored to, saved beside its image
/// on request, so `screen-mark reshoot` can take it again.
///
/// It is built from what History keeps (`history::Editable::scrubbed`),
/// never from the overlay's marks: no mark a Redact box covers or the crop
/// cut is in it, a capture with a Redact box keeps only where it was on the
/// screen, and one with a Pixelate box no element names. It holds no
/// pixels, and lists in words what it does hold (`holds`), for whoever
/// opens it before sharing it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Recording {
    pub version: u32,
    /// The image it goes with: a file name in the same folder.
    pub image: String,
    /// What the file holds, in words.
    pub holds: Vec<String>,
    pub width: u32,
    pub height: u32,
    /// The marks, in the image's pixels.
    pub annotations: Vec<Annotation>,
    /// Where the capture was, and the elements its marks point at.
    pub anchors: crate::anchors::Anchors,
}

/// "1 window", "3 windows".
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// What a recording of `annotations` anchored by `anchors` holds, in words.
fn holds(annotations: &[Annotation], anchors: &crate::anchors::Anchors) -> Vec<String> {
    let s = &anchors.snapshot;
    let mut holds = vec!["where the capture was on the screen".to_string()];
    let named = s.windows.iter().filter(|w| w.identity.is_some()).count();
    if named > 0 {
        holds.push(format!(
            "the program file name, window class, DPI and place of {}",
            count(named, "window", "windows")
        ));
    }
    let others = s.windows.len() - named;
    if others > 0 {
        holds.push(format!(
            "where {} in front of it were",
            count(others, "other window", "other windows")
        ));
    }
    if !s.elements.is_empty() {
        holds.push(format!(
            "the control type, place and path of {}",
            count(s.elements.len(), "UI element", "UI elements")
        ));
    }
    let names = s.elements.iter().filter(|e| e.name.is_some()).count();
    if names > 0 {
        holds.push(format!(
            "the names of {}, which can hold any text the program shows",
            count(names, "UI element", "UI elements")
        ));
    }
    let ids = s
        .elements
        .iter()
        .filter(|e| e.automation_id.is_some())
        .count();
    if ids > 0 {
        holds.push(format!(
            "the AutomationIds of {}",
            count(ids, "UI element", "UI elements")
        ));
    }
    holds.push(format!(
        "the kind, place, size and colour of {}",
        count(annotations.len(), "mark", "marks")
    ));
    let texts = annotations
        .iter()
        .filter(|a| matches!(a, Annotation::Text { .. }))
        .count();
    if texts > 0 {
        holds.push(format!(
            "the words of {}",
            count(texts, "Text mark", "Text marks")
        ));
    }
    holds.push("no pixels of the capture".to_string());
    holds
}

/// Where the recording of the image at `image` is kept: beside it, named
/// after it.
pub fn recording_path(image: &std::path::Path) -> std::path::PathBuf {
    let stem = image
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    image.with_file_name(format!("{stem}{RECORDING_SUFFIX}"))
}

/// Whether `name` is a plain file name, with no folder in it.
fn plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && std::path::Path::new(name)
            .file_name()
            .is_some_and(|n| n == std::ffi::OsStr::new(name))
        && !name.contains(['/', '\\', ':'])
}

impl Recording {
    /// The recording of a History capture, to be saved beside the image at
    /// `image`: what `editable.scrubbed()` keeps of its marks and anchors.
    /// `None` when it has no anchors (it can't be placed again) or no marks
    /// left to put back.
    pub fn of(editable: &crate::history::Editable, image: &std::path::Path) -> Option<Recording> {
        let kept = editable.scrubbed();
        if kept.annotations.is_empty() {
            return None;
        }
        let anchors = kept
            .anchors
            .as_ref()?
            .anchored(&kept.annotations, kept.width, kept.height);
        let image = image.file_name()?.to_string_lossy().into_owned();
        Some(Recording {
            version: RECORDING_VERSION,
            image,
            holds: holds(&kept.annotations, &anchors),
            width: kept.width,
            height: kept.height,
            annotations: kept.annotations,
            anchors,
        })
    }

    /// Whether it has a Redact or Pixelate box: a person checks those
    /// before a retake leaves.
    pub fn has_boxes(&self) -> bool {
        self.annotations
            .iter()
            .any(|a| matches!(a, Annotation::Redact { .. } | Annotation::Pixelate { .. }))
    }

    /// Place it on the screen as `fresh` shows it (see `place`).
    pub fn place(&self, fresh: &Snapshot, desktop: Rect) -> Result<Placement, Refusal> {
        place(
            self.width,
            self.height,
            &self.annotations,
            &self.anchors.snapshot,
            fresh,
            desktop,
        )
    }

    /// The file's contents: indented JSON, so `holds` can be read.
    pub fn to_json(&self) -> Result<Vec<u8>, String> {
        let mut json = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        json.push(b'\n');
        Ok(json)
    }

    /// Read a recording's file contents. One of another version, or naming
    /// an image outside its own folder, is refused.
    pub fn from_json(bytes: &[u8]) -> Result<Recording, String> {
        #[derive(serde::Deserialize)]
        struct Version {
            version: Option<u32>,
        }
        let version = serde_json::from_slice::<Version>(bytes)
            .map_err(|e| format!("it isn't a recording: {e}"))?
            .version;
        match version {
            Some(RECORDING_VERSION) => {}
            Some(v) if v > RECORDING_VERSION => {
                return Err(format!(
                    "recording version {v} needs a newer version of Screen Mark"
                ))
            }
            _ => return Err("it isn't a recording Screen Mark knows".to_string()),
        }
        let recording: Recording =
            serde_json::from_slice(bytes).map_err(|e| format!("it is damaged: {e}"))?;
        if !plain_file_name(&recording.image) {
            return Err("it names an image outside its folder".to_string());
        }
        if recording.width == 0 || recording.height == 0 {
            return Err("it is for an empty image".to_string());
        }
        Ok(recording)
    }

    /// Write it beside the image at `image` (`recording_path`). Returns
    /// where.
    pub fn save_beside(&self, image: &std::path::Path) -> Result<std::path::PathBuf, String> {
        let path = recording_path(image);
        std::fs::write(&path, self.to_json()?)
            .map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
        Ok(path)
    }

    /// Read the recording at `path`.
    pub fn read(path: &std::path::Path) -> Result<Recording, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        Recording::from_json(&bytes)
    }
}

// ───────────── taking it again on the screen as it is ─────────────

/// A window on screen now, and what finds it again: its program's file
/// name, class and DPI (`identify`), or `None` for one that can't be told
/// (Screen Mark's own, or a process it may not look into).
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub window: crate::window_detect::DetectedWindow,
    pub identity: Option<crate::anchors::WindowIdentity>,
}

/// The screen a retake reads. `System` is the real one; tests make up
/// their own.
pub trait Desktop {
    /// The part of the virtual desktop the screens cover.
    fn area(&mut self) -> Rect;
    /// The windows on screen now, front to back.
    fn windows(&mut self) -> Vec<Seen>;
    /// Bring `window` in front of the other windows, as a click on it
    /// would, and wait until it shows there. False when it can't be: it
    /// is gone, or Windows keeps another program in front.
    fn raise(&mut self, window: &crate::window_detect::DetectedWindow) -> bool;
    /// A picture of the whole virtual desktop, now.
    fn grab(&mut self) -> Result<crate::capture::CapturedScreen, String>;
    /// Read the UI elements of `windows[t]` for each `t` in `targets`,
    /// started at once after `grab`. What it sends, if anything, is a
    /// snapshot in virtual-desktop pixels with one window for each of
    /// `windows`, in the same order (as `anchors::Snapshot::of_windows`
    /// makes it), and the elements of the walked ones; its deadline is
    /// `anchors::WALK_LIMIT` from the grab.
    fn walk(
        &mut self,
        region: Rect,
        windows: &[crate::window_detect::DetectedWindow],
        targets: &[usize],
    ) -> crate::anchors::PendingSnapshot;
}

/// A capture taken again: the picture of the whole desktop, where the
/// region and marks go on it, what the walk found, and the windows on
/// screen at the grab, front to back.
#[derive(Debug)]
pub struct Taken {
    pub screen: crate::capture::CapturedScreen,
    pub placement: Placement,
    pub fresh: Snapshot,
    pub windows: Vec<Seen>,
}

/// Why a capture wasn't taken again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Untaken {
    /// Its window can't be found, or it would be off the screens.
    Refused(Refusal),
    /// The screen couldn't be read.
    Failed(String),
}

impl Untaken {
    pub fn describe(&self) -> String {
        match self {
            Untaken::Refused(r) => r.describe(),
            Untaken::Failed(why) => format!("the screen couldn't be read: {why}"),
        }
    }
}

fn rect_of((x, y, w, h): crate::window_detect::WinRect) -> Rect {
    Rect::new(x, y, w, h)
}

/// The windows on screen as a snapshot with nothing walked: their frames,
/// and identities where known.
pub fn known_windows(seen: &[Seen]) -> Snapshot {
    Snapshot {
        origin: (0, 0),
        windows: seen
            .iter()
            .map(|s| crate::anchors::Window {
                frame: rect_of(s.window.rect),
                identity: s.identity.clone(),
            })
            .collect(),
        elements: Vec::new(),
    }
}

/// Take the capture `recording` holds again on `desktop`: find its windows
/// among those on screen now, grab, walk them, and place the region and
/// the marks (see `place`). The windows are found before the grab, so the
/// walk starts as soon as the picture is taken; the snapshot is waited for
/// up to its deadline.
///
/// A window of another program over the region, in front of the region's
/// window, would be in the picture and under the marks: the window the
/// person used since, or the one History leaves in front when it closes.
/// The region's window is brought forward first, and the windows are read
/// again in their new order. What stays in front (an always-on-top window,
/// or any window when Windows won't let it come forward) is still over it.
pub fn take(recording: &Recording, desktop: &mut dyn Desktop) -> Result<Taken, Untaken> {
    let mut seen = desktop.windows();
    let mut known = known_windows(&seen);
    let mut first = recording
        .place(&known, desktop.area())
        .map_err(Untaken::Refused)?;
    if window_over(&first, &frames(&seen)) {
        let window = first
            .region_window
            .and_then(|i| seen.get(i))
            .map(|s| s.window);
        if window.is_some_and(|w| desktop.raise(&w)) {
            seen = desktop.windows();
            known = known_windows(&seen);
            first = recording
                .place(&known, desktop.area())
                .map_err(Untaken::Refused)?;
        }
    }
    let mut targets: Vec<usize> = first.windows.iter().flatten().copied().collect();
    targets.sort_unstable();
    targets.dedup();
    let screen = desktop.grab().map_err(Untaken::Failed)?;
    let detected: Vec<crate::window_detect::DetectedWindow> =
        seen.iter().map(|s| s.window).collect();
    let walked = desktop.walk(first.region, &detected, &targets).wait();
    let mut fresh = known;
    if let Some(walked) = walked {
        let (ox, oy) = walked.origin;
        let walked = walked.relative_to(-ox, -oy);
        if walked.windows.len() == fresh.windows.len() {
            fresh.elements = walked.elements;
        } else {
            tracing::warn!("A walk for a retake didn't match the windows on screen; not used");
        }
    }
    let grabbed = Rect::new(
        screen.x_offset,
        screen.y_offset,
        screen.width as i32,
        screen.height as i32,
    );
    let placement = recording.place(&fresh, grabbed).map_err(Untaken::Refused)?;
    Ok(Taken {
        screen,
        placement,
        fresh,
        windows: seen,
    })
}

/// Take the History capture `png` again (Retake with marks): its kept marks
/// and anchors (`Recording::of`), found on `desktop` as it is now. The
/// error says why, to show the person.
pub fn take_entry(
    png: &std::path::Path,
    desktop: &mut dyn Desktop,
) -> Result<(Recording, Taken), String> {
    let editable = crate::history::load_editable(png)?;
    let recording = Recording::of(&editable, png)
        .ok_or_else(|| "That capture has no recorded UI elements to find again".to_string())?;
    let taken = take(&recording, desktop).map_err(|u| u.describe())?;
    Ok((recording, taken))
}

/// The overlay a retake opens for a person to check the marks: the picture
/// of the whole desktop, the region selected, the marks where they landed,
/// and every output held until the prompt is let go
/// (`overlay::hold::RetakeCheck`). With `record_ui_elements` on, the walk
/// goes with it, so the new History entry keeps anchors of its own.
pub fn land(taken: Taken, config: &crate::config::Config) -> crate::state::OverlayState {
    let Taken {
        screen,
        placement,
        fresh,
        ..
    } = taken;
    let (ox, oy) = (screen.x_offset, screen.y_offset);
    let mut overlay = crate::state::OverlayState::new(screen, config);
    let r = placement.region;
    let (dx, dy) = (r.x.saturating_sub(ox) as f32, r.y.saturating_sub(oy) as f32);
    overlay.selection = Some(crate::overlay::selection::Selection {
        x: dx,
        y: dy,
        width: r.width as f32,
        height: r.height as f32,
    });
    let total = placement.annotations.len();
    overlay.annotations = placement
        .annotations
        .into_iter()
        .map(|mut a| {
            crate::tools::move_annotation(&mut a, dx, dy);
            a
        })
        .collect();
    overlay.sync_step_counter();
    // A region is already drawn; drawing another is a person's choice.
    overlay.finish_on_release = false;
    overlay.hold.retake = Some(crate::overlay::hold::RetakeCheck {
        unplaced: placement.unplaced.iter().map(Unplaced::describe).collect(),
        released: false,
    });
    if config.general.record_ui_elements {
        overlay.anchoring = Some(crate::anchors::Anchoring::Stored(fresh.relative_to(ox, oy)));
    }
    let message = match placement.unplaced.len() {
        0 => "Taken again with its marks: check them before it leaves".to_string(),
        n => format!(
            "Taken again: {} of {total} marks stayed where they were. Check them before it leaves",
            n
        ),
    };
    overlay.show_toast(message, 6000);
    overlay
}

/// The screen as it is: Windows' windows, its screen capture, and the UI
/// Automation walker (`walker`).
pub struct System {
    walker: Option<crate::walker::Walker>,
    grabbed_at: Option<std::time::Instant>,
}

impl System {
    /// The real screen, its elements read by `walker`, or by a walker of
    /// its own started now when none is given (Settings may have recording
    /// off, and a retake still reads the screen it takes). Make it before
    /// the windows are looked at: the walker's thread makes its UI
    /// Automation object while they are, and a walk that can't start soon
    /// after its grab is skipped (`anchors::START_LIMIT`).
    pub fn new(walker: Option<crate::walker::Walker>) -> Self {
        let walker = walker.or_else(|| match crate::walker::Walker::start() {
            Ok(walker) => Some(walker),
            Err(e) => {
                tracing::warn!("A retake can't read UI elements: {e}");
                None
            }
        });
        Self {
            walker,
            grabbed_at: None,
        }
    }
}

impl Desktop for System {
    fn area(&mut self) -> Rect {
        let monitors = crate::display::monitors();
        let left = monitors.iter().map(|m| m.area.x).min().unwrap_or(0);
        let top = monitors.iter().map(|m| m.area.y).min().unwrap_or(0);
        let right = monitors
            .iter()
            .map(|m| m.area.x.saturating_add(m.area.w as i32))
            .max()
            .unwrap_or(0);
        let bottom = monitors
            .iter()
            .map(|m| m.area.y.saturating_add(m.area.h as i32))
            .max()
            .unwrap_or(0);
        Rect::from_edges(left, top, right, bottom)
    }

    fn windows(&mut self) -> Vec<Seen> {
        crate::window_detect::enumerate_windows()
            .into_iter()
            .map(|window| Seen {
                identity: identify(&window),
                window,
            })
            .collect()
    }

    fn raise(&mut self, window: &crate::window_detect::DetectedWindow) -> bool {
        let raised = crate::window_detect::bring_forward(window.handle);
        if raised {
            tracing::info!("Brought the capture's window in front of the one over it");
        } else {
            tracing::info!("Couldn't bring the capture's window in front of the one over it");
        }
        raised
    }

    fn grab(&mut self) -> Result<crate::capture::CapturedScreen, String> {
        let screen = crate::capture::create_capturer()
            .map_err(|e| e.to_string())
            .and_then(|c| c.capture_all_screens().map_err(|e| e.to_string()))
            .and_then(|s| s.into_iter().next().ok_or_else(|| "no screen".to_string()));
        self.grabbed_at = Some(std::time::Instant::now());
        screen
    }

    fn walk(
        &mut self,
        _region: Rect,
        windows: &[crate::window_detect::DetectedWindow],
        targets: &[usize],
    ) -> crate::anchors::PendingSnapshot {
        let grabbed_at = self.grabbed_at.unwrap_or_else(std::time::Instant::now);
        match &self.walker {
            Some(walker) => walker.walk(crate::walker::WalkRequest {
                grabbed_at,
                windows: windows.to_vec(),
                targets: targets.to_vec(),
            }),
            // No walker: nothing is found, and every anchored mark is
            // listed as not found.
            None => {
                let (tx, pending) = crate::anchors::PendingSnapshot::channel(
                    grabbed_at + crate::anchors::WALK_LIMIT,
                );
                tx.send(None);
                pending
            }
        }
    }
}

/// What finds a window again: its program's file name, its class and its
/// DPI, never its title. `None` for Screen Mark's own windows and for a
/// process that can't be looked into.
#[cfg(target_os = "windows")]
pub fn identify(
    window: &crate::window_detect::DetectedWindow,
) -> Option<crate::anchors::WindowIdentity> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, HWND};
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;

    if window.handle == 0 || window.is_own() {
        return None;
    }
    let hwnd = HWND(window.handle as *mut std::ffi::c_void);
    let mut class = [0u16; 256];
    // SAFETY: the buffer is ours and its length is passed with it.
    let len = unsafe { GetClassNameW(hwnd, &mut class) };
    if len <= 0 {
        return None;
    }
    let class = String::from_utf16_lossy(&class[..len as usize]);
    // SAFETY: the process handle is closed on every path below.
    let process = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, window.pid).ok()?;
        let mut path = [0u16; 1024];
        let mut size = path.len() as u32;
        let read = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut size,
        );
        let _ = CloseHandle(handle);
        read.ok()?;
        String::from_utf16_lossy(&path[..size as usize])
    };
    let file = std::path::Path::new(&process)
        .file_name()?
        .to_string_lossy()
        .into_owned();
    // SAFETY: any window handle may be passed; 0 comes back for a bad one.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    Some(crate::anchors::WindowIdentity {
        process: file,
        class,
        dpi,
    })
}

/// Windows only in 3.0: no window is told apart elsewhere.
#[cfg(not(target_os = "windows"))]
pub fn identify(
    _window: &crate::window_detect::DetectedWindow,
) -> Option<crate::anchors::WindowIdentity> {
    None
}

/// Why Retake with marks and `screen-mark reshoot` can't run here, if they
/// can't: they are Windows only in 3.0.
pub fn unavailable() -> Option<&'static str> {
    (!cfg!(target_os = "windows")).then_some(
        "Retake with marks and reshoot are Windows only in Screen Mark 3.0: \
         they need UI Automation to find the elements again",
    )
}
