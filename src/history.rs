use std::path::{Path, PathBuf};

use crate::tools::Annotation;

const MAX_HISTORY: usize = 20;

/// History lives in the LOCAL data dir (e.g. %LocalAppData%) — captures can be
/// sensitive and must not sync into roaming profiles.
pub fn history_dir() -> Option<PathBuf> {
    if let Some(home) = crate::config::home_override() {
        return Some(home.join("history"));
    }
    dirs::data_local_dir().map(|d| d.join("screen-mark").join("history"))
}

/// Earlier history locations, oldest first: pre-0.6 kept it in the roaming
/// config dir; 1.x (as `hydroshot`) kept it in the local data dir.
fn legacy_history_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = dirs::config_dir() {
        v.push(d.join("hydroshot").join("history"));
    }
    if let Some(d) = dirs::data_local_dir() {
        v.push(d.join("hydroshot").join("history"));
    }
    v
}

/// Move any PNGs from the legacy locations into `dir` (best effort, once).
fn migrate_legacy(dir: &std::path::Path) {
    if crate::config::home_override().is_some() {
        return;
    }
    for legacy in legacy_history_dirs() {
        migrate_one(&legacy, dir);
    }
}

fn migrate_one(legacy: &std::path::Path, dir: &std::path::Path) {
    if legacy == dir || !legacy.is_dir() {
        return;
    }
    if let Ok(entries) = std::fs::read_dir(legacy) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "png") {
                if let Some(name) = path.file_name() {
                    let _ = std::fs::rename(&path, dir.join(name));
                }
            }
        }
    }
    let _ = std::fs::remove_dir(legacy); // only removes if now empty
}

fn ensure_dir() -> Result<PathBuf, String> {
    let dir = history_dir().ok_or("No local data directory")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    migrate_legacy(&dir);
    Ok(dir)
}

/// Save a capture to history. Filename: timestamp-based (e.g., "1711234567.png")
pub fn save_to_history(pixels: &[u8], width: u32, height: u32) -> Result<PathBuf, String> {
    let dir = ensure_dir()?;
    let path = dir.join(new_name());
    let expected = width as usize * height as usize * 4;
    if width == 0 || height == 0 || pixels.len() < expected {
        return Err("Invalid image data".into());
    }
    if let Err(e) = image::save_buffer_with_format(
        &path,
        &pixels[..expected],
        width,
        height,
        image::ExtendedColorType::Rgba8,
        image::ImageFormat::Png,
    ) {
        let _ = std::fs::remove_file(&path);
        return Err(e.to_string());
    }

    // Prune old entries (keep only MAX_HISTORY most recent)
    prune_history(&dir);

    Ok(path)
}

/// Keep a capture that was just saved to `source` in history. A PNG is
/// copied as it was saved, without encoding it again; any other format is
/// encoded as a PNG from `pixels` (RGBA8, `width` x `height`), so History
/// holds a picture it can open, without JPEG's artefacts.
pub fn save_to_history_from_file(
    source: &std::path::Path,
    pixels: &[u8],
    width: u32,
    height: u32,
) -> Result<PathBuf, String> {
    if !is_png(source) {
        return save_to_history(pixels, width, height);
    }
    let dir = ensure_dir()?;
    let path = dir.join(new_name());
    std::fs::copy(source, &path).map_err(|e| format!("Failed to copy to history: {e}"))?;

    prune_history(&dir);
    Ok(path)
}

/// A new history file's name: the time in milliseconds.
fn new_name() -> String {
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    format!("{timestamp}.png")
}

/// Whether the file at `path` starts like a PNG, whatever its name says.
fn is_png(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 8];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok()
        && head == *b"\x89PNG\r\n\x1a\n"
}

/// Get list of history entries sorted newest first
pub fn list_history() -> Vec<PathBuf> {
    // ensure_dir creates the directory before migrating, so a 1.x user's
    // captures show up the first time the History window opens.
    let Ok(dir) = ensure_dir() else {
        return vec![];
    };
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|ext| ext == "png").unwrap_or(false))
        .collect();
    // Sort by filename (timestamp) descending
    entries.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    entries.truncate(MAX_HISTORY);
    entries
}

/// Delete every history entry. Returns the number of captures removed.
pub fn clear_history() -> usize {
    let Some(dir) = history_dir() else {
        return 0;
    };
    let mut removed = 0;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let ext = path.extension().and_then(|e| e.to_str());
            if ext == Some("png") && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            } else if ext == Some(MARKUP_EXT) {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    removed
}

/// Delete one capture from history, with its markup.
pub fn delete_entry(png: &Path) -> Result<(), String> {
    let _ = std::fs::remove_file(markup_path(png));
    match std::fs::remove_file(png) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Couldn't delete {}: {e}", png.display())),
    }
}

