//! OCR on Linux through a system Tesseract (4.0 or later), when one is
//! installed. Screen Mark doesn't build against it or ship it.
//!
//! Tesseract runs as its own program: the image goes to it on stdin, as a
//! PPM, and the words come back on stdout as TSV (one row a word, with its
//! box). Nothing is written to disk, but unlike the Windows engine the
//! pixels are read by another program.
//!
//! The settings go on the command line with `-c`, not as the `tsv` config
//! name: Tesseract looks a config name up in its data folder and, when it
//! isn't there, reads a file of that name from the working folder. It runs
//! in a folder Screen Mark controls (`work_dir`), and only a copy in a
//! system folder is run (`PLACES`), never one in the current folder or on a
//! `PATH` someone else set.
//!
//! The plumbing here builds on every platform, so the tests run it against
//! a stand-in program on Windows too.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::{Bounds, Line, OcrError, Page, Word};

/// Where a system Tesseract is looked for, in this order.
pub const PLACES: &[&str] = &[
    "/usr/bin/tesseract",
    "/usr/local/bin/tesseract",
    "/bin/tesseract",
    "/run/current-system/sw/bin/tesseract",
    "/snap/bin/tesseract",
];

/// The longest side Tesseract reads (Leptonica refuses more).
pub const MAX_SIDE: u32 = 32_767;

/// How long one image may take before Tesseract is stopped.
pub const TIMEOUT: Duration = Duration::from_secs(120);

/// The language read when `SCREEN_MARK_OCR_LANG` doesn't name one.
pub const DEFAULT_LANGUAGE: &str = "eng";

/// What OCR says when no Tesseract is installed.
pub const NOT_INSTALLED: &str = "OCR on Linux needs Tesseract. Install it from your \
     distribution (tesseract-ocr on Debian and Ubuntu, tesseract on Fedora and Arch) and \
     try again.";

/// The first of `places` that is a file that can be run.
pub fn find(places: &[&Path]) -> Option<PathBuf> {
    places.iter().find(|p| runnable(p)).map(|p| p.to_path_buf())
}

#[cfg(unix)]
fn runnable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn runnable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file())
}

/// The languages to read: `SCREEN_MARK_OCR_LANG` (Tesseract's names joined
/// with `+`, such as `deu+eng`), or English.
pub fn language() -> String {
    language_from(std::env::var("SCREEN_MARK_OCR_LANG").ok().as_deref())
}

/// `value` if it is a list of Tesseract language names, else English.
pub fn language_from(value: Option<&str>) -> String {
    let value = value.unwrap_or("").trim();
    let valid = !value.is_empty()
        && value.len() <= 200
        && value.split('+').all(|name| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                && !name.starts_with('-')
        });
    if valid {
        value.to_string()
    } else {
        DEFAULT_LANGUAGE.to_string()
    }
}

