//! Signed captures: a saved file can carry Screen Mark's own manifest (the
//! image's pixels as a digest, the marks as drawn, the crop, the time and
//! the version) signed with an Ed25519 key made on this computer. Anyone can
//! then check that the file is exactly what that key signed, with Screen
//! Mark (`screen-mark verify`) or without it: the format is written down in
//! `docs/SIGNING.md`.
//!
//! What a signature proves is "this key signed exactly this image", not who
//! holds the key. Signing is off until it is turned on
//! (`sign_saved_captures`): every signed file carries the same public key,
//! so the files a person shares can be linked to each other.
//!
//! Only files the user saves are signed, and only when the caller asks for
//! it with a `Request`; nothing is signed on its own. The manifest holds
//! only what History keeps of a capture (`Editable::kept_and_burned`):
//! nothing drawn under a Redact box, nothing the crop cut through, and
//! never a digest of the pixels before the marks were drawn.

use std::path::{Path, PathBuf};

use base64::Engine;
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};

use crate::history::Editable;
use crate::tools::Annotation;

/// The keyword of the PNG `iTXt` chunk that holds a PNG's signature.
pub const PNG_KEYWORD: &str = "screen-mark-signature";
/// Added to a WebP or BMP file's whole name for the file that holds its
/// signature: `shot.webp` is signed by `shot.webp.screen-mark-signature.json`.
pub const SIDECAR_SUFFIX: &str = ".screen-mark-signature.json";
/// The `format` of the signature (the chunk's text, or the file beside).
pub const SIGNATURE_FORMAT: &str = "screen-mark-signature/1";
/// The `format` of the manifest inside it.
pub const MANIFEST_FORMAT: &str = "screen-mark-manifest/1";
/// Why a JPEG is saved unsigned.
pub const JPEG_UNSIGNED: &str = "JPEG can't carry a signature";

const KEY_FILE: &str = "signing-key.pk8";
const TRUST_FILE: &str = "trusted-keys.txt";

// ───────────── what a manifest says ─────────────

/// Where the signed image came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// Captured from the screen.
    Screen,
    /// An image opened in the editor: a file, the clipboard's image or a
    /// History entry marked up again.
    Image,
    /// Saved from History with *Save as*: only its flattened pixels.
    History,
}

/// The part of the captured screen (or opened image) that was saved, in
/// its pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub source_width: u32,
    pub source_height: u32,
}

impl Crop {
    /// Where `part` lies in a capture that covered `whole`, both in desktop
    /// coordinates: a screenshot of one monitor, or the last region
    /// captured again, in the desktop capture it was cut from.
    pub fn within(part: crate::display::Rect, whole: crate::display::Rect) -> Self {
        Crop {
            x: part.x.saturating_sub(whole.x).max(0) as u32,
            y: part.y.saturating_sub(whole.y).max(0) as u32,
            width: part.w,
            height: part.h,
            source_width: whole.w,
            source_height: whole.h,
        }
    }
}

/// What a caller knows about the image it asks to have signed.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub source: Source,
    /// `None`: not recorded (History's *Save as*).
    pub crop: Option<Crop>,
    /// The marks as drawn, relative to the saved image's top left corner,
    /// as History keeps them. `None`: not recorded.
    pub marks: Option<Vec<Annotation>>,
    /// Marks drawn into the picture that the list leaves out: under a
    /// Redact box, or cut by the crop.
    pub unlisted_marks: usize,
}

impl Request {
    /// An image saved whole with no marks: `screen-mark capture --save`.
    pub fn whole(source: Source, width: u32, height: u32) -> Self {
        Self::unmarked(
            source,
            Crop {
                x: 0,
                y: 0,
                width,
                height,
                source_width: width,
                source_height: height,
            },
        )
    }

