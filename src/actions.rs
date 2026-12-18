//! What happens to a finished capture: save, copy, history, and the message
//! the user sees. Runs on a worker thread; returns the popup to show.

use std::path::{Path, PathBuf};

use crate::toast::{make_thumb, Click, Kind, Spec, CLICK_HINT};

/// Save and/or copy `pixels` (RGBA8, `w`x`h`) and describe the result,
/// with the History entry kept, if History is on: its markup is written
/// after the popup is on its way (`keep_markup`), since it may wait for the
/// capture's UI elements.
///
/// * `save_to`: folder to write a uniquely named PNG into, if any.
/// * `copy`: put the image on the clipboard.
/// * `history`: also keep it in the recent-captures history.
/// * `sign`: sign the saved file (see `signing`). The clipboard drops
///   it; History keeps the saved file as it is.
///
/// A failure in one step never skips the other: a full disk still copies,
/// a busy clipboard still saves. The message says exactly which part failed.
#[allow(clippy::too_many_arguments)]
pub fn finish_capture(
    pixels: &[u8],
    w: u32,
    h: u32,
    save_to: Option<&Path>,
    copy: bool,
    history: bool,
    sign: Option<&crate::signing::Request>,
) -> (Spec, Option<Result<PathBuf, String>>) {
    let mut signed = crate::signing::Signed::NotAsked;
    let saved: Option<Result<PathBuf, String>> = save_to.map(|dir| {
        crate::export::save_capture(pixels, w, h, dir, sign).map(|(path, s)| {
            signed = s;
            path
        })
    });
    let copied: Option<Result<(), String>> =
        copy.then(|| crate::export::copy_to_clipboard(pixels, w, h));
    let kept = history.then(|| match &saved {
        Some(Ok(p)) => crate::history::save_to_history_from_file(p, pixels, w, h),
        _ => crate::history::save_to_history(pixels, w, h),
    });
    let spec = describe(saved, copied, w, h).thumb(make_thumb(pixels, w, h, 192, 120));
    (note_signature(spec, &signed), kept)
}

/// A save's popup, saying so when a signature was asked for and the file
/// was saved without one.
pub fn note_signature(spec: Spec, signed: &crate::signing::Signed) -> Spec {
    match signed {
        crate::signing::Signed::Unsigned(why) if spec.kind == Kind::Success => {
            let mut spec = spec;
            spec.title = format!("{}, not signed", spec.title);
            spec.detail = why.clone();
            spec
        }
        _ => spec,
    }
}

/// Save `pixels` (RGBA8, `w`x`h`) to a file the user picks, and describe
/// the result. `ask` is the save dialog (`export::ask_where_to_save`): it
/// gets the path whose write just failed, if one did, and returns where to
/// save, or `None` when the user cancels. `None` back means the first
/// dialog was cancelled and there is nothing to say.
///
/// The overlay is gone by the time the dialog opens, so a failed write
/// must not lose the capture: with `history` on it is kept in History
/// (with `markup`), and the message says so; otherwise PNG is offered
/// again, until the user saves or cancels.
///
/// The markup is written before the popup here, unlike `finish_capture`:
/// by the time the user has picked a file, the capture's UI elements have
/// long been read, so `keep_markup` doesn't wait.
///
/// With `sign`, the file is signed as `export::write_image` says.
pub fn save_as(
    pixels: &[u8],
    w: u32,
    h: u32,
    history: bool,
    markup: Option<crate::history::Markup>,
    sign: Option<&crate::signing::Request>,
    mut ask: impl FnMut(Option<&Path>) -> Option<PathBuf>,
) -> Option<Spec> {
    let mut failed: Option<(PathBuf, String)> = None;
    loop {
        let Some(path) = ask(failed.as_ref().map(|(p, _)| p.as_path())) else {
            return failed.map(|(_, e)| Spec::new(Kind::Error, "Not saved", e));
        };
        match crate::export::write_image(&path, pixels, w, h, sign) {
            Ok(signed) => {
                if history {
                    keep_markup(
                        crate::history::save_to_history_from_file(&path, pixels, w, h),
                        markup,
                    );
                }
                let spec =
                    describe(Some(Ok(path)), None, w, h).thumb(make_thumb(pixels, w, h, 192, 120));
                return Some(note_signature(spec, &signed));
            }
            Err(e) if history => {
                keep_markup(crate::history::save_to_history(pixels, w, h), markup);
                return Some(
                    Spec::new(Kind::Error, "Not saved, but kept in History", e)
                        .hint("Save it from History with Save as...")
                        .thumb(make_thumb(pixels, w, h, 192, 120)),
                );
            }
            Err(e) => {
                tracing::warn!("Couldn't save {}: {e}", path.display());
                failed = Some((path, e));
            }
        }
    }
}

/// Keep a history entry editable, if it was saved and has annotations.
/// Waits for the capture's UI elements when they are still being read, up
/// to their time limit (see `history::Markup::finish`): never on the UI
/// thread.
///
/// History can be cleared, or the entry deleted, during that wait. Then
/// nothing is kept: a markup file on its own would hold the clean picture
/// and the element names after the user had removed them.
pub fn keep_markup(kept: Result<PathBuf, String>, markup: Option<crate::history::Markup>) {
    match (kept, markup) {
        (Ok(png), Some(m)) => {
            let editable = m.finish();
            if !png.exists() {
                return;
            }
            if let Err(e) = crate::history::write_markup(&png, &editable) {
                tracing::warn!("{e}");
            } else if !png.exists() {
                // Removed while the markup was being written.
                let _ = std::fs::remove_file(crate::history::markup_path(&png));
            }
        }
        (Err(e), _) => tracing::warn!("Couldn't add the capture to History: {e}"),
        (Ok(_), None) => {}
    }
}

/// The popup for a save/copy outcome (no thumbnail).
pub fn describe(
    saved: Option<Result<PathBuf, String>>,
    copied: Option<Result<(), String>>,
    w: u32,
    h: u32,
) -> Spec {
    let size = format!("{w} \u{00d7} {h}");
    let file = |p: &Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| p.display().to_string())
    };
    let show_hint = format!("{size}{CLICK_HINT}");
    match (saved, copied) {
        (Some(Ok(p)), Some(Ok(()))) => Spec::new(Kind::Success, "Saved and copied", file(&p))
            .hint(show_hint)
            .click(Click::ShowFile(p)),
        (Some(Ok(p)), None) => Spec::new(Kind::Success, "Saved", file(&p))
            .hint(show_hint)
            .click(Click::ShowFile(p)),
        (None, Some(Ok(()))) => {
            Spec::new(Kind::Success, "Copied", size).hint("Paste it anywhere with Ctrl+V")
        }
        (Some(Err(e)), Some(Ok(()))) => Spec::new(Kind::Error, "Copied, but not saved", e)
            .hint("Change the folder in Settings > Capture"),
        (Some(Ok(p)), Some(Err(e))) => Spec::new(Kind::Error, "Saved, but not copied", e)
            .hint(format!("{}{CLICK_HINT}", file(&p)))
            .click(Click::ShowFile(p)),
        (Some(Err(e)), Some(Err(_)) | None) => Spec::new(Kind::Error, "Couldn't save", e)
            .hint("Change the folder in Settings > Capture"),
        (None, Some(Err(e))) => Spec::new(Kind::Error, "Couldn't copy", e),
        (None, None) => Spec::new(Kind::Info, "Nothing to do", size),
    }
}