// ───────────── markup: captures that can be edited again ─────────────

/// The extension of the file that keeps a history capture editable.
const MARKUP_EXT: &str = "markup";

/// A capture as it was before its annotations were drawn in, and the
/// annotations, with positions relative to its top left corner.
#[derive(Debug, Clone, PartialEq)]
pub struct Editable {
    /// Straight RGBA8, row-major.
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub annotations: Vec<Annotation>,
    /// The UI elements recorded with the capture (see `anchors`), in its
    /// pixels' coordinates; `None` when none were. History keeps the ones
    /// its marks anchor to.
    pub anchors: Option<crate::anchors::Snapshot>,
}

impl Editable {
    /// What History keeps of this capture, so that nothing a Redact box
    /// hides and nothing the crop cut away survives in its markup:
    ///
    /// * a mark drawn before a Redact box and overlapping it, or one the
    ///   crop cuts through, is drawn into the image and dropped from the
    ///   list: a Text mark would otherwise keep its whole string;
    /// * a mark entirely outside the image is dropped;
    /// * the pixels under every Redact box are blacked out, after the marks
    ///   are drawn in, so nothing under a box shows once the box moves;
    /// * Redact boxes stay boxes, cut to the image, and Spotlights stay as
    ///   they are: a Spotlight holds nothing, and drawn in, it would dim
    ///   the image for good;
    /// * the recorded UI elements are cut to the image, and those it cuts
    ///   through keep no name; a capture with a Redact box keeps none of
    ///   them and no window (an element's bounds give the width of the text
    ///   it hides, and its window names the app), only where it was on the
    ///   screen, so Retake with marks can take the same area again; one
    ///   with a Pixelate box keeps no names (the name may be what it
    ///   blurs).
    pub fn scrubbed(&self) -> Editable {
        let (kept, mut burned) = self.kept_and_burned();
        let boxes: Vec<(i64, i64, i64, i64)> = self
            .annotations
            .iter()
            .filter_map(crate::tools::redacted_area)
            .collect();
        let mut pixels = if burned.is_empty() {
            self.pixels.clone()
        } else {
            // Drawn with every box in the list, so a Pixelate reaching into
            // a box averages the box, never what it hides.
            burned.extend(
                self.annotations
                    .iter()
                    .filter(|a| matches!(a, Annotation::Redact { .. }))
                    .cloned(),
            );
            crate::export::flatten_annotations(&self.pixels, self.width, self.height, &burned)
        };
        let (iw, ih) = (self.width as i64, self.height as i64);
        for &(x0, y0, x1, y1) in &boxes {
            for y in y0.max(0)..y1.min(ih) {
                for x in x0.max(0)..x1.min(iw) {
                    let i = ((y * iw + x) * 4) as usize;
                    pixels[i..i + 4].copy_from_slice(&[0, 0, 0, 255]);
                }
            }
        }
        Editable {
            pixels,
            width: self.width,
            height: self.height,
            annotations: kept,
            anchors: self.kept_anchors(),
        }
    }

    /// What `scrubbed` keeps of the recorded UI elements. With a Redact box,
    /// only where the image was on the virtual desktop: no window and no
    /// element. Where on the screen it was gives nothing away.
    fn kept_anchors(&self) -> Option<crate::anchors::Snapshot> {
        let any = |f: fn(&Annotation) -> bool| self.annotations.iter().any(f);
        let recorded = self.anchors.as_ref()?;
        if any(|a| matches!(a, Annotation::Redact { .. })) {
            return Some(crate::anchors::Snapshot {
                origin: recorded.origin,
                windows: Vec::new(),
                elements: Vec::new(),
            });
        }
        let kept = recorded.clone().within(self.width, self.height);
        Some(if any(|a| matches!(a, Annotation::Pixelate { .. })) {
            kept.without_names()
        } else {
            kept
        })
    }