    /// Part of a capture saved with no marks: the one-press screenshot
    /// (one monitor of the desktop) and the last region captured again.
    pub fn unmarked(source: Source, crop: Crop) -> Self {
        Request {
            source,
            crop: Some(crop),
            marks: Some(Vec::new()),
            unlisted_marks: 0,
        }
    }

    /// History's *Save as*: it has only the flattened pixels, so the marks
    /// and the crop are not recorded. It never reads the entry's markup,
    /// which in a capture kept before 3.0 can hold what a Redact box hides.
    pub fn from_history() -> Self {
        Request {
            source: Source::History,
            crop: None,
            marks: None,
            unlisted_marks: 0,
        }
    }

    /// A selection with its marks (`markup`, as `editable_selection` gives
    /// it; `None` when there are none). The marks listed are exactly the
    /// ones History keeps editable; the ones it draws in are only counted.
    pub fn marked(source: Source, crop: Crop, markup: Option<&Editable>) -> Self {
        let (marks, unlisted_marks) = match markup {
            Some(m) => {
                let (kept, burned) = m.kept_and_burned();
                (kept, burned.len())
            }
            None => (Vec::new(), 0),
        };
        Request {
            source,
            crop: Some(crop),
            marks: Some(marks),
            unlisted_marks,
        }
    }

    /// The overlay's selection, from a screen capture or from an image
    /// opened in the editor (then the crop is relative to the image).
    /// `None` without a selection.
    pub fn of_overlay(o: &crate::state::OverlayState, markup: Option<&Editable>) -> Option<Self> {
        let sel = o.selection.as_ref()?;
        let shot = &o.screenshot;
        let r = sel.clamped(shot.width, shot.height);
        if r.w == 0 || r.h == 0 {
            return None;
        }
        let (source, crop) = match o.canvas {
            Some(c) => {
                let (cx, cy) = (c.x.max(0.0).round() as u32, c.y.max(0.0).round() as u32);
                let crop = Crop {
                    x: r.x.saturating_sub(cx),
                    y: r.y.saturating_sub(cy),
                    width: r.w,
                    height: r.h,
                    source_width: c.width.max(0.0).round() as u32,
                    source_height: c.height.max(0.0).round() as u32,
                };
                (Source::Image, crop)
            }
            None => {
                let crop = Crop {
                    x: r.x,
                    y: r.y,
                    width: r.w,
                    height: r.h,
                    source_width: shot.width,
                    source_height: shot.height,
                };
                (Source::Screen, crop)
            }
        };
        Some(Self::marked(source, crop, markup))
    }
}

/// Whether a saved file carries a signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signed {
    /// Nobody asked for one.
    NotAsked,
    Signed,
    /// Asked for, but the file was saved without one, for this reason.
    Unsigned(String),
}

/// The manifest as written, field by field in this order.
#[derive(Serialize)]
struct ManifestOut<'a> {
    format: &'a str,
    app_version: &'a str,
    time: &'a str,
    image: ImageInfo,
    source: Source,
    crop: Option<Crop>,
    marks: Option<&'a [Annotation]>,
    unlisted_marks: usize,
}

/// The signed image: its size, and the SHA-256 of its pixels decoded to
/// 8-bit RGBA, row by row from the top, four bytes a pixel, straight alpha.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageInfo {
    pub width: u32,
    pub height: u32,
    pub sha256: String,
}

/// A manifest as read back. Marks are kept as plain JSON, so a manifest
/// with a kind of mark this version doesn't know still checks.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub app_version: String,
    pub time: String,
    pub image: ImageInfo,
    pub source: String,
    pub crop: Option<Crop>,
    pub marks: Option<Vec<serde_json::Value>>,
    #[serde(default)]
    pub unlisted_marks: usize,
}

/// What a PNG chunk or the file beside an image holds. The signature is
/// over the bytes of `manifest` exactly as they are here (UTF-8).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Envelope {
    pub format: String,
    pub algorithm: String,
    /// The raw 32-byte Ed25519 public key, base64.
    pub public_key: String,
    pub manifest: String,
    /// The 64-byte Ed25519 signature, base64.
    pub signature: String,
}

