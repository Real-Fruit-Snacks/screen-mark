//! How long scrolling capture's work takes per frame: the stitcher at the
//! region sizes where it matters (a 4K monitor, and 1080p), and on Windows
//! and X11 the region grab itself. A session takes 10 to 20 frames a second,
//! so each frame's work has to stay well under 50 ms.
//!
//! The frames are made up: a tall page of text-like lines, viewed at steps
//! of about one mouse-wheel notch. The last case feeds a frame that lines up
//! nowhere, which searches the whole stitched image: the slowest push.
//!
//! Run: cargo run --release --example stitch_bench

use std::time::{Duration, Instant};

use screen_mark::stitch::{End, Frame, Step, Stitcher};

/// xorshift, so every run times the same frames.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        (x >> 32) as u32
    }
    fn range(&mut self, lo: u32, hi: u32) -> u32 {
        lo + self.next() % (hi - lo + 1)
    }
}

/// Lines of dark glyph-like runs on white, every line different.
fn page(w: u32, h: u32, seed: u64) -> Vec<u8> {
    let mut px = vec![255u8; w as usize * h as usize * 4];
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut y = 10;
    while y + 16 < h {
        let end = rng.range(w * 3 / 10, w - w / 20 - 12);
        let mut x = 12;
        while x + 10 < end {
            let gw = rng.range(3, 8);
            let top = y + rng.range(0, 3);
            let bottom = y + 10 + rng.range(0, 3);
            let ink = rng.range(20, 90) as u8;
            for yy in top..bottom {
                let row = yy as usize * w as usize;
                for xx in x..x + gw {
                    let i = (row + xx as usize) * 4;
                    px[i..i + 3].copy_from_slice(&[ink, ink, ink]);
                }
            }
            x += gw + rng.range(3, 5);
        }
        y += 20 + if rng.range(0, 4) == 0 { 14 } else { 0 };
    }
    px
}

fn view(page: &[u8], w: u32, top: u32, h: u32) -> &[u8] {
    let stride = w as usize * 4;
    &page[top as usize * stride..(top + h) as usize * stride]
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn bench_stitch(w: u32, h: u32, page_h: u32, step: u32) {
    let page = page(w, page_h, 7);
    let mut st = Stitcher::new(Frame::new(view(&page, w, 0, h), w, h).unwrap(), u32::MAX).unwrap();
    let mut times = Vec::new();
    let mut top = 0;
    while top + step + h <= page_h {
        top += step;
        let frame = Frame::new(view(&page, w, top, h), w, h).unwrap();
        let t = Instant::now();
        let s = st.push(frame).unwrap();
        times.push(t.elapsed());
        assert_eq!(s, Step::Grew(step), "at {top}");
    }
    // A pause: the same view again.
    let t = Instant::now();
    let same = st
        .push(Frame::new(view(&page, w, top, h), w, h).unwrap())
        .unwrap();
    let unchanged = t.elapsed();
    assert_eq!(same, Step::Unchanged);
    // A view from another page: no overlap anywhere, so the whole stitched
    // image is searched before it is dropped.
    let other = self::page(w, h, 99);
    let t = Instant::now();
    let lost = st.push(Frame::new(&other, w, h).unwrap()).unwrap();
    let nowhere = t.elapsed();
    assert_eq!(lost, Step::NoOverlap);
    let height = st.height();
    let t = Instant::now();
    let out = st.finish(End::Finished);
    let finish = t.elapsed();
    assert_eq!(out.height, page_h.min(top + h));

    times.sort();
    let median = times[times.len() / 2];
    let worst = *times.last().unwrap();
    println!(
        "{w}x{h} region, {} frames {step} px apart, {height} px stitched:\n  \
         push median {:.1} ms, slowest {:.1} ms; unchanged view {:.1} ms; \
         lined up nowhere {:.1} ms; finish {:.1} ms",
        times.len(),
        ms(median),
        ms(worst),
        ms(unchanged),
        ms(nowhere),
        ms(finish),
    );
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn bench_grab() {
    use screen_mark::display::Rect;
    let capturer = match screen_mark::capture::create_capturer() {
        Ok(c) => c,
        Err(e) => {
            println!("region grab: no capturer ({e})");
            return;
        }
    };
    for (w, h) in [(1920, 1080), (3840, 2160), (800, 600)] {
        let mut grabber = match capturer.region(Rect::new(0, 0, w, h)) {
            Ok(g) => g,
            Err(e) => {
                println!("region grab {w}x{h}: {e}");
                continue;
            }
        };
        let r = grabber.rect();
        let mut times = Vec::new();
        for _ in 0..40 {
            let t = Instant::now();
            if let Err(e) = grabber.grab() {
                println!("region grab {w}x{h}: {e}");
                return;
            }
            times.push(t.elapsed());
        }
        times.sort();
        println!(
            "region grab {}x{} (asked {w}x{h}): median {:.1} ms, slowest {:.1} ms",
            r.w,
            r.h,
            ms(times[times.len() / 2]),
            ms(*times.last().unwrap())
        );
    }
}

fn main() {
    bench_stitch(3840, 2160, 24_000, 150);
    bench_stitch(3840, 1200, 12_000, 120);
    bench_stitch(1920, 1080, 12_000, 100);
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    bench_grab();
}
