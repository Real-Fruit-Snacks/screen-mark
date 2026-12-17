//! The secret scanner: what in a capture looks like a private key, an API
//! key or token, a password, a card number or an email address, and where
//! it is.
//!
//! It works on OCR's words and their places (`ocr::Page`), not flat text,
//! so every hit comes with a box in the image, ready to outline or cover
//! with a Redact box. A hit covers whole words: a token inside a longer
//! word (`key=AKIA...`) gets that whole word's box. A hit can span several
//! words (a card number with spaces), and a private key's hit is its whole
//! block, not only its header line.
//!
//! A `Hit` holds no text: what matched is never kept, shown or logged. The
//! log gets how many hits there were and their kinds.
//!
//! The scanner reads what OCR read, so it misses what OCR misreads, and its
//! shapes are loose on purpose: a false alarm costs a key press, a miss
//! costs a leak.

use std::time::Instant;

use crate::ocr::{Bounds, Line, OcrError, Page};

/// What a hit looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// A PEM (`-----BEGIN ... PRIVATE KEY-----`) or PuTTY key block.
    PrivateKey,
    /// 13 to 19 digits with a card network's prefix that pass the Luhn
    /// check.
    CardNumber,
    /// A known API key or token shape (AWS, GitHub, Slack, Stripe, JWT and
    /// more), a bearer token, or a long random-looking string.
    Token,
    /// A value given to a password, secret, token or key setting, or the
    /// password in a URL.
    Password,
    Email,
}

impl Kind {
    /// What the overlay calls it.
    pub fn label(self) -> &'static str {
        match self {
            Kind::PrivateKey => "private key",
            Kind::CardNumber => "card number",
            Kind::Token => "API key or token",
            Kind::Password => "password or secret",
            Kind::Email => "email address",
        }
    }
}

/// Something that looks secret, and the box around it in the image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub kind: Kind,
    /// The words' boxes as OCR gave them, in the scanned image's pixels.
    pub bounds: Bounds,
}

impl Hit {
    /// The area a Redact box needs to hide the hit: OCR's boxes hug the
    /// letters, so this adds a sixth of the text's height on every side (2
    /// px at least) for anti-aliased edges, and rounds out to whole pixels,
    /// clamped to a `width` x `height` image.
    pub fn redact_area(&self, width: u32, height: u32) -> Bounds {
        let b = self.bounds;
        let line = if matches!(self.kind, Kind::PrivateKey) {
            // A block's height is many lines; pad by a line's worth.
            (b.height / 4.0).min(24.0)
        } else {
            b.height
        };
        let pad = (line / 6.0).max(2.0);
        let x0 = (b.x - pad).floor().max(0.0);
        let y0 = (b.y - pad).floor().max(0.0);
        let x1 = (b.right() + pad).ceil().min(width as f32);
        let y1 = (b.bottom() + pad).ceil().min(height as f32);
        Bounds::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }
}

/// Read the pixels about to leave (Redact boxes already applied, cropped)
/// and find what looks secret in them. Runs OCR, so it belongs on a worker
/// thread. An error means nothing was scanned; `OcrError::NoEngine` means
/// nothing can be until an engine is installed.
pub fn scan(pixels: &[u8], width: u32, height: u32) -> Result<Vec<Hit>, OcrError> {
    scan_with(crate::ocr::recognize, pixels, width, height)
}