/// The arguments: read stdin, write stdout, words with boxes (TSV) and no
/// plain text, and no debug images.
pub fn arguments(language: &str) -> Vec<String> {
    [
        "stdin",
        "stdout",
        "-l",
        language,
        "-c",
        "tessedit_create_tsv=1",
        "-c",
        "tessedit_create_txt=0",
        "-c",
        "tessedit_write_images=0",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// The folder Tesseract runs in: `ocr` in the local data folder (or in
/// `$SCREEN_MARK_HOME`), made if it isn't there, readable by the user only.
pub fn work_dir() -> Result<PathBuf, OcrError> {
    let base = crate::config::home_override()
        .or_else(|| dirs::data_local_dir().map(|d| d.join("screen-mark")))
        .ok_or_else(|| OcrError::Failed("Couldn't find a folder to run Tesseract in".into()))?;
    let dir = base.join("ocr");
    std::fs::create_dir_all(&dir)
        .map_err(|e| OcrError::Failed(format!("Couldn't make {}: {e}", dir.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

/// An RGBA image as a binary PPM (P6), which every Tesseract reads. Any
/// transparency is laid over white.
pub fn ppm(pixels: &[u8], width: u32, height: u32) -> Vec<u8> {
    let header = format!("P6\n{width} {height}\n255\n");
    let count = width as usize * height as usize;
    let mut out = Vec::with_capacity(header.len() + count * 3);
    out.extend_from_slice(header.as_bytes());
    for px in pixels[..count * 4].as_chunks::<4>().0 {
        let a = px[3] as u32;
        for c in &px[..3] {
            out.push(((*c as u32 * a + 255 * (255 - a) + 127) / 255) as u8);
        }
    }
    out
}

/// The words in Tesseract's TSV, a line at a time. Rows that aren't words
/// (level 5) and words with no text are skipped, as is anything that
/// doesn't parse.
pub fn parse_tsv(tsv: &str) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut current = None;
    for row in tsv.lines() {
        let cols: Vec<&str> = row.splitn(12, '\t').collect();
        if cols.len() < 12 || cols[0].trim() != "5" {
            continue;
        }
        let num = |i: usize| cols[i].trim().parse::<i64>().ok();
        let (Some(page), Some(block), Some(par), Some(line)) = (num(1), num(2), num(3), num(4))
        else {
            continue;
        };
        let (Some(left), Some(top), Some(width), Some(height)) = (num(6), num(7), num(8), num(9))
        else {
            continue;
        };
        let text = cols[11].trim();
        if text.is_empty() {
            continue;
        }
        let key = (page, block, par, line);
        if current != Some(key) {
            lines.push(Line::default());
            current = Some(key);
        }
        if let Some(last) = lines.last_mut() {
            last.words.push(Word::new(
                text,
                Bounds::new(left as f32, top as f32, width as f32, height as f32),
            ));
        }
    }
    for line in &mut lines {
        line.text = super::join(&line.words, " ");
    }
    lines
}

/// What a finished program left.
pub struct Finished {
    /// The exit code; `None` when a signal stopped it.
    pub code: Option<i32>,
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// Why `run` didn't get a finished program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    NotFound,
    CantRun(String),
    TimedOut,
}

/// Run `program` with `args` in `dir`, write `input` to its stdin, and
/// collect what it writes, stopping it after `timeout`.
///
/// stdin, stdout and stderr each get their own thread, so a program that
/// writes a lot before it has read all of a big image can't stall on a
/// full pipe while it is being written to.
pub fn run(
    program: &Path,
    args: &[String],
    dir: &Path,
    input: Vec<u8>,
    timeout: Duration,
) -> Result<Finished, RunError> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // No console window flashing up for a console program.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => RunError::NotFound,
        _ => RunError::CantRun(e.to_string()),
    })?;

    // A program that stops reading early (it couldn't load its language)
    // makes this write fail; what it said on stderr explains why.
    let stdin = child.stdin.take();
    let writer = std::thread::spawn(move || {
        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(&input);
        }
    });
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let out = drain(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = drain(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = writer.join();
                let _ = out.join();
                let _ = err.join();
                return Err(RunError::TimedOut);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(RunError::CantRun(e.to_string()));
            }
        }
    };
    let _ = writer.join();
    let stdout = out.join().unwrap_or_default();
    let stderr = String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned();
    Ok(Finished {
        code: status.code(),
        success: status.success(),
        stdout,
        stderr,
    })
}

