//! The secret scanner, on made-up OCR pages: what it flags, what it lets
//! through, and where it says each hit is.

use screen_mark::ocr::{Bounds, Line, OcrError, Page, Word};
use screen_mark::scan::{card_like, find, luhn, scan_with, summary, Hit, Kind};

const CHAR_W: f32 = 10.0;
const LINE_H: f32 = 20.0;

/// A page as OCR would read these lines: words split at spaces, each
/// character 10 px wide, a space between words, lines 20 px apart.
fn page(lines: &[&str]) -> Page {
    Page {
        lines: lines
            .iter()
            .enumerate()
            .map(|(row, text)| {
                let mut x = 0.0;
                let words = text
                    .split(' ')
                    .filter(|w| !w.is_empty())
                    .map(|w| {
                        let width = w.chars().count() as f32 * CHAR_W;
                        let word =
                            Word::new(w, Bounds::new(x, row as f32 * LINE_H, width, LINE_H - 4.0));
                        x += width + CHAR_W;
                        word
                    })
                    .collect();
                Line::from_words(words)
            })
            .collect(),
    }
}

/// The box the words of `line` from `first` to `last` take up.
fn words_box(p: &Page, line: usize, first: usize, last: usize) -> Bounds {
    let words = &p.lines[line].words;
    words[first].bounds.union(&words[last].bounds)
}

fn kinds(lines: &[&str]) -> Vec<Kind> {
    find(&page(lines)).iter().map(|h| h.kind).collect()
}

fn one(line: &str) -> Vec<Kind> {
    kinds(&[line])
}

#[test]
fn luhn_and_card_networks() {
    let digits = |s: &str| -> Vec<u8> { s.bytes().map(|b| b - b'0').collect() };
    assert!(luhn(&digits("4111111111111111")));
    assert!(!luhn(&digits("4111111111111112")));
    assert!(luhn(&digits("0")));
    assert!(!luhn(&[]));
    for card in [
        "4111111111111111", // Visa
        "4222222222222",    // Visa, 13 digits
        "5555555555554444", // Mastercard
        "2223003122003222", // Mastercard, 2-series
        "378282246310005",  // American Express
        "6011111111111117", // Discover
        "3530111333300000", // JCB
        "30569309025904",   // Diners Club
    ] {
        assert!(card_like(&digits(card)), "{card}");
    }
    for not_card in [
        "1234567890123452",  // passes Luhn, no network starts with 1
        "7111111111111111",  // no network starts with 7
        "411111111111",      // 12 digits
        "41111111111111111", // Visa is never 17 digits
        "37828224631000",    // Amex is 15 digits
        "5155555555554449",  // Mastercard prefix, fails Luhn
    ] {
        assert!(!card_like(&digits(not_card)), "{not_card}");
    }
}

#[test]
fn a_card_number_split_into_words_is_one_hit_over_those_words() {
    let p = page(&["Card: 4111 1111 1111 1111 exp 12/29"]);
    let hits = find(&p);
    assert_eq!(
        hits,
        [Hit {
            kind: Kind::CardNumber,
            bounds: words_box(&p, 0, 1, 4)
        }]
    );
}

#[test]
fn card_numbers_in_their_usual_shapes_are_found() {
    for line in [
        "5555-5555-5555-4444",
        "Amex 3782 822463 10005 on file",
        "Pay with 4012888888881881.",
        "card=6011111111111117",
        "2223 0031 2200 3222",
    ] {
        assert_eq!(one(line), [Kind::CardNumber], "{line}");
    }
    // A reference number in front doesn't hide the card behind it.
    let p = page(&["Ref 1234 4111 1111 1111 1111"]);
    assert_eq!(
        find(&p),
        [Hit {
            kind: Kind::CardNumber,
            bounds: words_box(&p, 0, 2, 5)
        }]
    );
}

#[test]
fn numbers_that_are_not_card_numbers_are_left_alone() {
    for line in [
        "4111 1111 1111 1112",         // fails Luhn
        "4111 1111 1111",              // too short
        "Order 1734300000000 shipped", // a timestamp
        "ID4111111111111111",          // glued to letters
        "41 11 11 11 11 11 11 11",     // groups too small to be a card's
        "Phone +1 800 555 0199",
        "Invoice 2024-12-16 total 1,234.56",
    ] {
        assert_eq!(one(line), [], "{line}");
    }
}