// ───────────── the key ─────────────

/// This computer's signing key.
pub struct SigningKey {
    pair: Ed25519KeyPair,
}

impl SigningKey {
    /// A new key, and its PKCS#8 document (what the key file holds).
    pub fn generate() -> Result<(SigningKey, Vec<u8>), String> {
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 =
            Ed25519KeyPair::generate_pkcs8(&rng).map_err(|_| "Couldn't make a signing key")?;
        let key = Self::from_pkcs8(pkcs8.as_ref())?;
        Ok((key, pkcs8.as_ref().to_vec()))
    }

    pub fn from_pkcs8(bytes: &[u8]) -> Result<SigningKey, String> {
        Ed25519KeyPair::from_pkcs8(bytes)
            .map(|pair| SigningKey { pair })
            .map_err(|_| "not an Ed25519 key".to_string())
    }

    /// The raw 32-byte public key.
    pub fn public_key(&self) -> &[u8] {
        self.pair.public_key().as_ref()
    }

    pub fn fingerprint(&self) -> String {
        fingerprint(self.public_key())
    }
}

/// A key's fingerprint: the SHA-256 of its raw 32-byte public key, as 64
/// lowercase hex digits.
pub fn fingerprint(public_key: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, public_key).as_ref())
}

/// The folder the key and the list of known keys live in: the local data
/// folder (`%LocalAppData%\screen-mark`, `~/.local/share/screen-mark`),
/// never a roaming one, or `SCREEN_MARK_HOME`.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(home) = crate::config::home_override() {
        return Some(home);
    }
    dirs::data_local_dir().map(|d| d.join("screen-mark"))
}

/// Where this computer's signing key is kept in `dir`.
pub fn key_path(dir: &Path) -> PathBuf {
    dir.join(KEY_FILE)
}