/// What to tell the user about a Tesseract that failed, from what it said
/// on stderr. Its notices ("Estimating resolution as ...") are ignored.
pub fn failure(stderr: &str, code: Option<i32>, language: &str) -> OcrError {
    let lower = stderr.to_ascii_lowercase();
    let no_language = lower.contains("failed loading language")
        || lower.contains("error opening data file")
        || lower.contains("couldn't load any languages")
        || lower.contains("could not initialize tesseract");
    if no_language {
        let missing = stderr
            .split("Failed loading language '")
            .nth(1)
            .and_then(|rest| rest.split('\'').next())
            .filter(|name| !name.is_empty() && name.len() <= 40)
            .unwrap_or(language);
        let first = missing.split('+').next().unwrap_or(missing);
        return OcrError::NoEngine(format!(
            "Tesseract is installed but has no data for the language \"{missing}\". Install \
             it (tesseract-ocr-{first} on Debian and Ubuntu, tesseract-langpack-{first} on \
             Fedora, tesseract-data-{first} on Arch), or set SCREEN_MARK_OCR_LANG to a \
             language you have."
        ));
    }
    let said: String = stderr
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty() && !is_notice(l))
        .map(|l| format!(": {}", l.chars().take(200).collect::<String>()))
        .unwrap_or_default();
    OcrError::Failed(match code {
        Some(code) => format!("Tesseract failed (exit code {code}){said}"),
        None => format!("Tesseract was stopped{said}"),
    })
}

/// A line Tesseract prints on every run, failed or not.
fn is_notice(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.starts_with("estimating resolution")
        || lower.starts_with("warning: invalid resolution")
        || lower.starts_with("detected ")
        || lower.starts_with("tesseract open source ocr engine")
}

/// A Tesseract to read with, and how.
#[derive(Debug, Clone)]
pub struct Tesseract {
    pub program: PathBuf,
    /// The folder it runs in.
    pub dir: PathBuf,
    /// Tesseract's language names, joined with `+`.
    pub language: String,
    /// How long one image (or tile) may take.
    pub timeout: Duration,
}

impl Tesseract {
    /// The system's Tesseract, or what to install when there is none.
    pub fn system() -> Result<Tesseract, OcrError> {
        let places: Vec<&Path> = PLACES.iter().map(Path::new).collect();
        let program = find(&places).ok_or_else(|| OcrError::NoEngine(NOT_INSTALLED.to_string()))?;
        Ok(Tesseract {
            program,
            dir: work_dir()?,
            language: language(),
            timeout: TIMEOUT,
        })
    }

    /// Read one image (RGBA, no bigger than `MAX_SIDE` a side). The words'
    /// boxes are in the image's pixels.
    pub fn read_image(
        &self,
        pixels: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Vec<Line>, OcrError> {
        super::check_size(pixels, width, height)?;
        let started = Instant::now();
        let finished = run(
            &self.program,
            &arguments(&self.language),
            &self.dir,
            ppm(pixels, width, height),
            self.timeout,
        )
        .map_err(|e| match e {
            RunError::NotFound => OcrError::NoEngine(NOT_INSTALLED.to_string()),
            RunError::CantRun(why) => OcrError::Failed(format!(
                "Tesseract ({}) couldn't run: {why}",
                self.program.display()
            )),
            RunError::TimedOut => OcrError::Failed(format!(
                "Tesseract was still reading after {} seconds and was stopped",
                self.timeout.as_secs()
            )),
        })?;
        if !finished.success {
            return Err(failure(&finished.stderr, finished.code, &self.language));
        }
        let lines = parse_tsv(&String::from_utf8_lossy(&finished.stdout));
        tracing::debug!(
            "Tesseract read {width} x {height} in {} ms",
            started.elapsed().as_millis()
        );
        Ok(lines)
    }

    /// Read an image of any size: in tiles no bigger than `max_side` a side
    /// when it is bigger than that.
    pub fn recognize(
        &self,
        pixels: &[u8],
        width: u32,
        height: u32,
        max_side: u32,
    ) -> Result<Page, OcrError> {
        let tile = super::tiles::tile_side(max_side);
        super::tiles::read_tiled(
            pixels,
            width,
            height,
            tile,
            super::tiles::overlap_for(tile),
            &mut |rgba, w, h| self.read_image(rgba, w, h),
        )
    }
}

/// Read an image with the system's Tesseract.
pub fn recognize(pixels: &[u8], width: u32, height: u32) -> Result<Page, OcrError> {
    Tesseract::system()?.recognize(pixels, width, height, MAX_SIDE)
}