/// `scan` with `recognize` in place of the system's OCR.
pub fn scan_with(
    recognize: impl FnOnce(&[u8], u32, u32) -> Result<Page, OcrError>,
    pixels: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<Hit>, OcrError> {
    let started = Instant::now();
    let page = recognize(pixels, width, height)?;
    let hits = find(&page);
    tracing::info!(
        "Scanned {width} x {height} for secrets in {} ms: {}",
        started.elapsed().as_millis(),
        summary(&hits)
    );
    Ok(hits)
}

/// How many hits there are and of which kinds, never what they say:
/// "nothing found", or "3 found (card number, email address)".
pub fn summary(hits: &[Hit]) -> String {
    if hits.is_empty() {
        return "nothing found".to_string();
    }
    let mut kinds: Vec<Kind> = hits.iter().map(|h| h.kind).collect();
    kinds.sort();
    kinds.dedup();
    let names: Vec<&str> = kinds.iter().map(|k| k.label()).collect();
    format!("{} found ({})", hits.len(), names.join(", "))
}

/// What looks secret on a page, top to bottom.
pub fn find(page: &Page) -> Vec<Hit> {
    let mut found: Vec<(Kind, Span)> = Vec::new();
    // Public keys and certificates are long base64 too, and not secret.
    let mut covered = std::collections::HashSet::new();
    for (from, to, block) in blocks(&page.lines) {
        let span = Span::Lines { from, to };
        match block {
            Block::Private { .. } => found.push((Kind::PrivateKey, span)),
            Block::Public => covered.extend(span.words(&page.lines)),
        }
    }
    for (index, line) in page.lines.iter().enumerate() {
        let text = LineText::of(line);
        let rules: [(Kind, Rule); 4] = [
            (Kind::CardNumber, card_numbers),
            (Kind::Token, tokens),
            (Kind::Password, passwords),
            (Kind::Email, emails),
        ];
        for (kind, rule) in rules {
            for range in rule(&text.chars) {
                if let Some((first, last)) = text.words_in(range) {
                    found.push((
                        kind,
                        Span::Words {
                            line: index,
                            first,
                            last,
                        },
                    ));
                }
            }
        }
    }
    // Most specific first; a hit whose words an earlier one already covers
    // adds nothing (a key block's lines look like tokens, a URL's password
    // like an email address).
    found.sort_by_key(|(kind, _)| *kind);
    let mut hits = Vec::new();
    for (kind, span) in found {
        let words = span.words(&page.lines);
        if words.iter().all(|w| covered.contains(w)) {
            continue;
        }
        let Some(bounds) = words
            .iter()
            .map(|&(l, w)| page.lines[l].words[w].bounds)
            .reduce(|a, b| a.union(&b))
        else {
            continue;
        };
        covered.extend(words);
        hits.push(Hit { kind, bounds });
    }
    hits.sort_by(|a, b| {
        a.bounds
            .y
            .total_cmp(&b.bounds.y)
            .then(a.bounds.x.total_cmp(&b.bounds.x))
    });
    hits
}

/// Finds hits in a line's characters: their ranges, end exclusive.
type Rule = fn(&[char]) -> Vec<(usize, usize)>;

/// Which words a hit covers.
enum Span {
    /// Words `first..=last` of one line.
    Words {
        line: usize,
        first: usize,
        last: usize,
    },
    /// Every word of lines `from..=to`.
    Lines { from: usize, to: usize },
}

impl Span {
    fn words(&self, lines: &[Line]) -> Vec<(usize, usize)> {
        match *self {
            Span::Words { line, first, last } => (first..=last).map(|w| (line, w)).collect(),
            Span::Lines { from, to } => (from..=to)
                .flat_map(|l| (0..lines[l].words.len()).map(move |w| (l, w)))
                .collect(),
        }
    }
}

/// A line's words as one run of characters with a space between words,
/// and which word each character came from.
struct LineText {
    chars: Vec<char>,
    owner: Vec<Option<usize>>,
}

impl LineText {
    fn of(line: &Line) -> Self {
        let mut chars = Vec::new();
        let mut owner = Vec::new();
        for (i, word) in line.words.iter().enumerate() {
            if i > 0 {
                chars.push(' ');
                owner.push(None);
            }
            for c in word.text.chars() {
                chars.push(c);
                owner.push(Some(i));
            }
        }
        Self { chars, owner }
    }

    /// The first and last word that characters `start..end` touch.
    fn words_in(&self, (start, end): (usize, usize)) -> Option<(usize, usize)> {
        let words: Vec<usize> = self.owner[start..end.min(self.owner.len())]
            .iter()
            .flatten()
            .copied()
            .collect();
        Some((*words.first()?, *words.last()?))
    }
}

fn starts_here(chars: &[char], i: usize) -> bool {
    i == 0 || !chars[i - 1].is_alphanumeric()
}

fn ends_here(chars: &[char], end: usize) -> bool {
    end >= chars.len() || !chars[end].is_alphanumeric()
}

/// Whether `chars` has `word` at `i`, matching case when `case` is true.
/// A capital I also matches a small L, which OCR often reads in its place:
/// the two look alike in most screen fonts.
fn has_at(chars: &[char], i: usize, word: &str, case: bool) -> bool {
    let mut n = 0;
    for (k, w) in word.chars().enumerate() {
        match chars.get(i + k) {
            Some(c) if *c == w || (!case && c.eq_ignore_ascii_case(&w)) || ocr_i(w, *c) => n += 1,
            _ => return false,
        }
    }
    n > 0
}

/// Whether `read` is OCR's reading of `wanted`, when that is a capital I.
fn ocr_i(wanted: char, read: char) -> bool {
    wanted == 'I' && read == 'l'
}

/// How far from `start` characters keep `ok`.
fn run_end(chars: &[char], start: usize, ok: impl Fn(char) -> bool) -> usize {
    let mut end = start;
    while end < chars.len() && ok(chars[end]) {
        end += 1;
    }
    end
}

// ----- Private keys ------------------------------------------------------

/// The line's text in capitals with no spaces, which is how OCR's
/// spacing of `-----BEGIN RSA PRIVATE KEY-----` can be compared.
fn squashed(line: &Line) -> String {
    line.text
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_uppercase)
        .collect()
}