/// The key in `dir`, made there if there is none yet. Safe against two
/// copies of Screen Mark making it at once: both end up with the same key.
pub fn load_or_create_key(dir: &Path) -> Result<SigningKey, String> {
    let path = key_path(dir);
    const TRIES: u32 = 40;
    for attempt in 1..=TRIES {
        match std::fs::read(&path) {
            Ok(bytes) => match SigningKey::from_pkcs8(&bytes) {
                Ok(key) => return Ok(key),
                // Where hard links don't work, another copy may be writing
                // it this moment: wait a little before calling it damaged.
                Err(_) if attempt < TRIES => {
                    std::thread::sleep(std::time::Duration::from_millis(25))
                }
                Err(_) => {
                    return Err(format!(
                        "The signing key is damaged; move it away to make a new one: {}",
                        path.display()
                    ))
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Some(key) = create_key(dir, &path)? {
                    return Ok(key);
                }
                // Another copy made it first: read that one.
            }
            Err(e) => {
                return Err(format!(
                    "Can't read the signing key ({e}): {}",
                    path.display()
                ))
            }
        }
    }
    Err(format!("Can't read the signing key: {}", path.display()))
}

/// Make a key and put it at `path`. `Ok(None)` when another copy of Screen
/// Mark put one there first.
fn create_key(dir: &Path, path: &Path) -> Result<Option<SigningKey>, String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    std::fs::create_dir_all(dir)
        .map_err(|e| format!("Can't make the folder for the signing key ({e})"))?;
    let (key, pkcs8) = SigningKey::generate()?;
    // Written in full under a name of its own, then linked into place. The
    // link fails if a key is already there, so two copies starting at once
    // end up with one key, and a crash never leaves half a key behind.
    let tmp = dir.join(format!(
        "{KEY_FILE}.{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let write = |p: &Path| -> std::io::Result<()> {
        let mut f = create_private(p)?;
        f.write_all(&pkcs8)?;
        f.sync_all()
    };
    if let Err(e) = write(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Can't write the signing key ({e})"));
    }
    let placed = match std::fs::hard_link(&tmp, path) {
        Ok(()) => Ok(Some(key)),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
        // No hard links here (a FAT drive, say): create it in place. That
        // still refuses when another copy made it first.
        Err(_) => match write(path) {
            Ok(()) => Ok(Some(key)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
            Err(e) => Err(format!("Can't write the signing key ({e})")),
        },
    };
    let _ = std::fs::remove_file(&tmp);
    placed
}

/// Create a new file only its owner can read or write.
#[cfg(unix)]
fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

/// Create a new file only its owner can read or write: its access list
/// grants the owner everything and nobody else anything, inheriting
/// nothing from the folder.
#[cfg(windows)]
fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{LocalFree, GENERIC_READ, GENERIC_WRITE, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE,
    };

    let os_error = |e: windows::core::Error| std::io::Error::from_raw_os_error(e.code().0 & 0xFFFF);
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: the descriptor is freed once the file is created; the handle
    // is owned by the returned File.
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // Protected (no inherited entries); full access for OWNER RIGHTS only.
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("D:P(A;;FA;;;OW)"),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .map_err(os_error)?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let handle = CreateFileW(
            PCWSTR(wide.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            Some(&sa),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            None,
        );
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        let handle = handle.map_err(os_error)?;
        Ok(std::fs::File::from_raw_handle(handle.0 as _))
    }
}

/// The fingerprint of this computer's key, if it has made one. Never makes
/// one.
pub fn own_fingerprint() -> Option<String> {
    let bytes = std::fs::read(key_path(&data_dir()?)).ok()?;
    SigningKey::from_pkcs8(&bytes).ok().map(|k| k.fingerprint())
}

// ───────────── signing ─────────────

/// Sign `pixels` (straight RGBA8, `width` x `height`) as `request`
/// describes them, with this computer's key (made on first use). Returns
/// the signature to store: a PNG's `iTXt` chunk text, or the file beside
/// a WebP or BMP.
pub fn sign(pixels: &[u8], width: u32, height: u32, request: &Request) -> Result<String, String> {
    let dir = data_dir().ok_or("There is no local data folder to keep the key in")?;
    let key = load_or_create_key(&dir)?;
    sign_with(&key, pixels, width, height, request, &utc_now())
}

/// `sign` with a given key and time (RFC 3339, UTC).
pub fn sign_with(
    key: &SigningKey,
    pixels: &[u8],
    width: u32,
    height: u32,
    request: &Request,
    time: &str,
) -> Result<String, String> {
    let len = width as usize * height as usize * 4;
    if width == 0 || height == 0 || pixels.len() < len {
        return Err("invalid image data".into());
    }
    let manifest = ManifestOut {
        format: MANIFEST_FORMAT,
        app_version: env!("CARGO_PKG_VERSION"),
        time,
        image: ImageInfo {
            width,
            height,
            sha256: pixel_digest(&pixels[..len]),
        },
        source: request.source,
        crop: request.crop,
        marks: request.marks.as_deref(),
        unlisted_marks: request.unlisted_marks,
    };
    let manifest = serde_json::to_string(&manifest).map_err(|e| e.to_string())?;
    let signature = key.pair.sign(manifest.as_bytes());
    let envelope = Envelope {
        format: SIGNATURE_FORMAT.into(),
        algorithm: "ed25519".into(),
        public_key: b64(key.public_key()),
        manifest,
        signature: b64(signature.as_ref()),
    };
    serde_json::to_string(&envelope).map_err(|e| e.to_string())
}

/// The SHA-256 of decoded RGBA8 pixels, as 64 lowercase hex digits.
pub fn pixel_digest(rgba: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, rgba).as_ref())
}

