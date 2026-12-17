//! A stand-in for Tesseract that `tests/tesseract_tests.rs` compiles and
//! runs, so the process plumbing in `src/ocr/tesseract.rs` is tested on
//! every platform. Not a test itself: cargo only builds `tests/*.rs`.
//!
//! What it does depends on `mode.txt` beside it (tests run at once, so one
//! environment variable can't serve them all):
//! - missing or `colors`: read the PPM on stdin and print, as Tesseract's
//!   TSV, a word for each colour (r = 4 * (k + 1), g = 0, b = 100) it finds,
//!   named `word<k>`, ten words to a line;
//! - `echo`: read stdin and print words that say what it was given: its
//!   folder, each argument and how many bytes came in;
//! - `words`: read stdin and print the words in `words.txt` beside it
//!   (`text,left,top,width,height;...`, one line);
//! - `chatty`: write 2 MB to stdout and stderr before reading stdin, then
//!   act as `colors`;
//! - `no-language`: say what Tesseract says without its language data and
//!   fail, without reading stdin;
//! - `fail`: read stdin, print notices and an error, and fail;
//! - `hang`: never finish.

use std::io::{Read, Write};

const HEADER: &str =
    "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext";

/// `name` beside this program, if it is there.
fn beside(name: &str) -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    std::fs::read_to_string(exe.with_file_name(name)).ok()
}

fn main() {
    let mode = beside("mode.txt").unwrap_or_default();
    let mode = mode.trim();
    match mode {
        "no-language" => {
            eprintln!(
                "Error opening data file /usr/share/tesseract-ocr/5/tessdata/xyz.traineddata"
            );
            eprintln!("Please make sure the TESSDATA_PREFIX environment variable is set to your \"tessdata\" directory.");
            eprintln!("Failed loading language 'xyz'");
            eprintln!("Tesseract couldn't load any languages!");
            eprintln!("Could not initialize tesseract.");
            std::process::exit(1);
        }
        "hang" => loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        },
        "fail" => {
            let _ = read_stdin();
            eprintln!("Estimating resolution as 96");
            eprintln!("Error in pixReadMem: Unknown format: no pix returned");
            eprintln!("Estimating resolution as 96");
            std::process::exit(1);
        }
        "echo" => {
            let input = read_stdin();
            let mut words = vec![format!(
                "cwd={}",
                std::env::current_dir().unwrap().display()
            )];
            words.extend(std::env::args().skip(1).map(|a| format!("arg={a}")));
            words.push(format!("bytes={}", input.len()));
            let mut out = String::from(HEADER);
            out.push('\n');
            for (i, w) in words.iter().enumerate() {
                out.push_str(&format!(
                    "5\t1\t1\t1\t{}\t1\t0\t{}\t10\t10\t95\t{w}\n",
                    i + 1,
                    i * 20
                ));
            }
            print!("{out}");
        }
        "words" => {
            let _ = read_stdin();
            let spec = beside("words.txt").unwrap_or_default();
            let mut out = String::from(HEADER);
            out.push('\n');
            for (i, word) in spec.split(';').filter(|w| !w.is_empty()).enumerate() {
                let f: Vec<&str> = word.split(',').collect();
                out.push_str(&format!(
                    "5\t1\t1\t1\t1\t{}\t{}\t{}\t{}\t{}\t91.5\t{}\n",
                    i + 1,
                    f[1],
                    f[2],
                    f[3],
                    f[4],
                    f[0]
                ));
            }
            eprintln!("Estimating resolution as 96");
            print!("{out}");
        }
        "chatty" => {
            let noise = vec![b'.'; 2 * 1024 * 1024];
            std::io::stdout().write_all(&noise).unwrap();
            std::io::stdout().write_all(b"\n").unwrap();
            std::io::stderr().write_all(&noise).unwrap();
            colors();
        }
        _ => colors(),
    }
}

fn read_stdin() -> Vec<u8> {
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).unwrap();
    input
}

/// Parse a binary PPM: width, height and the RGB bytes.
fn ppm(input: &[u8]) -> (usize, usize, &[u8]) {
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 {
        while input[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while !input[i].is_ascii_whitespace() {
            i += 1;
        }
        fields.push(std::str::from_utf8(&input[start..i]).unwrap().to_string());
    }
    assert_eq!(fields[0], "P6");
    assert_eq!(fields[3], "255");
    let (w, h): (usize, usize) = (fields[1].parse().unwrap(), fields[2].parse().unwrap());
    let body = &input[i + 1..];
    assert_eq!(body.len(), w * h * 3, "the PPM holds exactly the pixels");
    (w, h, body)
}

fn colors() {
    let input = read_stdin();
    let (w, h, rgb) = ppm(&input);
    // Per colour: left, top, right, bottom.
    let mut boxes: Vec<Option<(usize, usize, usize, usize)>> = vec![None; 64];
    for y in 0..h {
        for x in 0..w {
            let p = &rgb[(y * w + x) * 3..][..3];
            if p[1] != 0 || p[2] != 100 || p[0] % 4 != 0 || p[0] == 0 {
                continue;
            }
            let k = p[0] as usize / 4 - 1;
            if k >= boxes.len() {
                continue;
            }
            let b = boxes[k].get_or_insert((x, y, x, y));
            b.0 = b.0.min(x);
            b.1 = b.1.min(y);
            b.2 = b.2.max(x);
            b.3 = b.3.max(y);
        }
    }
    let mut out = String::from(HEADER);
    out.push('\n');
    out.push_str(&format!("1\t1\t0\t0\t0\t0\t0\t0\t{w}\t{h}\t-1\t\n"));
    for (k, b) in boxes.iter().enumerate() {
        if let Some((l, t, r, btm)) = b {
            out.push_str(&format!(
                "5\t1\t1\t1\t{}\t{}\t{l}\t{t}\t{}\t{}\t90\tword{k}\n",
                k / 10 + 1,
                k % 10 + 1,
                r - l + 1,
                btm - t + 1
            ));
        }
    }
    eprintln!("Estimating resolution as 96");
    print!("{out}");
}