    /// The marks `scrubbed` keeps editable, and the ones it draws into the
    /// picture instead (under a later Redact box, or cut by the crop).
    /// Marks entirely outside the image are in neither list. A signed
    /// capture's manifest lists the first and counts the second.
    pub fn kept_and_burned(&self) -> (Vec<Annotation>, Vec<Annotation>) {
        use crate::tools::{annotation_bounding_box, annotation_reach, redacted_area};
        let (w, h) = (self.width as f32, self.height as f32);
        let inside = |(x, y, bw, bh): (f32, f32, f32, f32)| {
            x >= 0.0 && y >= 0.0 && x + bw <= w && y + bh <= h
        };
        let touches =
            |(x, y, bw, bh): (f32, f32, f32, f32)| x < w && y < h && x + bw > 0.0 && y + bh > 0.0;
        let boxes: Vec<(usize, (i64, i64, i64, i64))> = self
            .annotations
            .iter()
            .enumerate()
            .filter_map(|(i, a)| redacted_area(a).map(|area| (i, area)))
            .collect();
        // Whether a box drawn after mark `i` covers any of it. The reach
        // errs on the large side, so a mark beside a box may be drawn in.
        let under_a_later_box = |i: usize, a: &Annotation| {
            let Some((x, y, bw, bh)) = annotation_reach(a) else {
                return false;
            };
            boxes.iter().any(|&(j, (x0, y0, x1, y1))| {
                j > i && x < x1 as f32 && y < y1 as f32 && x + bw > x0 as f32 && y + bh > y0 as f32
            })
        };

        let mut kept = Vec::new();
        let mut burned = Vec::new();
        for (i, a) in self.annotations.iter().enumerate() {
            match a {
                Annotation::Spotlight { .. } => kept.push(a.clone()),
                Annotation::Redact {
                    top_left,
                    size,
                    color,
                } => {
                    let (x0, x1) = (top_left.x, top_left.x + size.width);
                    let (y0, y1) = (top_left.y, top_left.y + size.height);
                    let (cx0, cx1) = (x0.min(x1).max(0.0), x0.max(x1).min(w));
                    let (cy0, cy1) = (y0.min(y1).max(0.0), y0.max(y1).min(h));
                    if cx1 <= cx0 || cy1 <= cy0 {
                        continue; // entirely outside: it hides nothing here
                    }
                    if inside((top_left.x, top_left.y, size.width, size.height)) {
                        kept.push(a.clone());
                    } else {
                        kept.push(Annotation::Redact {
                            top_left: crate::geometry::Point::new(cx0, cy0),
                            size: crate::geometry::Size::new(cx1 - cx0, cy1 - cy0),
                            color: *color,
                        });
                    }
                }
                _ => {
                    let Some(bounds) = annotation_bounding_box(a) else {
                        kept.push(a.clone());
                        continue;
                    };
                    if !touches(bounds) {
                        continue;
                    }
                    if !inside(bounds) || under_a_later_box(i, a) {
                        burned.push(a.clone());
                    } else {
                        kept.push(a.clone());
                    }
                }
            }
        }
        (kept, burned)
    }
}

/// The markup file as written: the clean capture as a base64 PNG, the
/// annotations, and the UI elements they anchor to. `anchors` is new in
/// 3.0 and left out when there are none; 2.5.x reads the file and ignores
/// it (it knows no other version than 1), so re-editing there drops them.
#[derive(serde::Serialize, serde::Deserialize)]
struct MarkupFile {
    version: u32,
    width: u32,
    height: u32,
    image: String,
    annotations: Vec<Annotation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    anchors: Option<crate::anchors::Anchors>,
}

/// Where the markup of the history capture `png` is kept.
pub fn markup_path(png: &Path) -> PathBuf {
    png.with_extension(MARKUP_EXT)
}

/// Keep the history capture `png` editable: write its clean image and
/// annotations beside it, without what a Redact box hides or the crop cut
/// away (`Editable::scrubbed`), with the UI elements its marks anchor to,
/// worked out again now (`anchors::Snapshot::anchored`). With every mark
/// drawn in, nothing is written: the saved picture is all there is.
pub fn write_markup(png: &Path, editable: &Editable) -> Result<(), String> {
    use base64::Engine;
    let editable = editable.scrubbed();
    if editable.annotations.is_empty() {
        return Ok(());
    }
    let image = crate::export::encode_png(&editable.pixels, editable.width, editable.height)?;
    let file = MarkupFile {
        version: 1,
        width: editable.width,
        height: editable.height,
        image: base64::engine::general_purpose::STANDARD.encode(image),
        annotations: editable.annotations.clone(),
        anchors: editable
            .anchors
            .as_ref()
            .map(|s| s.anchored(&editable.annotations, editable.width, editable.height)),
    };
    let json = serde_json::to_vec(&file).map_err(|e| e.to_string())?;
    std::fs::write(markup_path(png), json).map_err(|e| format!("Couldn't keep the markup: {e}"))
}

/// A history capture, ready to edit: its clean image and annotations when
/// its markup was kept, or else the saved picture with nothing to edit
/// on it.
pub fn load_editable(png: &Path) -> Result<Editable, String> {
    match read_markup(png) {
        Ok(Some(e)) => return Ok(e),
        Ok(None) => {}
        Err(e) => tracing::warn!("Ignoring the markup of {}: {e}", png.display()),
    }
    let image =
        crate::budget::open(png).map_err(|e| format!("Couldn't open {}: {e}", png.display()))?;
    let (width, height) = image.dimensions();
    Ok(Editable {
        pixels: image.into_raw(),
        width,
        height,
        annotations: Vec::new(),
        anchors: None,
    })
}