fn utc_now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Where the signature of a WebP or BMP at `image` is kept.
pub fn sidecar_path(image: &Path) -> PathBuf {
    let mut name = image.as_os_str().to_os_string();
    name.push(SIDECAR_SUFFIX);
    PathBuf::from(name)
}

/// After an image was written to `path`: put a WebP's or BMP's signature
/// beside it (`beside`), and say whether the file is signed. A signature
/// file left from an earlier image of that name is removed when this one
/// gets none: it would describe a file that is gone.
pub fn finish(path: &Path, beside: bool, signature: Option<Result<String, String>>) -> Signed {
    let remove_old = || {
        if beside {
            let _ = std::fs::remove_file(sidecar_path(path));
        }
    };
    match signature {
        None => {
            remove_old();
            Signed::NotAsked
        }
        Some(Err(why)) => {
            remove_old();
            Signed::Unsigned(why)
        }
        Some(Ok(_)) if !beside => Signed::Signed,
        Some(Ok(envelope)) => match std::fs::write(sidecar_path(path), envelope) {
            Ok(()) => Signed::Signed,
            Err(e) => {
                remove_old();
                Signed::Unsigned(format!("Couldn't write the signature beside it ({e})"))
            }
        },
    }
}

// ───────────── checking ─────────────

/// What `verify` found.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// No Screen Mark signature, and why.
    Unsigned(String),
    /// A signature that doesn't hold: the key's fingerprint when it could
    /// be read, and what is wrong.
    Invalid {
        fingerprint: Option<String>,
        why: String,
    },
    /// The file is exactly what this key signed. `known`: its fingerprint
    /// is in the list of keys marked as known.
    Valid {
        fingerprint: String,
        known: bool,
        manifest: Manifest,
    },
}

/// Check the signature of the image file at `path` against the keys in
/// `trusted` (fingerprints). `Err` when the file can't be read as an image.
pub fn verify_file(path: &Path, trusted: &[String]) -> Result<Verdict, String> {
    use image::ImageFormat;
    let bytes = std::fs::read(path).map_err(|e| format!("Can't read {}: {e}", path.display()))?;
    let format = image::guess_format(&bytes)
        .map_err(|_| format!("{} is not an image Screen Mark reads", path.display()))?;
    let envelope = match format {
        ImageFormat::Png => {
            let mut found = png_signatures(&bytes);
            match found.len() {
                0 => None,
                1 => found.pop(),
                _ => {
                    return Ok(Verdict::Invalid {
                        fingerprint: None,
                        why: "it holds more than one signature".into(),
                    })
                }
            }
        }
        ImageFormat::WebP | ImageFormat::Bmp => match std::fs::read_to_string(sidecar_path(path)) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("Can't read its signature: {e}")),
        },
        ImageFormat::Jpeg => {
            return Ok(Verdict::Unsigned(
                "JPEG files are never signed, because programs decode their pixels differently"
                    .into(),
            ))
        }
        _ => return Err(format!("{} is not a PNG, WebP or BMP", path.display())),
    };
    let Some(envelope) = envelope else {
        let why = if format == ImageFormat::Png {
            "the file has no Screen Mark signature".to_string()
        } else {
            let name = sidecar_path(path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            format!("there is no {name} beside it")
        };
        return Ok(Verdict::Unsigned(why));
    };
    let (fingerprint, manifest) = match check_envelope(&envelope) {
        Ok(checked) => checked,
        Err(verdict) => return Ok(*verdict),
    };
    let image = image::load_from_memory_with_format(&bytes, format)
        .map_err(|e| format!("Can't decode {}: {e}", path.display()))?
        .to_rgba8();
    let (width, height) = image.dimensions();
    Ok(compare(
        fingerprint,
        manifest,
        image.as_raw(),
        width,
        height,
        trusted,
    ))
}

