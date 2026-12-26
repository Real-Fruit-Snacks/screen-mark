//! The region grab scrolling capture takes 10 to 20 times a second, on the
//! real Windows desktop. Clamping and refusing need no pixels. The tests
//! that grab read whatever is on your screen, so they run only when asked
//! for by name with `--ignored`, as CI does.

#![cfg(target_os = "windows")]

use screen_mark::capture::{create_capturer, CaptureError, CapturedScreen};
use screen_mark::display::Rect;
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

/// The virtual desktop, every monitor included.
fn desktop() -> Rect {
    // SAFETY: takes and returns plain numbers.
    unsafe {
        Rect::new(
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN) as u32,
            GetSystemMetrics(SM_CYVIRTUALSCREEN) as u32,
        )
    }
}

/// The whole desktop grabbed, or `None` with a note when it can't be read.
fn whole_desktop() -> Option<CapturedScreen> {
    match create_capturer().unwrap().capture_all_screens() {
        Ok(mut screens) if !screens.is_empty() => Some(screens.remove(0)),
        other => {
            eprintln!("can't read the desktop, skipping: {:?}", other.err());
            None
        }
    }
}

#[test]
fn a_region_is_clamped_to_the_desktop() {
    let d = desktop();
    let capturer = create_capturer().unwrap();

    let inside = Rect::new(d.x + 10, d.y + 20, 64, 48);
    assert_eq!(capturer.region(inside).unwrap().rect(), inside);

    let past_top_left = Rect::new(d.x - 20, d.y - 30, 100, 100);
    assert_eq!(
        capturer.region(past_top_left).unwrap().rect(),
        Rect::new(d.x, d.y, 80, 70)
    );

    let right = d.x + d.w as i32;
    let bottom = d.y + d.h as i32;
    let past_bottom_right = Rect::new(right - 40, bottom - 10, 100, 100);
    assert_eq!(
        capturer.region(past_bottom_right).unwrap().rect(),
        Rect::new(right - 40, bottom - 10, 40, 10)
    );

    let everything = Rect::new(d.x - 500, d.y - 500, d.w + 1000, d.h + 1000);
    assert_eq!(capturer.region(everything).unwrap().rect(), d);
}

#[test]
fn a_region_off_the_desktop_is_refused() {
    let d = desktop();
    let capturer = create_capturer().unwrap();
    for off in [
        Rect::new(d.x + d.w as i32, d.y, 50, 50),
        Rect::new(d.x - 50, d.y, 50, 50),
        Rect::new(d.x, d.y + d.h as i32, 50, 50),
    ] {
        assert!(
            matches!(capturer.region(off).err(), Some(CaptureError::OffDesktop)),
            "{off:?}"
        );
    }
}

/// Skips, and says so, when the desktop can't be read, as while the
/// workstation is locked or on a service account.
#[test]
#[ignore = "reads the screen"]
fn a_region_grab_is_the_size_and_place_asked_and_opaque() {
    if whole_desktop().is_none() {
        return;
    }
    let d = desktop();
    let asked = Rect::new(d.x + 10, d.y + 20, 64, 48);
    let mut grabber = create_capturer().unwrap().region(asked).unwrap();
    for _ in 0..3 {
        let shot = grabber.grab().unwrap();
        assert_eq!((shot.width, shot.height), (64, 48));
        assert_eq!((shot.x_offset, shot.y_offset), (asked.x, asked.y));
        assert_eq!(shot.pixels.len(), 64 * 48 * 4);
        assert!(shot.pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        assert!(shot.scale_factor >= 1.0);
    }
}

/// The pixels are the screen's: the same as the whole-desktop grab cut to
/// the region. Run by hand on a quiet desktop (a clock or a video in the
/// area changes between the two grabs).
#[test]
#[ignore = "needs an unlocked desktop that holds still between two grabs"]
fn a_region_grab_holds_the_same_pixels_as_the_whole_desktop() {
    let whole = whole_desktop().expect("the desktop can't be read");
    let d = desktop();
    let r = Rect::new(d.x + 100, d.y + 100, 300, 200);
    let mut grabber = create_capturer().unwrap().region(r).unwrap();
    let shot = grabber.grab().unwrap();
    let cut = screen_mark::display::crop(&whole, r).unwrap();
    let same = shot
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(cut.pixels.as_chunks::<4>().0)
        .filter(|(a, b)| a == b)
        .count();
    let all = (r.w * r.h) as usize;
    assert!(same * 100 >= all * 99, "{same} of {all} pixels equal");
}