fn read_markup(png: &Path) -> Result<Option<Editable>, String> {
    use base64::Engine;
    let bytes = match std::fs::read(markup_path(png)) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let file: MarkupFile = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if file.version != 1 {
        return Err(format!(
            "markup version {} needs a newer version of Screen Mark",
            file.version
        ));
    }
    let png_bytes = base64::engine::general_purpose::STANDARD
        .decode(file.image)
        .map_err(|e| e.to_string())?;
    let image = crate::budget::decode_bytes(&png_bytes).map_err(|e| e.to_string())?;
    let (width, height) = image.dimensions();
    if (width, height) != (file.width, file.height) {
        return Err("the markup's image is the wrong size".into());
    }
    Ok(Some(Editable {
        pixels: image.into_raw(),
        width,
        height,
        annotations: file.annotations,
        anchors: file.anchors.map(|a| a.snapshot),
    }))
}

/// Whether a history capture can be edited with its annotations.
pub fn has_markup(png: &Path) -> bool {
    markup_path(png).is_file()
}

/// Whether the history capture `png` was kept with the UI elements its
/// marks point at (`anchors`), so Retake with marks can take it again.
/// Reads the markup without decoding its image.
pub fn has_anchors(png: &Path) -> bool {
    #[derive(serde::Deserialize)]
    struct Probe {
        version: u32,
        #[serde(default)]
        anchors: Option<serde::de::IgnoredAny>,
    }
    let Ok(bytes) = std::fs::read(markup_path(png)) else {
        return false;
    };
    serde_json::from_slice::<Probe>(&bytes).is_ok_and(|p| p.version == 1 && p.anchors.is_some())
}

/// The newest History capture Retake with marks can take again (see
/// `has_anchors`).
pub fn newest_with_anchors() -> Option<PathBuf> {
    list_history().into_iter().find(|p| has_anchors(p))
}

/// What keeps a History entry editable, while the UI elements recorded
/// with its capture may still be on their way (see `anchors`).
#[derive(Debug)]
pub struct Markup {
    pub editable: Editable,
    /// The capture's walk, and where the image's top left corner was on
    /// the virtual desktop.
    pub walk: Option<(crate::anchors::PendingSnapshot, (i32, i32))>,
}

impl Markup {
    /// Markup with nothing to wait for.
    pub fn new(editable: Editable) -> Self {
        Self {
            editable,
            walk: None,
        }
    }

    /// The editable, with what the walk found moved to the image and cut
    /// to it. A walk still running is waited for until its time limit
    /// (`anchors::WALK_LIMIT` from the grab); one that misses it leaves the
    /// capture without anchors. Never on the UI thread.
    pub fn finish(self) -> Editable {
        let mut editable = self.editable;
        if let Some((pending, (x, y))) = self.walk {
            editable.anchors = pending
                .wait()
                .map(|s| s.relative_to(x, y).within(editable.width, editable.height));
        }
        editable
    }
}

fn prune_history(dir: &std::path::Path) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|ext| ext == "png").unwrap_or(false))
        .collect();
    entries.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    // Remove entries beyond MAX_HISTORY
    for path in entries.iter().skip(MAX_HISTORY) {
        let _ = delete_entry(path);
    }
    // Markup whose capture is gone.
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == MARKUP_EXT) && !path.with_extension("png").exists()
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::migrate_one;
    use std::fs;

    #[test]
    fn captures_move_over_from_an_older_version_and_nothing_else_does() {
        let root = std::env::temp_dir().join(format!("sm-history-move-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (old, new) = (root.join("old"), root.join("new"));
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(old.join("1.png"), "one").unwrap();
        fs::write(old.join("2.png"), "two").unwrap();
        fs::write(old.join("notes.txt"), "mine").unwrap();
        fs::write(new.join("3.png"), "three").unwrap();

        migrate_one(&old, &new);
        for (name, text) in [("1.png", "one"), ("2.png", "two"), ("3.png", "three")] {
            assert_eq!(fs::read_to_string(new.join(name)).unwrap(), text);
        }
        // Someone else's file stays, and so does its folder.
        assert_eq!(fs::read_dir(&old).unwrap().count(), 1);
        assert_eq!(fs::read_dir(&new).unwrap().count(), 3);

        // Once empty, the old folder goes; doing it again does no harm.
        fs::remove_file(old.join("notes.txt")).unwrap();
        migrate_one(&old, &new);
        assert!(!old.exists());
        migrate_one(&old, &new);
        migrate_one(&new, &new);
        assert_eq!(fs::read_dir(&new).unwrap().count(), 3);
        let _ = fs::remove_dir_all(&root);
    }
}