#[test]
fn a_private_key_is_one_hit_over_the_whole_block() {
    let lines = [
        "Here is the deploy key:",
        "-----BEGIN RSA PRIVATE KEY-----",
        "MIIEowIBAAKCAQEAvRk2c9TjpQ0mH7wXcV1aZ3bLkF8eN4uYgW6sJdP2oQrT5yUi",
        "Proc-Type: 4,ENCRYPTED",
        "x8Zq3LmN7pB2vC9dF4gH6jK1lP0oI5uY8tR3eW2qA7sD4fG6hJ9kL1zX3cV5bN8m",
        "Q2w==",
        "-----END RSA PRIVATE KEY-----",
        "Rotate it after use.",
    ];
    let p = page(&lines);
    let hits = find(&p);
    let block = (1..=6)
        .map(|l| p.lines[l].bounds().unwrap())
        .reduce(|a, b| a.union(&b))
        .unwrap();
    assert_eq!(
        hits,
        [Hit {
            kind: Kind::PrivateKey,
            bounds: block
        }],
        "the block, and nothing for its lines one by one"
    );
}

#[test]
fn a_key_cut_off_by_the_crop_still_covers_what_is_there() {
    let p = page(&[
        "----- BEGIN OPENSSH PRIVATE KEY -----",
        "b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW",
        "QyNTUxOQAAACDx3Kq9mWvJ2Tz8hY5cL1bN0pR7sE4uF6gD9aZ2kM3jXwAAAJiF4c7Hhe",
        "See the docs for more about keys and how to rotate them.",
    ]);
    let hits = find(&p);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].kind, Kind::PrivateKey);
    let shown = (0..=2)
        .map(|l| p.lines[l].bounds().unwrap())
        .reduce(|a, b| a.union(&b))
        .unwrap();
    assert_eq!(hits[0].bounds, shown, "up to the last line of the key");
    // PuTTY's own format.
    assert_eq!(
        kinds(&[
            "PuTTY-User-Key-File-3: ssh-ed25519",
            "Encryption: none",
            "Public-Lines: 2",
            "AAAAC3NzaC1lZDI1NTE5AAAAIHk",
            "Private-Lines: 1",
            "AAAAIE3vZp9QwXc7HkL2mN5bR8tY1uI4oP6aS9dF2gJ5hK8",
            "Private-MAC: 4f2b9c1d8e7a6b5c4d3e2f1a0b9c8d7e",
        ]),
        [Kind::PrivateKey]
    );
}

#[test]
fn public_keys_and_certificates_are_not_secret() {
    assert_eq!(
        kinds(&[
            "-----BEGIN PUBLIC KEY-----",
            "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAvRk2c9TjpQ0mH7wXcV1aZ3b",
            "-----END PUBLIC KEY-----",
            "-----BEGIN CERTIFICATE-----",
            "MIIDdzCCAl+gAwIBAgIEAgAAuTANBgkqhkiG9w0BAQUFADBaMQswCQYDVQQGEwJJRTES",
            "-----END CERTIFICATE-----",
        ]),
        []
    );
}

#[test]
fn api_keys_and_tokens_are_found() {
    // All made up, and split with concat! so that no key-shaped string
    // sits in the source for secret scanners to report.
    for line in [
        "aws_access_key_id AKIAIOSFODNN7EXAMPLE",
        concat!(
            "GITHUB_TOKEN is gh",
            "p_wWPw5k4aXcaT4fNP0UcnZwJUVFk6LO0pINUx"
        ),
        concat!(
            "github_",
            "pat_11ABCDEFG0123456789_abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTU"
        ),
        concat!("gl", "pat-xYz12AbCdEfGhIjKlMnO"),
        concat!(
            "xo",
            "xb-123456789012-1234567890123-AbCdEfGhIjKlMnOpQrStUvWx"
        ),
        concat!("stripe sk_", "live_4eC39HqLyjWDarjtT1zdp7dc"),
        concat!("key AI", "zaSyA1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q"),
        concat!("sk-", "proj-Ab12Cd34Ef56Gh78Ij90Kl12Mn34Op56"),
        concat!("np", "m_aBcDeFgHiJkLmNoPqRsTuVwXyZ0123456789"),
        concat!(
            "https://hooks.sl",
            "ack.com/services/T00000000/B00000000/XXXXXXXXXXXXXXXXXXXXXXXX"
        ),
        concat!(
            "ey",
            "JhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.",
            "ey",
            "JzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U"
        ),
        "Authorization: Bearer 8f3kQ2mZ9xL1pW7vR4tY6uB0nC5aD3eF",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        "secret: Zt8Kq2Lm9Xp4Vb7Nc1Rw5Ty3Hj6Gf0Ds",
    ] {
        let found = one(line);
        assert!(
            found == [Kind::Token] || found == [Kind::Password],
            "{line}: {found:?}"
        );
    }
}