/// A block of key material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    /// A private key: PEM, or PuTTY's own format.
    Private { putty: bool },
    /// Any other PEM block: a public key, a certificate.
    Public,
}

/// Whether a line starts with the dashes of a PEM armour line, as OCR
/// might read them.
fn armour(sq: &str) -> bool {
    sq.starts_with(['-', '—', '–', '_', '~'])
}

fn block_begins(sq: &str) -> Option<Block> {
    if sq.contains("BEGIN") && sq.contains("PRIVATEKEY") {
        Some(Block::Private { putty: false })
    } else if sq.starts_with("PUTTY-USER-KEY-FILE") {
        Some(Block::Private { putty: true })
    } else if armour(sq) && sq.contains("BEGIN") {
        Some(Block::Public)
    } else {
        None
    }
}

fn block_ends(sq: &str, block: Block) -> bool {
    match block {
        Block::Private { putty: true } => sq.starts_with("PRIVATE-MAC"),
        Block::Private { putty: false } => sq.contains("END") && sq.contains("PRIVATEKEY"),
        Block::Public => armour(sq) && sq.contains("END"),
    }
}

/// A line inside a key block: base64 (allowing an OCR slip or two), or a
/// header such as `Proc-Type:` or `Private-Lines:`.
fn key_body(line: &Line) -> bool {
    let text = line.text.trim();
    let squashed: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    if squashed.is_empty() {
        return false;
    }
    let header = text.split_once(':').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    });
    let base64 = squashed
        .iter()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
        .count();
    let spaces = text.chars().filter(|c| c.is_whitespace()).count();
    header || (squashed.len() >= 4 && base64 * 10 >= squashed.len() * 9 && spaces <= 2)
}

/// Key blocks: `(first line, last line, what)`. A block runs from its
/// BEGIN line to its END line, or, cut off by the crop, to its last line
/// that looks like the inside of a key.
fn blocks(lines: &[Line]) -> Vec<(usize, usize, Block)> {
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let Some(block) = block_begins(&squashed(&lines[i])) else {
            i += 1;
            continue;
        };
        let mut end = i;
        for (k, line) in lines.iter().enumerate().skip(i + 1) {
            if block_ends(&squashed(line), block) {
                end = k;
                break;
            }
            if !key_body(line) {
                break;
            }
            end = k;
        }
        blocks.push((i, end, block));
        i = end + 1;
    }
    blocks
}

// ----- Card numbers ------------------------------------------------------