/// Check a signature (`envelope`) against decoded RGBA8 pixels.
pub fn verify(
    envelope: &str,
    pixels: &[u8],
    width: u32,
    height: u32,
    trusted: &[String],
) -> Verdict {
    match check_envelope(envelope) {
        Ok((fingerprint, manifest)) => {
            compare(fingerprint, manifest, pixels, width, height, trusted)
        }
        Err(verdict) => *verdict,
    }
}

/// Read a signature and check it was made over its manifest by its key.
/// Its error is the verdict: always `Invalid`.
fn check_envelope(text: &str) -> Result<(String, Manifest), Box<Verdict>> {
    let invalid = |fingerprint: Option<String>, why: &str| {
        Box::new(Verdict::Invalid {
            fingerprint,
            why: why.to_string(),
        })
    };
    let envelope: Envelope =
        serde_json::from_str(text).map_err(|_| invalid(None, "the signature can't be read"))?;
    if envelope.format != SIGNATURE_FORMAT || envelope.algorithm != "ed25519" {
        return Err(invalid(
            None,
            &format!(
                "it is in a format this version doesn't know ({}, {})",
                envelope.format, envelope.algorithm
            ),
        ));
    }
    let engine = base64::engine::general_purpose::STANDARD;
    let public_key = engine
        .decode(&envelope.public_key)
        .ok()
        .filter(|k| k.len() == 32)
        .ok_or_else(|| invalid(None, "its public key can't be read"))?;
    let fp = fingerprint(&public_key);
    let signature = engine
        .decode(&envelope.signature)
        .ok()
        .filter(|s| s.len() == 64)
        .ok_or_else(|| invalid(Some(fp.clone()), "the signature can't be read"))?;
    UnparsedPublicKey::new(&ED25519, &public_key)
        .verify(envelope.manifest.as_bytes(), &signature)
        .map_err(|_| invalid(Some(fp.clone()), "the manifest is not what this key signed"))?;
    let manifest: Manifest = serde_json::from_str(&envelope.manifest)
        .map_err(|_| invalid(Some(fp.clone()), "the manifest can't be read"))?;
    if manifest.format != MANIFEST_FORMAT {
        return Err(invalid(
            Some(fp),
            &format!(
                "the manifest is in a format this version doesn't know ({})",
                manifest.format
            ),
        ));
    }
    Ok((fp, manifest))
}

fn compare(
    fingerprint: String,
    manifest: Manifest,
    pixels: &[u8],
    width: u32,
    height: u32,
    trusted: &[String],
) -> Verdict {
    let len = width as usize * height as usize * 4;
    if (manifest.image.width, manifest.image.height) != (width, height) || pixels.len() < len {
        return Verdict::Invalid {
            fingerprint: Some(fingerprint),
            why: "the image is not the size that was signed".into(),
        };
    }
    if pixel_digest(&pixels[..len]) != manifest.image.sha256 {
        return Verdict::Invalid {
            fingerprint: Some(fingerprint),
            why: "the pixels have changed since it was signed".into(),
        };
    }
    let known = trusted.contains(&fingerprint);
    Verdict::Valid {
        fingerprint,
        known,
        manifest,
    }
}

/// The text of every Screen Mark signature chunk in a PNG file, in order.
/// The chunks are read straight from the file, nothing decoded but a
/// compressed chunk's text.
pub fn png_signatures(png: &[u8]) -> Vec<String> {
    const MAGIC: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    let mut found = Vec::new();
    if !png.starts_with(&MAGIC) {
        return found;
    }
    let mut at = MAGIC.len();
    while at + 12 <= png.len() {
        let len = u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]) as usize;
        let kind = &png[at + 4..at + 8];
        let start = at + 8;
        let Some(end) = start.checked_add(len).filter(|&e| e + 4 <= png.len()) else {
            break;
        };
        if kind == b"iTXt" {
            if let Some(text) = itxt_text(&png[start..end], PNG_KEYWORD) {
                found.push(text);
            }
        }
        if kind == b"IEND" {
            break;
        }
        at = end + 4;
    }
    found
}

