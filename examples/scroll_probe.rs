//! Tries automatic scrolling's platform layer (`src/uia.rs`,
//! `src/scroll_input.rs`) on a window of its own, and nothing else.
//!
//! It starts a second copy of itself that shows a list of 300 lines (a Win32
//! list box, always on top, without taking the focus), then from this
//! process: finds the list through UI Automation at its centre, scrolls it
//! by a line, by part of a view and by a page, steps it to 100%, and checks
//! that a step at the end doesn't move it. Everything logged is captured
//! and checked for the list's text and the window's title, which must not
//! appear in it.
//!
//! With `--wheel` it also scrolls the list with the mouse wheel. That moves
//! the pointer onto the list for a moment and back. It refuses unless the
//! window at the list's centre is the probe's own; leave the mouse alone
//! while it runs.
//!
//! The list closes when the probe ends, or after a minute.
//!
//! Run: cargo run --example scroll_probe [-- --wheel]

#[cfg(target_os = "windows")]
fn main() {
    if std::env::args().any(|a| a == "--host") {
        host::run();
    } else {
        std::process::exit(probe::run(std::env::args().any(|a| a == "--wheel")));
    }
}

#[cfg(not(target_os = "windows"))]
fn main() {
    eprintln!("scroll_probe tries UI Automation and SendInput, so it runs on Windows only");
}

/// Text planted in the list and its title, which must never reach the log.
#[cfg(target_os = "windows")]
const SECRET: &str = "SECRET-7f3a";

