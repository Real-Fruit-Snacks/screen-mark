//! Tries the UI element walk for anchors (`src/walker.rs`, `src/uia.rs`)
//! on real windows, and prints counts and timings only: never an element's
//! name, a window's title or a program's name. Windows are told apart by
//! the kind of app their window class says they are.
//!
//! For each visible window it measures one cached request for the whole
//! subtree (`FindAllBuildCache`, three times: the first wakes an app's
//! accessibility up), the tree read the walk uses, and a whole walk with
//! its event watch, and says whether the walk threw the window's part away.
//!
//! With `--explorer` it first opens a File Explorer window on the Windows
//! folder, and with `--edge <path to msedge.exe>` an Edge window, on a
//! fresh profile in a scratch folder, showing a long page it writes there
//! (with `--busy`, the page adds a row and scrolls itself every 250 ms).
//! For the Edge window it also counts events while the page is idle,
//! covers it with a window of its own to see whether the page's elements
//! survive being hidden, and moves it to see that the walk notices. Both
//! are closed at the end; nothing else is touched.
//!
//! Everything logged is checked for the text planted in the page, which
//! must not appear.
//!
//! Run: cargo run --example anchor_probe -- [--explorer] [--edge <msedge.exe> [--busy]]

#[cfg(target_os = "windows")]
fn main() {
    std::process::exit(probe::run());
}

#[cfg(not(target_os = "windows"))]
fn main() {
    eprintln!("anchor_probe tries UI Automation, so it runs on Windows only");
}

#[cfg(target_os = "windows")]
mod probe {
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use screen_mark::uia::ElementReader;
    use screen_mark::walker::{self, Reader, WalkRequest};
    use screen_mark::window_detect::{self, DetectedWindow};
    use windows::core::{w, Interface};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        AutomationElementMode_None, CUIAutomation8, IUIAutomation, IUIAutomation2,
        IUIAutomationCacheRequest, TreeScope_Element, TreeScope_Subtree,
        UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId, UIA_ControlTypePropertyId,
        UIA_IsOffscreenPropertyId, UIA_NamePropertyId,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetClassNameW, PostMessageW, SetWindowPos, ShowWindow,
        SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNOACTIVATE, WM_CLOSE, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    /// Text planted in the page, which must never reach the log.
    const SECRET: &str = "SECRET-7f3a";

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

    fn per_monitor_dpi() {
        use windows::Win32::UI::HiDpi::{
            SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };
        // SAFETY: called once, before any window.
        let _ =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    }

    fn hwnd(w: &DetectedWindow) -> HWND {
        HWND(w.handle as *mut core::ffi::c_void)
    }

    fn class_of(w: &DetectedWindow) -> String {
        let mut buf = [0u16; 256];
        // SAFETY: writes into a buffer we own.
        let n = unsafe { GetClassNameW(hwnd(w), &mut buf) }.max(0) as usize;
        String::from_utf16_lossy(&buf[..n])
    }