/// Card numbers: runs of digits, whole or in groups of three or more split
/// by single spaces or dashes, 13 to 19 digits, with a card network's
/// prefix and length, that pass the Luhn check.
fn card_numbers(chars: &[char]) -> Vec<(usize, usize)> {
    let mut groups = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let end = run_end(chars, i, |c| c.is_ascii_digit());
            groups.push((i, end));
            i = end;
        } else {
            i += 1;
        }
    }
    let mut found = Vec::new();
    let mut i = 0;
    while i < groups.len() {
        let mut j = i;
        while j + 1 < groups.len()
            && groups[j + 1].0 == groups[j].1 + 1
            && matches!(chars[groups[j].1], ' ' | '-')
        {
            j += 1;
        }
        cards_in_chain(chars, &groups[i..=j], &mut found);
        i = j + 1;
    }
    found
}

fn cards_in_chain(chars: &[char], chain: &[(usize, usize)], found: &mut Vec<(usize, usize)>) {
    let n = chain.len();
    let mut a = 0;
    'start: while a < n {
        if a > 0 || starts_here(chars, chain[0].0) {
            // 19 digits in groups of three or more is at most seven groups.
            for b in (a..n.min(a + 7)).rev() {
                if b == n - 1 && !ends_here(chars, chain[n - 1].1) {
                    continue;
                }
                let part = &chain[a..=b];
                if b > a && part.iter().any(|(s, e)| e - s < 3) {
                    continue;
                }
                let digits: Vec<u8> = part
                    .iter()
                    .flat_map(|&(s, e)| chars[s..e].iter().map(|c| *c as u8 - b'0'))
                    .collect();
                if card_like(&digits) {
                    found.push((chain[a].0, chain[b].1));
                    a = b + 1;
                    continue 'start;
                }
            }
        }
        a += 1;
    }
}

/// Whether digits have a card network's prefix and length, and pass Luhn.
pub fn card_like(d: &[u8]) -> bool {
    let n = d.len();
    if !(13..=19).contains(&n) {
        return false;
    }
    let prefix = |k: usize| d[..k].iter().fold(0u32, |v, &x| v * 10 + x as u32);
    let network = match d[0] {
        4 => matches!(n, 13 | 16 | 19),
        2 => (2221..=2720).contains(&prefix(4)) && n == 16,
        5 => match prefix(2) {
            51..=55 => n == 16,
            50 | 56..=58 => true,
            _ => false,
        },
        3 => match prefix(2) {
            34 | 37 => n == 15,
            35 => n >= 16,
            30 | 36 | 38 | 39 => n >= 14,
            _ => false,
        },
        6 => n >= 16,
        _ => false,
    };
    network && luhn(d)
}

/// The Luhn check digit test.
pub fn luhn(digits: &[u8]) -> bool {
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &d)| {
            let d = d as u32;
            if i % 2 == 1 {
                if d * 2 > 9 {
                    d * 2 - 9
                } else {
                    d * 2
                }
            } else {
                d
            }
        })
        .sum();
    !digits.is_empty() && sum.is_multiple_of(10)
}

// ----- Tokens ------------------------------------------------------------