#[test]
fn a_capital_i_read_as_a_small_l_still_matches() {
    // What Windows OCR made of AKIAIOSFODNN7EXAMPLE in its own font.
    assert_eq!(one("AWS key AKIAlOSFODNN7EXAMPLE in use"), [Kind::Token]);
    assert_eq!(one("AKlAIOSFODNN7EXAMPLE"), [Kind::Token]);
    assert_eq!(one("AWS key AKIAlOSFODNN7EXAMPLe in use"), []);
}

#[test]
fn a_token_inside_a_longer_word_covers_that_word() {
    let p = page(&["export AWS_KEY=AKIAIOSFODNN7EXAMPLE # prod"]);
    assert_eq!(
        find(&p),
        [Hit {
            kind: Kind::Token,
            bounds: p.lines[0].words[1].bounds
        }]
    );
}

#[test]
fn strings_that_only_look_long_are_left_alone() {
    for line in [
        "commit 3f2c9d1e8b7a6f5e4d3c2b1a0f9e8d7c6b5a4f3e",
        "id 123e4567-e89b-12d3-a456-426614174000",
        "sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
        "AbstractSingletonProxyFactoryBean2024Impl",
        "getUserAccountSettingsByIdAndTenant42",
        "https://github.com/Real-Fruit-Snacks/screen-mark/pull/123",
        "screen-mark-2.5.1-x86_64-pc-windows-msvc.zip",
        "AKIAIOSFODNN7EXAMPL",        // one short
        "ghp_shorttoken",             // too short
        "risk-assessment-2024-final", // sk- inside a word
        "THE_QUICK_BROWN_FOX_JUMPS_OVER_THE_LAZY_DOG_42",
        "Bearer token required",
    ] {
        assert_eq!(one(line), [], "{line}");
    }
}

#[test]
fn passwords_given_to_settings_and_urls_are_found() {
    for line in [
        "DB_PASSWORD=hunter2hunter2",
        "\"api_key\": \"q8Lm2Xz9Pw4Rt7Ys\",",
        "password: correct-horse-battery",
        "client_secret = 8c1f4b7e2a9d",
        "postgres://admin:s3cr3tPass@db.internal:5432/app",
        "SharedAccessKey=Qm9vYmF6OTg3NjU0MzIxYWJjZGVm",
    ] {
        assert_eq!(one(line), [Kind::Password], "{line}");
    }
    // The hit is the value, not the setting's name.
    let p = page(&["DB_PASSWORD = hunter2hunter2 # local"]);
    assert_eq!(
        find(&p),
        [Hit {
            kind: Kind::Password,
            bounds: p.lines[0].words[2].bounds
        }]
    );
}

#[test]
fn settings_that_hold_no_password_are_left_alone() {
    for line in [
        "Password: ********",
        "Password: ••••••••••",
        "password must be at least 8 characters",
        "Tokens: unlimited",
        "max_tokens=4096",
        "password = ${DB_PASSWORD}",
        "Secret Santa: Alice Johnson",
        "Forgot your password? Reset it",
        "https://example.com:8443/path",
        "postgres://admin:${PASS}@db/app",
        "token_type: Bearer",
    ] {
        assert_eq!(one(line), [], "{line}");
    }
}