    /// The kind of app a window class says it is: what is printed instead
    /// of its title or its program.
    fn kind(class: &str, pid: u32, edge: Option<u32>) -> &'static str {
        match class {
            "Chrome_WidgetWin_1" if Some(pid) == edge => "Edge (started here)",
            c if c.starts_with("Chrome_WidgetWin") => "Chromium or Electron",
            "CabinetWClass" => "File Explorer",
            c if c.starts_with("HwndWrapper") => "WPF",
            "WinUIDesktopWin32WindowClass" => "WinUI 3",
            "ApplicationFrameWindow" | "Windows.UI.Core.CoreWindow" => "UWP",
            "ConsoleWindowClass" | "CASCADIA_HOSTING_WINDOW_CLASS" => "console or terminal",
            "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW" => "shell",
            c if c.starts_with("Afx:") || c.starts_with("WindowsForms") => "MFC or WinForms",
            _ => "other Win32",
        }
    }

    struct Uia {
        automation: IUIAutomation,
        request: IUIAutomationCacheRequest,
    }

    impl Uia {
        fn new() -> Uia {
            // SAFETY: COM calls on this thread, set up for the MTA below.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let automation: IUIAutomation =
                    CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).unwrap();
                if let Ok(a) = automation.cast::<IUIAutomation2>() {
                    let _ = a.SetConnectionTimeout(2000);
                    let _ = a.SetTransactionTimeout(3000);
                }
                let request = automation.CreateCacheRequest().unwrap();
                for p in [
                    UIA_ControlTypePropertyId,
                    UIA_BoundingRectanglePropertyId,
                    UIA_IsOffscreenPropertyId,
                    UIA_NamePropertyId,
                    UIA_AutomationIdPropertyId,
                ] {
                    request.AddProperty(p).unwrap();
                }
                request.SetTreeScope(TreeScope_Element).unwrap();
                request
                    .SetAutomationElementMode(AutomationElementMode_None)
                    .unwrap();
                Uia {
                    automation,
                    request,
                }
            }
        }

        /// One `FindAllBuildCache` over the window's subtree in the control
        /// view: how many elements, and how long.
        fn find_all(&self, w: &DetectedWindow) -> Result<(usize, Duration), String> {
            let started = Instant::now();
            // SAFETY: COM calls on live objects of this thread.
            unsafe {
                let root = self
                    .automation
                    .ElementFromHandle(hwnd(w))
                    .map_err(|e| format!("{:#010x}", e.code().0))?;
                let condition = self
                    .automation
                    .ControlViewCondition()
                    .map_err(|e| format!("{:#010x}", e.code().0))?;
                let all = root
                    .FindAllBuildCache(TreeScope_Subtree, &condition, &self.request)
                    .map_err(|e| format!("{:#010x}", e.code().0))?;
                let n = all.Length().unwrap_or(0) as usize;
                Ok((n, started.elapsed()))
            }
        }
    }

    fn ms(d: Duration) -> String {
        format!("{:.0} ms", d.as_secs_f64() * 1000.0)
    }

    /// Measure one window: three `FindAllBuildCache` requests, the walk's
    /// tree read, and a whole walk.
    fn measure(uia: &Uia, reader: &mut ElementReader, w: &DetectedWindow, label: &str) {
        let mut line = format!("{label}: frame {}x{}", w.rect.2, w.rect.3);
        for i in 0..3 {
            match uia.find_all(w) {
                Ok((n, t)) => line += &format!("; FindAll #{} {n} in {}", i + 1, ms(t)),
                Err(e) => line += &format!("; FindAll #{} failed {e}", i + 1),
            }
        }
        let started = Instant::now();
        match reader.read(w, Duration::from_secs(3)) {
            Ok((_, nodes)) => {
                line += &format!("; tree read {} in {}", nodes.len(), ms(started.elapsed()))
            }
            Err(e) => line += &format!("; tree read failed: {e}"),
        }
        let started = Instant::now();
        match reader.watch(w, Duration::from_secs(3)) {
            Ok(watch) => {
                let added = started.elapsed();
                std::thread::sleep(Duration::from_secs(1));
                let changed = watch.changed();
                let started = Instant::now();
                watch.stop();
                line += &format!(
                    "; watch on {}, off {}, events in 1 s idle: {}",
                    ms(added),
                    ms(started.elapsed()),
                    if changed { "yes" } else { "none" }
                );
            }
            Err(e) => line += &format!("; watch failed: {e}"),
        }
        println!("{line}");
    }

    /// Whole walks of one window, as a capture would: how long each took,
    /// how many elements came back, and how many threw the window's part
    /// away.
    fn walks(reader: &mut ElementReader, w: &DetectedWindow, label: &str, times: u32) {
        let mut kept = Vec::new();
        let mut dropped = 0;
        let mut took = Vec::new();
        for _ in 0..times {
            let request = WalkRequest {
                grabbed_at: Instant::now(),
                windows: vec![*w],
                targets: vec![0],
            };
            let started = Instant::now();
            let (snapshot, watches) = walker::walk(reader, &request, started, &|| false);
            took.push(started.elapsed());
            for watch in watches {
                watch.stop();
            }
            match snapshot {
                Some(s) if s.elements.is_empty() => dropped += 1,
                Some(s) => kept.push(s.elements.len()),
                None => dropped += 1,
            }
        }
        let max = took.iter().max().copied().unwrap_or_default();
        println!(
            "{label}: {times} walks, {} kept ({:?} elements), {dropped} thrown away, slowest {}",
            kept.len(),
            kept,
            ms(max)
        );
    }

    fn page(dir: &Path, busy: bool) -> PathBuf {
        let mut html =
            format!("<!doctype html><title>probe {SECRET}</title><body><h1>{SECRET}</h1><table>");
        for i in 0..2000 {
            html += &format!(
                "<tr><td><button>{SECRET} {i}</button></td><td><a href='#r{i}'>row {i}</a></td>\
                 <td><input value='v{i}'></td></tr>"
            );
        }
        html += "</table>";
        if busy {
            html += "<script>let n=0;setInterval(()=>{const p=document.createElement('p');\
                     p.textContent='added '+(n++);document.body.prepend(p);window.scrollBy(0,40);},250);\
                     </script>";
        }
        let path = dir.join(if busy { "busy.html" } else { "page.html" });
        std::fs::write(&path, html).unwrap();
        path
    }

    /// The first new window `found` names that wasn't in `before`, waiting
    /// up to `wait` for one.
    fn new_window(
        before: &[DetectedWindow],
        wait: Duration,
        found: impl Fn(&DetectedWindow) -> bool,
    ) -> Option<DetectedWindow> {
        let until = Instant::now() + wait;
        while Instant::now() < until {
            let now = window_detect::enumerate_windows();
            if let Some(w) = now
                .iter()
                .find(|w| !before.iter().any(|b| b.handle == w.handle) && found(w))
            {
                return Some(*w);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        None
    }

    fn refreshed(w: &DetectedWindow) -> Option<DetectedWindow> {
        window_detect::enumerate_windows()
            .into_iter()
            .find(|x| x.handle == w.handle)
    }

    /// A topmost window of the probe's own over `w`, as the overlay covers
    /// what it captures; it never takes the focus.
    fn cover(w: &DetectedWindow) -> HWND {
        let (x, y, cw, ch) = w.rect;
        // SAFETY: plain Win32 calls on this thread's own window.
        unsafe {
            let c = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("probe cover"),
                WS_POPUP,
                x,
                y,
                cw,
                ch,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let _ = ShowWindow(c, SW_SHOWNOACTIVATE);
            c
        }
    }

    fn edge_checks(uia: &Uia, reader: &mut ElementReader, edge: &DetectedWindow, busy: bool) {
        let label = if busy {
            "Edge, busy page"
        } else {
            "Edge, still page"
        };
        measure(uia, reader, edge, label);
        walks(reader, edge, label, 10);

        // Hidden under a window of ours, as under the overlay.
        let before = uia.find_all(edge).map(|(n, _)| n).unwrap_or(0);
        let c = cover(edge);
        std::thread::sleep(Duration::from_secs(3));
        let under = uia.find_all(edge);
        walks(reader, edge, &format!("{label}, covered 3 s"), 3);
        // SAFETY: our own window.
        unsafe {
            let _ = DestroyWindow(c);
        }
        match under {
            Ok((n, t)) => println!(
                "{label}: {before} elements uncovered, {n} after 3 s covered (read in {})",
                ms(t)
            ),
            Err(e) => println!("{label}: covered read failed {e}"),
        }

        // Moved between the grab and the end of the walk: the frame check.
        let request = WalkRequest {
            grabbed_at: Instant::now(),
            windows: vec![*edge],
            targets: vec![0],
        };
        // SAFETY: moves the window this probe started, and back.
        unsafe {
            let _ = SetWindowPos(
                hwnd(edge),
                None,
                edge.rect.0 + 40,
                edge.rect.1 + 40,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let (snapshot, watches) = walker::walk(reader, &request, Instant::now(), &|| false);
        for watch in watches {
            watch.stop();
        }
        println!(
            "{label}: moved after the grab, the walk kept {} elements",
            snapshot.map(|s| s.elements.len()).unwrap_or(0)
        );
        // SAFETY: as above.
        unsafe {
            let _ = SetWindowPos(
                hwnd(edge),
                None,
                edge.rect.0,
                edge.rect.1,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn close_window(w: &DetectedWindow) {
        // SAFETY: a window this probe opened.
        unsafe {
            let _ = PostMessageW(Some(hwnd(w)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    fn stop_edge(mut child: Child, browser: Option<u32>, profile: &Path) {
        // Its whole tree: the launcher hands over to a browser process,
        // which leaves helpers behind otherwise.
        for pid in browser.into_iter().chain([child.id()]) {
            let _ = Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .output();
        }
        let _ = child.wait();
        std::thread::sleep(Duration::from_secs(1));
        let _ = std::fs::remove_dir_all(profile);
    }

    pub fn run() -> i32 {
        per_monitor_dpi();
        let log = Log::default();
        let writer = log.clone();
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .init();
        let args: Vec<String> = std::env::args().collect();
        let explorer = args.iter().any(|a| a == "--explorer");
        let busy = args.iter().any(|a| a == "--busy");
        let edge_path = args
            .iter()
            .position(|a| a == "--edge")
            .and_then(|i| args.get(i + 1))
            .cloned();

        let uia = Uia::new();
        let mut reader = ElementReader::new().expect("UI Automation");
        let scratch = std::env::temp_dir().join(format!("anchor-probe-{}", std::process::id()));
        std::fs::create_dir_all(&scratch).unwrap();

        // Windows that were already open, by kind.
        let open = window_detect::enumerate_windows();
        println!("{} visible windows", open.len());
        let mut measured = 0;
        for w in open.iter().filter(|w| !w.is_own() && w.caption) {
            if w.rect.2 < 200 || w.rect.3 < 150 || measured >= 10 {
                continue;
            }
            measured += 1;
            let label = format!(
                "open window {measured} ({})",
                kind(&class_of(w), w.pid, None)
            );
            measure(&uia, &mut reader, w, &label);
            walks(&mut reader, w, &label, 3);
        }

        if explorer {
            let before = window_detect::enumerate_windows();
            let _ = Command::new("explorer.exe")
                .arg("/n,C:\\Windows\\System32")
                .spawn();
            match new_window(&before, Duration::from_secs(10), |w| {
                class_of(w) == "CabinetWClass"
            }) {
                Some(w) => {
                    std::thread::sleep(Duration::from_secs(2));
                    let w = refreshed(&w).unwrap_or(w);
                    measure(&uia, &mut reader, &w, "File Explorer (started here)");
                    walks(&mut reader, &w, "File Explorer (started here)", 10);
                    close_window(&w);
                }
                None => println!("File Explorer: no new window came up"),
            }
        }

        if let Some(path) = edge_path {
            let profile = scratch.join("edge-profile");
            let page = page(&scratch, busy);
            let before = window_detect::enumerate_windows();
            let child = Command::new(path)
                .arg(format!("--user-data-dir={}", profile.display()))
                .args([
                    "--no-first-run",
                    "--no-default-browser-check",
                    "--new-window",
                ])
                .arg(format!(
                    "file:///{}",
                    page.display().to_string().replace('\\', "/")
                ))
                .spawn();
            match child {
                Ok(child) => {
                    // The launcher hands over to a browser process of its
                    // own: the new browser window is the one.
                    let found = new_window(&before, Duration::from_secs(20), |w| {
                        class_of(w) == "Chrome_WidgetWin_1" && w.caption
                    });
                    let browser = found.map(|w| w.pid);
                    match found {
                        Some(w) => {
                            // Let the page load.
                            std::thread::sleep(Duration::from_secs(4));
                            let w = refreshed(&w).unwrap_or(w);
                            edge_checks(&uia, &mut reader, &w, busy);
                        }
                        None => println!("Edge: no window came up"),
                    }
                    stop_edge(child, browser, &profile);
                }
                Err(e) => println!("Edge didn't start: {e}"),
            }
        }
        let _ = std::fs::remove_dir_all(&scratch);

        let logged = String::from_utf8_lossy(&log.0.lock().unwrap()).into_owned();
        if args.iter().any(|a| a == "--log") {
            for line in logged.lines().filter(|l| l.contains("UI elements")) {
                println!("  {}", line.split("UI elements").nth(1).unwrap_or(""));
            }
        }
        let leaked = logged.contains(SECRET);
        println!(
            "log: {} lines, planted text {}",
            logged.lines().count(),
            if leaked { "FOUND" } else { "not found" }
        );
        i32::from(leaked)
    }
}