#[cfg(target_os = "windows")]
fn per_monitor_dpi() {
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    // As the app does (main.rs): physical pixels everywhere.
    // SAFETY: called once, before any window.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// The second process: a list box to scroll.
#[cfg(target_os = "windows")]
mod host {
    use std::io::Read;
    use std::time::Duration;

    use windows::core::{w, HSTRING};
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DispatchMessageW, GetClientRect, GetMessageW, PostThreadMessageW,
        SendMessageW, ShowWindow, TranslateMessage, LBS_NOINTEGRALHEIGHT, LB_ADDSTRING, MSG,
        SW_SHOWNOACTIVATE, WINDOW_STYLE, WM_QUIT, WS_BORDER, WS_CAPTION, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VSCROLL,
    };

    pub fn run() {
        super::per_monitor_dpi();
        let title = HSTRING::from(format!("scroll probe {}", super::SECRET));
        // SAFETY: plain Win32 calls on this thread's own window.
        unsafe {
            let list = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("LISTBOX"),
                &title,
                WS_POPUP
                    | WS_CAPTION
                    | WS_BORDER
                    | WS_VSCROLL
                    | WINDOW_STYLE(LBS_NOINTEGRALHEIGHT as u32),
                60,
                60,
                320,
                400,
                HWND::default(),
                None,
                HINSTANCE::default(),
                None,
            )
            .expect("a list box");
            for i in 1..=300 {
                let line = HSTRING::from(format!("{} line {i}", super::SECRET));
                SendMessageW(
                    list,
                    LB_ADDSTRING,
                    WPARAM(0),
                    LPARAM(line.as_ptr() as isize),
                );
            }
            let _ = ShowWindow(list, SW_SHOWNOACTIVATE);

            let mut client = RECT::default();
            GetClientRect(list, &mut client).expect("its client area");
            let mut origin = POINT::default();
            let _ = ClientToScreen(list, &mut origin);
            println!(
                "READY {} {} {} {}",
                origin.x,
                origin.y,
                client.right - client.left,
                client.bottom - client.top
            );

            // End when the probe closes our stdin, or after a minute.
            let thread = GetCurrentThreadId();
            let quit = move || {
                let _ = PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0));
            };
            std::thread::spawn(move || {
                let _ = std::io::stdin().read_to_end(&mut Vec::new());
                quit();
            });
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(60));
                quit();
            });

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// The first process: asks, scrolls and checks.
#[cfg(target_os = "windows")]
mod probe {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use screen_mark::scroll_input::{Method, ScrollError, Scroller, StepSize, Wheel};
    use screen_mark::uia::{Client, ScrollStep, ScrollTarget, UiaError};
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetCursorPos, GetWindowThreadProcessId, WindowFromPoint, GA_ROOT,
    };

    const WAIT: Duration = Duration::from_secs(10);

    struct Report {
        failures: u32,
    }

    impl Report {
        fn check(&mut self, ok: bool, what: &str) {
            println!("{} {what}", if ok { "ok  " } else { "FAIL" });
            if !ok {
                self.failures += 1;
            }
        }
    }

    /// Everything logged, kept to be checked.
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<u8>>>);

    impl Write for Log {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    pub fn run(wheel: bool) -> i32 {
        super::per_monitor_dpi();
        let log = Log::default();
        let writer = log.clone();
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .init();

        let mut host = Command::new(std::env::current_exe().expect("this program"))
            .arg("--host")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the list's process");
        let code = match ready(&mut host) {
            Some(rect) => checks(&host, rect, wheel, &log),
            None => {
                println!("FAIL the list didn't come up");
                1
            }
        };
        close(host);
        code
    }

    fn ready(host: &mut Child) -> Option<(i32, i32, i32, i32)> {
        let mut line = String::new();
        BufReader::new(host.stdout.take()?)
            .read_line(&mut line)
            .ok()?;
        let n: Vec<i32> = line
            .strip_prefix("READY ")?
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        (n.len() == 4).then(|| (n[0], n[1], n[2], n[3]))
    }

    fn close(mut host: Child) {
        drop(host.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = host.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = host.kill();
        let _ = host.wait();
    }

    fn window_owner_at(at: (i32, i32)) -> u32 {
        let mut pid = 0;
        // SAFETY: plain Win32 calls; writes one u32 we own.
        unsafe {
            let window = GetAncestor(WindowFromPoint(POINT { x: at.0, y: at.1 }), GA_ROOT);
            GetWindowThreadProcessId(window, Some(&mut pid));
        }
        pid
    }

    fn cursor() -> (i32, i32) {
        let mut p = POINT::default();
        // SAFETY: writes one POINT we own.
        let _ = unsafe { GetCursorPos(&mut p) };
        (p.x, p.y)
    }

    fn checks(host: &Child, rect: (i32, i32, i32, i32), wheel: bool, log: &Log) -> i32 {
        let mut report = Report { failures: 0 };
        let centre = (rect.0 + rect.2 / 2, rect.1 + rect.3 / 2);
        println!(
            "list at {},{} size {}x{}, centre {},{}",
            rect.0, rect.1, rect.2, rect.3, centre.0, centre.1
        );
        // Wait for the list to be drawn and on top.
        let deadline = Instant::now() + Duration::from_secs(5);
        while window_owner_at(centre) != host.id() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        if window_owner_at(centre) != host.id() {
            println!("FAIL another window is at the list's centre; nothing was scrolled");
            return 1;
        }

        let client = Client::start().expect("the UI Automation thread");
        let started = Instant::now();
        let target: ScrollTarget = match client.find_scrollable(centre).wait(WAIT) {
            Ok(Some(target)) => target,
            other => {
                println!("FAIL no scrollable element at the centre: {other:?}");
                return 1;
            }
        };
        let info = *target.info();
        println!(
            "found in {:?}: control type {}, {} level(s) up, bounds {:?}, at {:?}% with {:.1}% in view",
            started.elapsed(),
            info.control_type,
            info.depth,
            info.bounds,
            info.position.percent,
            info.position.view_size
        );
        // Never scroll anything but the probe's own list.
        if info.process_id != host.id() {
            println!("FAIL the element found belongs to another process; nothing was scrolled");
            return 1;
        }
        report.check(info.position.percent == Some(0.0), "the list starts at 0%");
        report.check(
            info.position.view_size > 0.0 && info.position.view_size < 100.0,
            "part of the list is in view",
        );

        let other = Client::start().expect("a second UI Automation thread");
        report.check(
            matches!(other.position(&target).wait(WAIT), Err(UiaError::Gone)),
            "another client doesn't know the target",
        );
        drop(other);

        let mut last = info.position;
        if wheel {
            let before = cursor();
            match Wheel::at(centre) {
                Ok(mut w) => {
                    let first = w.scroll(3);
                    std::thread::sleep(Duration::from_millis(200));
                    let second = w.scroll(3);
                    std::thread::sleep(Duration::from_millis(200));
                    let after = cursor();
                    match (first, second) {
                        (Err(ScrollError::WheelGoesToFocus), _) => println!(
                            "skip the wheel: Windows is set to send it to the focused window"
                        ),
                        (Err(ScrollError::NoInputDesktop), _) => {
                            println!("skip the wheel: the screen is locked")
                        }
                        (Ok(()), Ok(())) => {
                            let now = client.position(&target).wait(WAIT).expect("a position");
                            println!("wheel: {:?}% -> {:?}%", last.percent, now.percent);
                            report.check(now.moved_since(&last), "the wheel scrolled the list");
                            report.check(
                                after == before,
                                "the pointer is back where it was after the wheel",
                            );
                            last = now;
                        }
                        (Ok(()), Err(ScrollError::PointerMoved)) => {
                            println!("skip the wheel: the mouse moved during the probe")
                        }
                        (a, b) => report.check(false, &format!("the wheel: {a:?}, {b:?}")),
                    }
                }
                Err(e) => report.check(false, &format!("wheel input at the list: {e}")),
            }
        }

        for (step, name) in [
            (ScrollStep::Line, "a line"),
            (ScrollStep::View(0.6), "0.6 of a view"),
            (ScrollStep::Page, "a page"),
        ] {
            let now = client.scroll(&target, step).wait(WAIT).expect("a scroll");
            println!("{name}: {:?}% -> {:?}%", last.percent, now.percent);
            report.check(
                now.moved_since(&last),
                &format!("scrolling {name} moved the list"),
            );
            let read = client.position(&target).wait(WAIT).expect("a position");
            report.check(read == now, "the position read back agrees");
            last = now;
        }
        drop(target);

        let started = Instant::now();
        let mut scroller = match Scroller::at(centre, Some(&client), StepSize::default()) {
            Ok(s) => s,
            Err(e) => {
                report.check(false, &format!("a scroller at the centre: {e}"));
                return 1;
            }
        };
        report.check(
            scroller.method() == Method::ScrollPattern,
            "the scroller uses UI Automation for a list box",
        );
        let mut steps = 0;
        let mut end = None;
        while steps < 300 {
            steps += 1;
            match scroller.step() {
                Ok(step) if step.at_end => {
                    end = Some(step);
                    break;
                }
                Ok(step) if step.moved != Some(true) => {
                    report.check(false, &format!("step {steps} didn't move: {step:?}"));
                    break;
                }
                Ok(_) => {}
                Err(e) => {
                    report.check(false, &format!("step {steps}: {e}"));
                    break;
                }
            }
        }
        println!("{steps} step(s) to the end in {:?}", started.elapsed());
        report.check(end.is_some(), "stepping reached 100%");
        match scroller.step() {
            Ok(step) => {
                report.check(step.moved == Some(false), "a step at the end doesn't move");
                report.check(step.at_end, "and still reports the end");
            }
            Err(e) => report.check(false, &format!("a step at the end: {e}")),
        }

        let logged = String::from_utf8_lossy(&log.0.lock().unwrap()).into_owned();
        println!("--- logged ---\n{}--------------", logged);
        report.check(
            !logged.contains(super::SECRET),
            "the log names no element and no window",
        );

        if report.failures == 0 {
            println!("all checks passed");
            0
        } else {
            println!("{} check(s) failed", report.failures);
            1
        }
    }
}
