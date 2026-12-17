//! Starting a scrolling capture from the capture overlay (the Scrolling
//! capture button, its key, or an area picked from the tray or hotkey):
//! whether it can start, and if not, why, in a sentence for the toast.

use crate::state::OverlayState;
use crate::stitch::{MIN_HEIGHT, MIN_WIDTH};

impl OverlayState {
    /// Why a scrolling capture of the selection can't start now; `None`
    /// when it can.
    ///
    /// Marks drawn before it are refused rather than carried along: they
    /// would belong to the first screenful only, and the stitched image
    /// opens in the editor to be marked up as a whole.
    pub fn scroll_refusal(&self) -> Option<String> {
        if self.editing() {
            return Some(
                "Scrolling capture works on the screen, not on an image being marked up"
                    .to_string(),
            );
        }
        if let Err(e) = crate::scroll_input::availability() {
            return Some(e.to_string());
        }
        let Some(area) = self.selection_on_screen() else {
            return Some("Draw the part of the window that scrolls first".to_string());
        };
        if area.w < MIN_WIDTH || area.h < MIN_HEIGHT {
            return Some(format!(
                "That area is too small for a scrolling capture: it needs at least \
                 {MIN_WIDTH} \u{00d7} {MIN_HEIGHT} pixels"
            ));
        }
        if !self.annotations.is_empty() {
            return Some(
                "Marks don't carry into a scrolling capture: undo them first, then mark up \
                 the stitched image"
                    .to_string(),
            );
        }
        None
    }
}