fn alnum(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

/// Capitals and digits, and a small L for a capital I (see `has_at`).
fn upper_digit(c: char) -> bool {
    c.is_ascii_uppercase() || c.is_ascii_digit() || c == 'l'
}

fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn url_safe(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn dashed(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-'
}

fn hex(c: char) -> bool {
    c.is_ascii_hexdigit()
}

fn dotted(c: char) -> bool {
    url_safe(c) || c == '.'
}

fn path(c: char) -> bool {
    url_safe(c) || c == '/'
}

/// A token that starts with a fixed prefix.
struct Prefixed {
    prefix: &'static str,
    body: fn(char) -> bool,
    min: usize,
    max: usize,
    /// The body needs a letter and a digit: the prefix alone is too common.
    mixed: bool,
}

const fn p(prefix: &'static str, body: fn(char) -> bool, min: usize, max: usize) -> Prefixed {
    Prefixed {
        prefix,
        body,
        min,
        max,
        mixed: false,
    }
}

const fn pm(prefix: &'static str, body: fn(char) -> bool, min: usize, max: usize) -> Prefixed {
    Prefixed {
        prefix,
        body,
        min,
        max,
        mixed: true,
    }
}

/// Known key and token shapes. Lengths are loose where OCR might drop or
/// add a character.
const PREFIXED: &[Prefixed] = &[
    // AWS access key IDs.
    p("AKIA", upper_digit, 16, 16),
    p("ASIA", upper_digit, 16, 16),
    p("ABIA", upper_digit, 16, 16),
    p("ACCA", upper_digit, 16, 16),
    p("AGPA", upper_digit, 16, 16),
    p("AIDA", upper_digit, 16, 16),
    p("AIPA", upper_digit, 16, 16),
    p("ANPA", upper_digit, 16, 16),
    p("ANVA", upper_digit, 16, 16),
    p("AROA", upper_digit, 16, 16),
    p("APKA", upper_digit, 16, 16),
    p("ASCA", upper_digit, 16, 16),
    // GitHub and GitLab.
    p("ghp_", alnum, 30, 255),
    p("gho_", alnum, 30, 255),
    p("ghu_", alnum, 30, 255),
    p("ghs_", alnum, 30, 255),
    p("ghr_", alnum, 30, 255),
    p("github_pat_", word_char, 50, 255),
    p("glpat-", url_safe, 20, 255),
    // Slack.
    pm("xoxb-", dashed, 10, 255),
    pm("xoxp-", dashed, 10, 255),
    pm("xoxa-", dashed, 10, 255),
    pm("xoxr-", dashed, 10, 255),
    pm("xoxs-", dashed, 10, 255),
    pm("xoxe-", dashed, 10, 255),
    p("hooks.slack.com/services/", path, 20, 255),
    // Stripe.
    p("sk_live_", alnum, 16, 255),
    p("rk_live_", alnum, 16, 255),
    p("sk_test_", alnum, 16, 255),
    p("rk_test_", alnum, 16, 255),
    p("whsec_", alnum, 24, 255),
    // Google API keys.
    p("AIza", url_safe, 33, 37),
    // The many services whose keys start sk-.
    pm("sk-", url_safe, 20, 255),
    // Package registries, Hugging Face, SendGrid, Mailgun.
    p("npm_", alnum, 30, 255),
    p("pypi-", url_safe, 50, 255),
    p("hf_", alnum, 30, 255),
    p("SG.", dotted, 60, 255),
    p("key-", hex, 32, 32),
    // DigitalOcean and Shopify.
    p("dop_v1_", hex, 64, 64),
    p("doo_v1_", hex, 64, 64),
    p("dor_v1_", hex, 64, 64),
    p("shpat_", hex, 32, 32),
    p("shpss_", hex, 32, 32),
    p("shpca_", hex, 32, 32),
    p("shppa_", hex, 32, 32),
    // Discord webhooks.
    p("discord.com/api/webhooks/", path, 20, 255),
    p("discordapp.com/api/webhooks/", path, 20, 255),
];

/// API keys and tokens: known shapes, JWTs, bearer and basic credentials,
/// and long random-looking strings.
fn tokens(chars: &[char]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    for rule in PREFIXED {
        let len = rule.prefix.chars().count();
        for i in 0..chars.len() {
            if !starts_here(chars, i) || !has_at(chars, i, rule.prefix, true) {
                continue;
            }
            let body = i + len;
            let end = run_end(chars, body, rule.body);
            let body_len = end - body;
            let mixed = !rule.mixed
                || (chars[body..end].iter().any(|c| c.is_ascii_digit())
                    && chars[body..end].iter().any(|c| c.is_ascii_alphabetic()));
            if (rule.min..=rule.max).contains(&body_len) && ends_here(chars, end) && mixed {
                found.push((i, end));
            }
        }
    }
    found.extend(jwts(chars));
    found.extend(schemes(chars));
    found.extend(random_strings(chars));
    found
}

/// JSON Web Tokens: three base64url parts split by dots, the first (and
/// usually the second) starting `eyJ`, which is `{"` in base64.
fn jwts(chars: &[char]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    for i in 0..chars.len() {
        if !starts_here(chars, i) || !has_at(chars, i, "eyJ", true) {
            continue;
        }
        let header = run_end(chars, i, url_safe);
        if header - i < 10 || chars.get(header) != Some(&'.') {
            continue;
        }
        let payload = run_end(chars, header + 1, url_safe);
        if payload - header - 1 < 10 || chars.get(payload) != Some(&'.') {
            continue;
        }
        let signature = run_end(chars, payload + 1, url_safe);
        found.push((i, signature));
    }
    found
}

/// `Bearer <token>` and `Basic <base64>`, as in an Authorization header.
fn schemes(chars: &[char]) -> Vec<(usize, usize)> {
    let value = |c: char| c.is_ascii_alphanumeric() || "-._~+/=".contains(c);
    let mut found = Vec::new();
    for (scheme, min) in [("bearer ", 16), ("basic ", 8)] {
        for i in 0..chars.len() {
            if !starts_here(chars, i) || !has_at(chars, i, scheme, false) {
                continue;
            }
            let start = i + scheme.len();
            let end = run_end(chars, start, value);
            if end - start >= min && chars[start..end].iter().any(|c| c.is_ascii_digit()) {
                found.push((start, end));
            }
        }
    }
    found
}

/// Long strings that look random: 32 or more base64 characters with upper
/// and lower case letters and a digit, mixed the way random text is and
/// names aren't (`getUserAccountSettings2` has long runs of small letters;
/// random text seldom has more than one). Hex (hashes, commit IDs, UUIDs)
/// and URL paths don't count.
fn random_strings(chars: &[char]) -> Vec<(usize, usize)> {
    let inner = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '_' | '-');
    let mut found = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !inner(chars[i]) {
            i += 1;
            continue;
        }
        let core = run_end(chars, i, inner);
        let end = run_end(chars, core, |c| c == '=');
        if (end - core) <= 2 && looks_random(&chars[i..core]) && ends_here(chars, end) {
            found.push((i, end));
        }
        i = end.max(i + 1);
    }
    found
}