#[test]
fn email_addresses_are_found_and_lookalikes_are_not() {
    let p = page(&["Contact jane.doe+work@example.co.uk today"]);
    assert_eq!(
        find(&p),
        [Hit {
            kind: Kind::Email,
            bounds: p.lines[0].words[1].bounds
        }]
    );
    assert_eq!(one("<ops@corp-mail.example.org>"), [Kind::Email]);
    for line in [
        "user@localhost",
        "ping @handle about it",
        "lodash@4.17.21",
        "name@domain.",
        "@ example.com",
        "a@b.c",
    ] {
        assert_eq!(one(line), [], "{line}");
    }
}

#[test]
fn one_word_that_matches_twice_is_one_hit() {
    // The URL's password also looks like an email address.
    assert_eq!(
        one("mysql://root:p4ssw0rd@db.example.com/prod"),
        [Kind::Password]
    );
    // A token given to a setting is a token, once.
    assert_eq!(
        one(concat!(
            "STRIPE_SECRET=sk_",
            "live_4eC39HqLyjWDarjtT1zdp7dc"
        )),
        [Kind::Token]
    );
}

#[test]
fn hits_come_top_to_bottom_with_their_own_boxes() {
    let p = page(&[
        "nothing here",
        "mail ops@example.com and card 4111 1111 1111 1111",
        "",
        concat!("token gh", "p_wWPw5k4aXcaT4fNP0UcnZwJUVFk6LO0pINUx"),
    ]);
    let hits = find(&p);
    let got: Vec<Kind> = hits.iter().map(|h| h.kind).collect();
    assert_eq!(got, [Kind::Email, Kind::CardNumber, Kind::Token]);
    assert_eq!(hits[0].bounds, p.lines[1].words[1].bounds);
    assert_eq!(hits[1].bounds, words_box(&p, 1, 4, 7));
    assert_eq!(hits[2].bounds, p.lines[3].words[1].bounds);
}

#[test]
fn an_empty_page_has_no_hits() {
    assert_eq!(find(&Page::default()), []);
    assert_eq!(find(&page(&["", "   "])), []);
}

#[test]
fn the_summary_names_kinds_and_counts_only() {
    assert_eq!(summary(&[]), "nothing found");
    let p = page(&["4111 1111 1111 1111 ops@example.com 4012888888881881"]);
    let hits = find(&p);
    assert_eq!(summary(&hits), "3 found (card number, email address)");
}

#[test]
fn a_scan_reads_the_pixels_once_and_passes_on_ocr_errors() {
    let pixels = vec![255u8; 4 * 3 * 4];
    let mut reads = 0;
    let hits = scan_with(
        |px, w, h| {
            reads += 1;
            assert_eq!((px.len(), w, h), (48, 4, 3));
            Ok(page(&["card 4111 1111 1111 1111"]))
        },
        &pixels,
        4,
        3,
    )
    .unwrap();
    assert_eq!(reads, 1);
    assert_eq!(hits.len(), 1);
    let none = scan_with(
        |_, _, _| Err(OcrError::NoEngine("install one".into())),
        &pixels,
        4,
        3,
    );
    assert_eq!(none, Err(OcrError::NoEngine("install one".into())));
}

#[test]
fn the_area_to_redact_covers_the_hit_with_room_to_spare() {
    let hit = Hit {
        kind: Kind::CardNumber,
        bounds: Bounds::new(10.4, 20.6, 100.0, 18.0),
    };
    // 3 px around 18 px text, out to whole pixels.
    assert_eq!(
        hit.redact_area(500, 500),
        Bounds::new(7.0, 17.0, 107.0, 25.0)
    );
    // Small text still gets 2 px; nothing past the image's edges.
    let small = Hit {
        kind: Kind::Email,
        bounds: Bounds::new(1.0, 1.0, 30.0, 6.0),
    };
    assert_eq!(small.redact_area(30, 8), Bounds::new(0.0, 0.0, 30.0, 8.0));
    // A key block pads by a line's worth, not by its whole height.
    let block = Hit {
        kind: Kind::PrivateKey,
        bounds: Bounds::new(100.0, 100.0, 600.0, 300.0),
    };
    assert_eq!(
        block.redact_area(1000, 1000),
        Bounds::new(96.0, 96.0, 608.0, 308.0)
    );
}