/// The text of an `iTXt` chunk's data if its keyword is `keyword`.
fn itxt_text(data: &[u8], keyword: &str) -> Option<String> {
    let nul = data.iter().position(|&b| b == 0)?;
    if &data[..nul] != keyword.as_bytes() {
        return None;
    }
    let rest = data.get(nul + 1..)?;
    let (&compressed, rest) = rest.split_first()?;
    let (_method, rest) = rest.split_first()?;
    let language_end = rest.iter().position(|&b| b == 0)?;
    let rest = &rest[language_end + 1..];
    let translated_end = rest.iter().position(|&b| b == 0)?;
    let text = &rest[translated_end + 1..];
    if compressed == 0 {
        return Some(String::from_utf8_lossy(text).into_owned());
    }
    // Recompressed by another program; at most 16 MB of text.
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(text)
        .take(16 << 20)
        .read_to_end(&mut out)
        .ok()?;
    Some(String::from_utf8_lossy(&out).into_owned())
}

// ───────────── keys marked as known ─────────────

/// The list of fingerprints marked as known, in the local data folder.
pub fn trust_path() -> Option<PathBuf> {
    data_dir().map(|d| d.join(TRUST_FILE))
}

/// A fingerprint as typed, with any spaces, colons or dashes left out and
/// in lowercase; `None` unless it is 64 hex digits.
pub fn normalize_fingerprint(text: &str) -> Option<String> {
    let hex: String = text
        .chars()
        .filter(|c| !matches!(c, ' ' | ':' | '-'))
        .collect::<String>()
        .to_ascii_lowercase();
    (hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit())).then_some(hex)
}

/// The fingerprints in a list of known keys: the first word of each line;
/// blank lines, `#` comments and anything else are skipped.
pub fn parse_trusted(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|word| !word.starts_with('#'))
        .filter_map(normalize_fingerprint)
        .collect()
}

/// The keys marked as known on this computer.
pub fn trusted_keys() -> Vec<String> {
    trust_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|text| parse_trusted(&text))
        .unwrap_or_default()
}

/// Mark a key as known. `Ok(false)` when it already was.
pub fn trust(fingerprint: &str) -> Result<bool, String> {
    let fp = normalize_fingerprint(fingerprint).ok_or_else(bad_fingerprint)?;
    let path = trust_path().ok_or("There is no local data folder")?;
    let text = read_list(&path)?;
    if parse_trusted(&text).contains(&fp) {
        return Ok(false);
    }
    let mut text = if text.is_empty() {
        "# Keys marked as known with `screen-mark verify --trust`, one fingerprint a line.\n"
            .to_string()
    } else {
        text
    };
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&fp);
    text.push('\n');
    write_list(&path, &text)?;
    Ok(true)
}

/// Forget a key marked as known. `Ok(false)` when it wasn't.
pub fn untrust(fingerprint: &str) -> Result<bool, String> {
    let fp = normalize_fingerprint(fingerprint).ok_or_else(bad_fingerprint)?;
    let path = trust_path().ok_or("There is no local data folder")?;
    let text = read_list(&path)?;
    let mut removed = false;
    let mut kept = String::new();
    for line in text.lines() {
        let word = line.split_whitespace().next().unwrap_or("");
        if !word.starts_with('#') && normalize_fingerprint(word).as_deref() == Some(fp.as_str()) {
            removed = true;
            continue;
        }
        kept.push_str(line);
        kept.push('\n');
    }
    if removed {
        write_list(&path, &kept)?;
    }
    Ok(removed)
}

fn bad_fingerprint() -> String {
    "A fingerprint is 64 hex digits, as `screen-mark verify` prints it".into()
}

fn read_list(path: &Path) -> Result<String, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("Can't read {} ({e})", path.display())),
    }
}