fn looks_random(s: &[char]) -> bool {
    if s.len() < 32 || s.len() > 2048 {
        return false;
    }
    let upper = s.iter().filter(|c| c.is_ascii_uppercase()).count();
    let lower = s.iter().filter(|c| c.is_ascii_lowercase()).count();
    let digits = s.iter().filter(|c| c.is_ascii_digit()).count();
    let other = s.len() - upper - lower - digits;
    if upper < 2 || lower < 2 || digits < 1 || other * 10 > s.len() {
        return false;
    }
    let class = |c: &char| {
        if c.is_ascii_uppercase() {
            0
        } else if c.is_ascii_lowercase() {
            1
        } else {
            2
        }
    };
    let classes: Vec<u8> = s
        .iter()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(class)
        .collect();
    let changes = classes.windows(2).filter(|w| w[0] != w[1]).count();
    let words = s
        .split(|c: &char| !c.is_ascii_lowercase())
        .filter(|run| run.len() >= 4)
        .count();
    changes * 4 >= s.len() && words * 16 <= s.len()
}

// ----- Passwords ---------------------------------------------------------

/// Settings whose value is secret, in lower case. `KEY` alone isn't one:
/// too many harmless settings end in it.
const SECRET_NAMES: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "apikey",
    "api_key",
    "api-key",
    "accesskey",
    "access_key",
    "privatekey",
    "private_key",
    "accountkey",
    "sharedaccesskey",
];

