//! `screen-mark reshoot <folder>`: take every recorded capture in a folder
//! again, with its marks put back, and write it over its image.
//!
//! A recording (`retake::Recording`) sits beside its image. For each one,
//! the capture is taken again (`retake::take`): its window is found, the
//! screen grabbed, the window's UI elements read afresh, and the marks
//! placed. The image is written only when nothing needs a person. It is
//! left as it is, and listed, when:
//!
//! * it has a Redact or Pixelate box: someone has to check the box still
//!   covers what it should;
//! * the check for secrets finds anything in the new picture, there is no
//!   OCR engine to check with, or the check failed;
//! * a top-level window of another program is over the region at the grab
//!   (a notification, a dialog);
//! * its window, or the element of any mark, can't be found, or more than
//!   one could be it: nothing is guessed.
//!
//! So unlike the other ways a capture leaves without the overlay, reshoot
//! checks for secrets. What it writes is not signed: signing is for what
//! the user saves.
//!
//! What it prints and logs names images by file name and marks by number,
//! kind and control type, never by an element's name or AutomationId, and
//! never what the check for secrets read: a CI run's log can be public.

use std::path::{Path, PathBuf};

use crate::ocr::{OcrError, Page};
use crate::retake::{Desktop, Recording, Untaken, RECORDING_SUFFIX};

/// What reads the text in a picture for the check for secrets:
/// `ocr::recognize`, or a made-up reader in tests.
pub type Recognize<'a> = dyn FnMut(&[u8], u32, u32) -> Result<Page, OcrError> + 'a;

/// Every recording was taken again (with `--ci`), or the run finished
/// (without).
pub const EXIT_OK: i32 = 0;
/// It couldn't run, or a recording couldn't be read or an image written.
pub const EXIT_FAILED: i32 = 1;
/// With `--ci`: an image was left for a person to check.
pub const EXIT_NEEDS_PERSON: i32 = 2;
/// With `--ci`: an image's window or a mark's element wasn't found.
pub const EXIT_NOT_FOUND: i32 = 3;
/// There is no interactive desktop to take pictures of: the session is
/// locked, nobody is signed in, or it runs as a service.
pub const EXIT_NO_DESKTOP: i32 = 4;

/// Why an image was left for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hold {
    /// It has a Redact or Pixelate box.
    Boxes,
    /// The check for secrets found these kinds of things (how many of
    /// each, never what they say).
    Secrets(String),
    /// No OCR engine to check it with.
    NoEngine,
    /// The check couldn't read it.
    Unchecked,
    /// A window of another program is over the region.
    WindowOver,
}

impl Hold {
    pub fn describe(&self) -> String {
        match self {
            Hold::Boxes => {
                "it has a Redact or Pixelate box; check where it goes by hand".to_string()
            }
            Hold::Secrets(found) => format!("the check for secrets found {found}"),
            Hold::NoEngine => "there is no OCR engine to check it for secrets with".to_string(),
            Hold::Unchecked => "it couldn't be checked for secrets".to_string(),
            Hold::WindowOver => {
                "a window of another program was over it; close it and run again".to_string()
            }
        }
    }
}

/// What became of one recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Taken again and written over its image.
    Retaken {
        image: String,
        /// Marks that followed their element, of all the marks.
        followed: usize,
        marks: usize,
    },
    /// Left as it was, for a person to check.
    NeedsPerson { image: String, hold: Hold },
    /// Left as it was: its window, or the elements of these marks, weren't
    /// found (`retake::Unplaced::describe`, `retake::Refusal::describe`).
    NotFound { image: String, what: Vec<String> },
    /// The recording couldn't be read, or the image written.
    Failed { file: String, why: String },
}

/// What a run did, recording by recording, in file name order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    pub outcomes: Vec<Outcome>,
}