fn write_list(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Can't make {} ({e})", dir.display()))?;
    }
    let tmp = path.with_extension("txt.tmp");
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| format!("Can't write {} ({e})", path.display()))
}

// ───────────── what `screen-mark verify` prints ─────────────

/// The exit code and lines `screen-mark verify` prints for `verdict`.
/// `own` is this computer's key's fingerprint, if it has one. Exit codes:
/// 0 valid from a known key, 3 signature invalid, 4 valid from an unknown
/// key, 5 unsigned. 1 is left for a file that can't be read, and 2 is what
/// the argument parser exits with for a command it can't make sense of.
pub fn report(verdict: &Verdict, own: Option<&str>) -> (i32, Vec<String>) {
    let mut lines = Vec::new();
    let key_lines = |lines: &mut Vec<String>, fp: &str| {
        lines.push(format!("    Key fingerprint: {fp}"));
        if own == Some(fp) {
            lines.push("    This is the key Screen Mark on this computer signs with.".into());
        }
    };
    let code = match verdict {
        Verdict::Unsigned(why) => {
            lines.push(format!("[i] Unsigned: {why}."));
            5
        }
        Verdict::Invalid { fingerprint, why } => {
            lines.push(format!("[x] Signature invalid: {why}."));
            if let Some(fp) = fingerprint {
                key_lines(&mut lines, fp);
            }
            3
        }
        Verdict::Valid {
            fingerprint,
            known,
            manifest,
        } => {
            if *known {
                lines.push("[ok] Valid, from a key you marked as known.".into());
            } else {
                lines.push("[!] Valid, from an unknown key.".into());
            }
            key_lines(&mut lines, fingerprint);
            describe_manifest(&mut lines, manifest);
            if !known {
                lines.push(
                    "    This proves the file is exactly what that key signed, not who holds it."
                        .into(),
                );
                lines.push(format!(
                    "    If the sender gave you this fingerprint: screen-mark verify --trust {fingerprint}"
                ));
                4
            } else {
                0
            }
        }
    };
    (code, lines)
}

fn describe_manifest(lines: &mut Vec<String>, m: &Manifest) {
    let source = match m.source.as_str() {
        "screen" => "captured from the screen".to_string(),
        "image" => "an image marked up in Screen Mark".to_string(),
        "history" => "saved from History".to_string(),
        other => other.to_string(),
    };
    lines.push(format!(
        "    Signed {} by Screen Mark {}",
        m.time, m.app_version
    ));
    lines.push(format!(
        "    Image: {} x {}, {source}",
        m.image.width, m.image.height
    ));
    lines.push(match &m.crop {
        Some(c) => format!(
            "    Crop: {} x {} at {}, {} of {} x {}",
            c.width, c.height, c.x, c.y, c.source_width, c.source_height
        ),
        None => "    Crop: not recorded".to_string(),
    });
    lines.push(match &m.marks {
        None => "    Marks: not recorded".to_string(),
        Some(marks) if marks.is_empty() => "    Marks: none".to_string(),
        Some(marks) => {
            let mut kinds: Vec<(String, usize)> = Vec::new();
            for mark in marks {
                let kind = mark
                    .get("kind")
                    .and_then(|k| k.as_str())
                    .unwrap_or("unknown")
                    .replace('_', " ");
                match kinds.iter_mut().find(|(k, _)| *k == kind) {
                    Some((_, n)) => *n += 1,
                    None => kinds.push((kind, 1)),
                }
            }
            let list: Vec<String> = kinds.iter().map(|(k, n)| format!("{n} {k}")).collect();
            format!("    Marks: {} ({})", marks.len(), list.join(", "))
        }
    });
    if m.unlisted_marks > 0 {
        lines.push(format!(
            "    Plus {} drawn into the picture and not listed: under a Redact box, or cut by the crop.",
            m.unlisted_marks
        ));
    }
}

// ───────────── helpers ─────────────

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