/// A value given to a secret setting (`DB_PASSWORD=...`, `"api_key":
/// "..."`), and the password in a URL (`postgres://user:pass@host`).
fn passwords(chars: &[char]) -> Vec<(usize, usize)> {
    let mut found = url_passwords(chars);
    let name_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let quote = |c: char| matches!(c, '"' | '\'' | '`');
    for name in SECRET_NAMES {
        for i in 0..chars.len() {
            if !has_at(chars, i, name, false) {
                continue;
            }
            // The rest of the setting's name (`_HASH`, `Value`), then its
            // separator.
            let mut j = run_end(chars, i + name.len(), name_char);
            j = run_end(chars, j, |c| c == ' ' || quote(c));
            match chars.get(j) {
                Some(':') | Some('=') => j += 1,
                _ => continue,
            }
            if matches!(chars.get(j), Some('=') | Some('>')) {
                j += 1;
            }
            let start = run_end(chars, j, |c| c == ' ' || quote(c));
            let mut end = run_end(chars, start, |c| !c.is_whitespace() && !quote(c));
            while end > start && matches!(chars[end - 1], ',' | ';' | ')') {
                end -= 1;
            }
            if secret_value(&chars[start..end]) {
                found.push((start, end));
            }
        }
    }
    found
}

/// Whether a setting's value looks like a real secret: long enough, not
/// masked (`********`), not a reference to one (`${DB_PASSWORD}`), and
/// more than a plain word.
fn secret_value(v: &[char]) -> bool {
    if v.len() < 8 {
        return false;
    }
    let masks = v
        .iter()
        .filter(|c| matches!(c, '*' | '•' | '●' | '·' | '∙' | 'x' | 'X'))
        .count();
    if masks * 2 >= v.len() || matches!(v[0], '$' | '{' | '<' | '%' | '[') {
        return false;
    }
    let word: String = v.iter().collect::<String>().to_ascii_lowercase();
    if matches!(
        word.as_str(),
        "undefined" | "required" | "optional" | "redacted"
    ) {
        return false;
    }
    let letter = v.iter().any(|c| c.is_alphabetic());
    let digit = v.iter().any(|c| c.is_ascii_digit());
    let symbol = v.iter().any(|c| !c.is_alphanumeric());
    (letter && (digit || symbol)) || v.len() >= 20
}

/// The password in `scheme://user:password@host`.
fn url_passwords(chars: &[char]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    for i in 0..chars.len() {
        if !has_at(chars, i, "://", true) || i == 0 || !chars[i - 1].is_ascii_alphanumeric() {
            continue;
        }
        let user = i + 3;
        let user_end = run_end(chars, user, |c| !c.is_whitespace() && !"/@:".contains(c));
        if user_end == user || chars.get(user_end) != Some(&':') {
            continue;
        }
        let pass = user_end + 1;
        let pass_end = run_end(chars, pass, |c| !c.is_whitespace() && !"/@".contains(c));
        let value = &chars[pass..pass_end];
        let placeholder = value.is_empty()
            || matches!(value[0], '$' | '{' | '<' | '%' | '[')
            || value.iter().all(|c| *c == '*');
        if chars.get(pass_end) == Some(&'@') && !placeholder {
            found.push((user, pass_end + 1));
        }
    }
    found
}

// ----- Email addresses ---------------------------------------------------

/// `name@example.com`, with a top-level domain of two letters or more.
fn emails(chars: &[char]) -> Vec<(usize, usize)> {
    let local = |c: char| c.is_ascii_alphanumeric() || "._%+-".contains(c);
    let domain = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
    let mut found = Vec::new();
    for at in 0..chars.len() {
        if chars[at] != '@' {
            continue;
        }
        let mut start = at;
        while start > 0 && local(chars[start - 1]) {
            start -= 1;
        }
        while start < at && chars[start] == '.' {
            start += 1;
        }
        let mut end = run_end(chars, at + 1, domain);
        while end > at + 1 && matches!(chars[end - 1], '.' | '-') {
            end -= 1;
        }
        if start == at || end == at + 1 {
            continue;
        }
        let host: String = chars[at + 1..end].iter().collect();
        let labels: Vec<&str> = host.split('.').collect();
        let top = labels.last().copied().unwrap_or("");
        if labels.len() >= 2
            && labels.iter().all(|l| !l.is_empty())
            && top.len() >= 2
            && top.chars().all(|c| c.is_ascii_alphabetic())
        {
            found.push((start, end));
        }
    }
    found
}