impl Report {
    /// The exit code: with `ci`, any image not taken again makes it fail;
    /// without, only what couldn't be read or written does.
    pub fn exit_code(&self, ci: bool) -> i32 {
        let any = |f: fn(&Outcome) -> bool| self.outcomes.iter().any(f);
        if any(|o| matches!(o, Outcome::Failed { .. })) {
            EXIT_FAILED
        } else if !ci {
            EXIT_OK
        } else if any(|o| matches!(o, Outcome::NotFound { .. })) {
            EXIT_NOT_FOUND
        } else if any(|o| matches!(o, Outcome::NeedsPerson { .. })) {
            EXIT_NEEDS_PERSON
        } else {
            EXIT_OK
        }
    }

    /// One line per image, and per mark not found, then a summary.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let (mut retaken, mut person, mut missing, mut failed) = (0, 0, 0, 0);
        for outcome in &self.outcomes {
            match outcome {
                Outcome::Retaken {
                    image,
                    followed,
                    marks,
                } => {
                    retaken += 1;
                    lines.push(format!(
                        "[ok] {image}: taken again, {followed} of {marks} marks on their elements"
                    ));
                }
                Outcome::NeedsPerson { image, hold } => {
                    person += 1;
                    lines.push(format!("[person] {image}: {}", hold.describe()));
                }
                Outcome::NotFound { image, what } => {
                    missing += 1;
                    for w in what {
                        lines.push(format!("[not found] {image}: {w}"));
                    }
                }
                Outcome::Failed { file, why } => {
                    failed += 1;
                    lines.push(format!("[x] {file}: {why}"));
                }
            }
        }
        let total = self.outcomes.len();
        let mut summary = format!("Took {retaken} of {total} images again");
        let mut rest = Vec::new();
        if person > 0 {
            rest.push(format!("{person} need a person"));
        }
        if missing > 0 {
            rest.push(format!("{missing} couldn't be placed"));
        }
        if failed > 0 {
            rest.push(format!("{failed} failed"));
        }
        if !rest.is_empty() {
            summary = format!("{summary}; {}", rest.join(", "));
        }
        lines.push(format!("{summary}."));
        lines
    }
}

/// The recordings in `folder`, in file name order.
pub fn recordings(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(folder)
        .map_err(|e| format!("Couldn't read {}: {e}", folder.display()))?;
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(RECORDING_SUFFIX))
        })
        .collect();
    found.sort();
    if found.is_empty() {
        return Err(format!(
            "There are no recordings (*{RECORDING_SUFFIX}) in {}",
            folder.display()
        ));
    }
    Ok(found)
}

