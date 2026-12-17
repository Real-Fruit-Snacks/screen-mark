//! Imgur upload: what is refused before anything is sent.

use screen_mark::upload::{check_size, upload_to_imgur, IMGUR_MAX_BYTES};

#[test]
fn a_png_is_taken_up_to_imgurs_limit_and_not_a_byte_more() {
    assert_eq!(IMGUR_MAX_BYTES, 10_000_000);
    assert!(check_size(IMGUR_MAX_BYTES).is_ok());
    let err = check_size(IMGUR_MAX_BYTES + 1).unwrap_err();
    assert!(err.contains("Imgur takes images up to 10 MB"), "{err}");
}

#[test]
fn a_png_over_the_limit_is_refused_before_it_is_sent() {
    // No client ID and no network needed: the size is checked first, on
    // the PNG itself, before base64 makes it a third bigger.
    let png = vec![0u8; IMGUR_MAX_BYTES + 1];
    let err = upload_to_imgur(&png, "").unwrap_err();
    assert!(err.contains("10 MB"), "{err}");
}