/// Take every recording in `folder` again on `desktop`, reading text for
/// the check for secrets with `recognize`. `Err` when the folder holds no
/// recordings or can't be read.
pub fn run(
    folder: &Path,
    desktop: &mut dyn Desktop,
    recognize: &mut Recognize<'_>,
) -> Result<Report, String> {
    let mut report = Report::default();
    for path in recordings(folder)? {
        let outcome = one(folder, &path, desktop, recognize);
        report.outcomes.push(outcome);
    }
    let count = |f: fn(&Outcome) -> bool| report.outcomes.iter().filter(|o| f(o)).count();
    tracing::info!(
        "Reshoot: {} recordings, {} taken again, {} for a person, {} not found, {} failed",
        report.outcomes.len(),
        count(|o| matches!(o, Outcome::Retaken { .. })),
        count(|o| matches!(o, Outcome::NeedsPerson { .. })),
        count(|o| matches!(o, Outcome::NotFound { .. })),
        count(|o| matches!(o, Outcome::Failed { .. })),
    );
    Ok(report)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// What becomes of one recording.
fn one(
    folder: &Path,
    path: &Path,
    desktop: &mut dyn Desktop,
    recognize: &mut Recognize<'_>,
) -> Outcome {
    let recording = match Recording::read(path) {
        Ok(r) => r,
        Err(why) => {
            return Outcome::Failed {
                file: file_name(path),
                why,
            }
        }
    };
    let image = recording.image.clone();
    let person = |hold| Outcome::NeedsPerson {
        image: image.clone(),
        hold,
    };
    // Before anything is grabbed: a box is for a person to place.
    if recording.has_boxes() {
        return person(Hold::Boxes);
    }
    let taken = match crate::retake::take(&recording, desktop) {
        Ok(t) => t,
        Err(Untaken::Refused(r)) => {
            return Outcome::NotFound {
                image,
                what: vec![r.describe()],
            }
        }
        Err(Untaken::Failed(why)) => {
            return Outcome::Failed {
                file: image,
                why: format!("the screen couldn't be read: {why}"),
            }
        }
    };
    let placement = &taken.placement;
    if !placement.unplaced.is_empty() {
        return Outcome::NotFound {
            image,
            what: placement.unplaced.iter().map(|u| u.describe()).collect(),
        };
    }
    let frames: Vec<(crate::anchors::Rect, u32)> = taken
        .windows
        .iter()
        .map(|s| {
            let (x, y, w, h) = s.window.rect;
            (crate::anchors::Rect::new(x, y, w, h), s.window.pid)
        })
        .collect();
    if crate::retake::window_over(placement, &frames) {
        return person(Hold::WindowOver);
    }
    let r = placement.region;
    let area = crate::display::Rect::new(r.x, r.y, r.width as u32, r.height as u32);
    let Some(shot) = crate::display::crop(&taken.screen, area) else {
        return Outcome::NotFound {
            image,
            what: vec![crate::retake::Refusal::OffScreen.describe()],
        };
    };
    let (w, h) = (shot.width, shot.height);
    let pixels = crate::export::flatten_annotations(&shot.pixels, w, h, &placement.annotations);
    match crate::scan::scan_with(|p, w, h| recognize(p, w, h), &pixels, w, h) {
        Ok(hits) if !hits.is_empty() => {
            return person(Hold::Secrets(crate::scan::summary(&hits)));
        }
        Ok(_) => {}
        Err(OcrError::NoEngine(_)) => return person(Hold::NoEngine),
        Err(OcrError::Failed(why)) => {
            tracing::warn!("Couldn't check a retake for secrets: {why}");
            return person(Hold::Unchecked);
        }
    }
    let target = folder.join(&recording.image);
    if let Err(why) = crate::export::write_image(&target, &pixels, w, h, None) {
        return Outcome::Failed { file: image, why };
    }
    // A signature kept beside the old picture describes a file that is
    // gone: what reshoot writes is never signed.
    let _ = std::fs::remove_file(crate::signing::sidecar_path(&target));
    Outcome::Retaken {
        image,
        followed: placement.followed,
        marks: recording.annotations.len(),
    }
}

/// Whether there is a desktop to take pictures of: an interactive session,
/// unlocked, showing its own desktop. `Err` says why not.
#[cfg(target_os = "windows")]
pub fn interactive_desktop() -> Result<(), String> {
    use windows::Win32::System::StationsAndDesktops::{
        CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_CONTROL_FLAGS,
        DESKTOP_READOBJECTS, UOI_NAME,
    };
    let no_desktop = "There is no desktop to take pictures of: the session is locked, nobody \
                      is signed in, or this runs as a service. Reshoot needs a signed-in, \
                      unlocked desktop";
    // SAFETY: the desktop handle is closed before returning.
    unsafe {
        let Ok(desk) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)
        else {
            return Err(no_desktop.to_string());
        };
        let mut name = [0u16; 64];
        let mut needed = 0u32;
        let read = GetUserObjectInformationW(
            windows::Win32::Foundation::HANDLE(desk.0),
            UOI_NAME,
            Some(name.as_mut_ptr() as *mut std::ffi::c_void),
            (name.len() * 2) as u32,
            Some(&mut needed as *mut u32),
        );
        let _ = CloseDesktop(desk);
        if read.is_ok() {
            let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            let name = String::from_utf16_lossy(&name[..len]);
            if !name.eq_ignore_ascii_case("Default") {
                return Err(no_desktop.to_string());
            }
        }
    }
    Ok(())
}

/// Windows only in 3.0.
#[cfg(not(target_os = "windows"))]
pub fn interactive_desktop() -> Result<(), String> {
    Ok(())
}
