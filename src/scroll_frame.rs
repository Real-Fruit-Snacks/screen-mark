//! The windows of a scrolling capture: a thin frame around the area being
//! grabbed, and a bar of controls with the height so far. Every one of them
//! is outside the area (`scroll_session::layout`), so no grab can show them,
//! and none takes focus from the app being scrolled. On Windows they are
//! also kept out of every screen grab (`WDA_EXCLUDEFROMCAPTURE`, Windows 10
//! 2004 and later), so a window that ends up over the area anyway, such as
//! one Windows resized when it crossed to a monitor with another scale,
//! still can't show in the image.
//!
//! The frame is four thin windows rather than one with a hole: a window the
//! size of the area would sit over it, and a click meant for the app could
//! land on it. The controls never take keyboard focus either; the finish
//! and cancel keys (`[hotkey] scroll_finish`, `scroll_cancel`) are global
//! hotkeys registered for the session, and a screen reader presses the
//! buttons through UI Automation.
//!
//! What the controls show, where their buttons are, and what a screen
//! reader hears are pure ([`ControlsView`]), so tests check them without a
//! display.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tiny_skia::{Color as SkColor, Paint, Pixmap, Rect as SkRect, Transform};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowAttributes, WindowId, WindowLevel};

use crate::access::{Bridge, Control, Request, Role, Snapshot};
use crate::display::{Monitor, Rect};
use crate::geometry::{Color, Point};
use crate::scroll_input::Method;
use crate::scroll_session::{layout, thousands, Layout, Mode, Progress};

/// The frame's thickness, in logical pixels.
pub const BORDER: f32 = 3.0;
/// The space between the frame and the controls.
pub const GAP: f32 = 8.0;
/// The controls' logical size.
pub const W: f32 = 640.0;
pub const H: f32 = 84.0;

const PAD: f32 = 14.0;
const BUTTON_H: f32 = 28.0;
const BUTTON_Y: f32 = 10.0;
/// How often a screen reader hears the height while only the height
/// changes. A change of mode or a note is read at once.
pub const SPEAK_EVERY: Duration = Duration::from_secs(5);

/// A button on the controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    /// Auto-scroll in manual mode; Scroll myself in automatic mode.
    Mode,
    Finish,
    Cancel,
}

impl Button {
    /// In reading order.
    pub const ALL: [Button; 3] = [Button::Mode, Button::Finish, Button::Cancel];
}

/// One of the session's keys, as the readout tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyState {
    /// Registered: pressing it works in any app. The binding, as shown.
    Ready(String),
    /// Nothing is bound.
    Unbound,
    /// It couldn't be registered: the binding, as shown, and why
    /// ("Ctrl+Alt+Esc is taken by another app"), which only a screen reader
    /// hears in full; the line on screen has room for less.
    Unavailable { key: String, why: String },
}

/// What the controls show. See the module comment.
#[derive(Debug, Clone)]
pub struct ControlsView {
    pub progress: Progress,
    /// The area was made smaller to fit the controls.
    pub inset: bool,
    pub finish_key: KeyState,
    pub cancel_key: KeyState,
    pub hover: Option<Button>,
    pub pressed: Option<Button>,
    /// What a screen reader was last given, when, and the mode and note it
    /// was about.
    spoken: Option<Spoken>,
}

#[derive(Debug, Clone)]
struct Spoken {
    text: String,
    at: Instant,
    about: (Mode, Option<String>),
}

impl ControlsView {
    pub fn new(
        progress: Progress,
        inset: bool,
        finish_key: KeyState,
        cancel_key: KeyState,
    ) -> Self {
        Self {
            progress,
            inset,
            finish_key,
            cancel_key,
            hover: None,
            pressed: None,
            spoken: None,
        }
    }

    /// A button's text.
    pub fn label(&self, button: Button) -> &'static str {
        match (button, self.progress.mode) {
            (Button::Mode, Mode::Manual) => "Auto-scroll",
            (Button::Mode, Mode::Auto) => "Scroll myself",
            (Button::Finish, _) => "Finish",
            (Button::Cancel, _) => "Cancel",
        }
    }

    /// Where each button is, in logical pixels: (x, y, w, h).
    pub fn button_rect(&self, button: Button) -> (f32, f32, f32, f32) {
        let cancel_w = 76.0;
        let finish_w = 76.0;
        let mode_w = 116.0;
        let gap = 8.0;
        let cancel_x = W - PAD - cancel_w;
        let finish_x = cancel_x - gap - finish_w;
        let mode_x = finish_x - gap - mode_w;
        match button {
            Button::Mode => (mode_x, BUTTON_Y, mode_w, BUTTON_H),
            Button::Finish => (finish_x, BUTTON_Y, finish_w, BUTTON_H),
            Button::Cancel => (cancel_x, BUTTON_Y, cancel_w, BUTTON_H),
        }
    }

    /// The button at a logical point.
    pub fn button_at(&self, x: f32, y: f32) -> Option<Button> {
        Button::ALL.into_iter().find(|b| {
            let (bx, by, bw, bh) = self.button_rect(*b);
            x >= bx && x < bx + bw && y >= by && y < by + bh
        })
    }

    /// The first line: who scrolls and the height so far.
    pub fn title(&self) -> String {
        let who = match self.progress.mode {
            Mode::Manual => "Scrolling capture",
            Mode::Auto => "Scrolling for you",
        };
        format!("{who} \u{00b7} {} px tall", thousands(self.progress.height))
    }

    /// The second line: what to do now, or what went wrong.
    pub fn hint(&self) -> String {
        if let Some(note) = &self.progress.note {
            return note.text();
        }
        match (self.progress.mode, self.progress.method) {
            (Mode::Manual, _) => {
                "Scroll the window slowly; the capture grows as it moves. Finish at the end."
                    .to_string()
            }
            (Mode::Auto, Some(Method::Wheel)) => {
                "Scrolling with the mouse wheel: leave the mouse where it is".to_string()
            }
            (Mode::Auto, _) => "Scrolling step by step until the end".to_string(),
        }
    }

    /// The third line: the session's keys, and whether the area was made
    /// smaller.
    pub fn keys_line(&self) -> String {
        self.keys_said(false)
    }

    fn keys_said(&self, why: bool) -> String {
        let mut parts = Vec::new();
        if self.inset {
            parts.push("Area made smaller to fit these controls".to_string());
        }
        parts.push(keys_text(&self.finish_key, &self.cancel_key, why));
        parts.join(" \u{00b7} ")
    }

    /// Everything a screen reader is told, in one go.
    pub fn speech(&self) -> String {
        let mut s = format!(
            "{}. {} pixels tall. {}.",
            match self.progress.mode {
                Mode::Manual => "Scrolling capture, scroll the window yourself",
                Mode::Auto => "Scrolling capture, scrolling for you",
            },
            thousands(self.progress.height),
            self.hint().trim_end_matches('.'),
        );
        s.push(' ');
        s.push_str(&self.keys_said(true));
        s.push('.');
        s
    }

    /// What a screen reader is given now: everything again when the mode
    /// or the note changed, but a new height at most every
    /// [`SPEAK_EVERY`], so it isn't read out at every frame.
    pub fn spoken(&mut self, now: Instant) -> String {
        let text = self.speech();
        let about = (
            self.progress.mode,
            self.progress.note.as_ref().map(|n| n.text()),
        );
        if let Some(last) = &self.spoken {
            if last.text == text
                || (last.about == about && now.duration_since(last.at) < SPEAK_EVERY)
            {
                return last.text.clone();
            }
        }
        self.spoken = Some(Spoken {
            text: text.clone(),
            at: now,
            about,
        });
        text
    }

    /// When a height not yet spoken is due to be, if one is waiting.
    pub fn speak_due(&self) -> Option<Instant> {
        let last = self.spoken.as_ref()?;
        (last.text != self.speech()).then_some(last.at + SPEAK_EVERY)
    }

    /// The controls as a screen reader presents them.
    pub fn snapshot(&mut self, now: Instant) -> Snapshot {
        let controls = Button::ALL
            .iter()
            .map(|b| Control {
                role: Role::Button,
                label: self.label(*b).to_string(),
                checked: None,
                value: None,
                rect: Some(self.button_rect(*b)),
            })
            .collect();
        Snapshot {
            title: "Screen Mark scrolling capture".to_string(),
            controls,
            focus: None,
            status: Some(self.spoken(now)),
        }
    }

    /// Draw the controls at `scale` (physical pixels per logical pixel).
    pub fn render(&self, scale: f32) -> Pixmap {
        let s = scale.max(0.5);
        let (pw, ph) = ((W * s).round() as u32, (H * s).round() as u32);
        let mut p = Pixmap::new(pw.max(1), ph.max(1)).expect("controls size is non-zero");
        fill(
            &mut p,
            0.0,
            0.0,
            pw as f32,
            ph as f32,
            crate::theme::border(),
        );
        fill(
            &mut p,
            1.0,
            1.0,
            pw as f32 - 2.0,
            ph as f32 - 2.0,
            crate::theme::bg_1(),
        );
        let rule = (2.0 * s).round().max(2.0);
        crate::theme::draw_horizon_rule(&mut p, 1.0, 1.0, pw as f32 - 2.0, rule);

        let (mode_x, _, _, _) = self.button_rect(Button::Mode);
        let title_w = (mode_x - PAD - 8.0) * s;
        let title = crate::toast::fit_end(&self.title(), 14.0 * s, title_w);
        text(
            &mut p,
            PAD * s,
            15.0 * s,
            &title,
            14.0 * s,
            crate::theme::text_normal(),
        );
        let line_w = (W - 2.0 * PAD) * s;
        let (hint_rgb, hint) = match &self.progress.note {
            Some(_) => (crate::theme::warm(), self.hint()),
            None => (crate::theme::text_soft(), self.hint()),
        };
        let hint = crate::toast::fit_end(&hint, 12.0 * s, line_w);
        text(&mut p, PAD * s, 46.0 * s, &hint, 12.0 * s, hint_rgb);
        let keys = crate::toast::fit_end(&self.keys_line(), 11.0 * s, line_w);
        text(
            &mut p,
            PAD * s,
            64.0 * s,
            &keys,
            11.0 * s,
            crate::theme::text_muted(),
        );

        for b in Button::ALL {
            let (x, y, w, h) = self.button_rect(b);
            let (x, y, w, h) = (x * s, y * s, w * s, h * s);
            let lit = self.hover == Some(b) || self.pressed == Some(b);
            let ink = if b == Button::Finish {
                fill(&mut p, x, y, w, h, crate::theme::beacon());
                if lit {
                    outline(&mut p, x, y, w, h, crate::theme::text_normal());
                }
                crate::theme::text_on_accent()
            } else {
                let bg = if lit {
                    crate::theme::bg_4()
                } else {
                    crate::theme::bg_3()
                };
                fill(&mut p, x, y, w, h, bg);
                outline(&mut p, x, y, w, h, crate::theme::border_strong());
                crate::theme::text_normal()
            };
            let label = self.label(b);
            let size = 12.0 * s;
            let tw = crate::tools::measure_text_width(label, size);
            text(
                &mut p,
                x + (w - tw) / 2.0,
                y + (h - size) / 2.0 - s,
                label,
                size,
                ink,
            );
        }
        p
    }
}

/// The session's keys in a few words, and what to use instead of one
/// that isn't working; with `why`, why it isn't.
pub fn keys_text(finish: &KeyState, cancel: &KeyState, why: bool) -> String {
    let mut parts = Vec::new();
    for (key, does, button) in [
        (finish, "finishes", "Finish"),
        (cancel, "cancels", "Cancel"),
    ] {
        match key {
            KeyState::Ready(k) => parts.push(format!("{k} {does}")),
            KeyState::Unavailable { why: reason, .. } if why => {
                parts.push(format!("{reason}: use {button}"))
            }
            KeyState::Unavailable { key, .. } => {
                parts.push(format!("{key} isn't available: use {button}"))
            }
            KeyState::Unbound => {}
        }
    }
    if parts.is_empty() {
        "Use the buttons to finish or cancel".to_string()
    } else {
        parts.join(" \u{00b7} ")
    }
}

fn sk(rgb: (u8, u8, u8)) -> SkColor {
    crate::theme::skia(rgb, 1.0)
}

fn fill(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, rgb: (u8, u8, u8)) {
    if let Some(r) = SkRect::from_xywh(x, y, w, h) {
        let mut paint = Paint::default();
        paint.set_color(sk(rgb));
        p.fill_rect(r, &paint, Transform::identity(), None);
    }
}

fn outline(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, rgb: (u8, u8, u8)) {
    fill(p, x, y, w, 1.0, rgb);
    fill(p, x, y + h - 1.0, w, 1.0, rgb);
    fill(p, x, y, 1.0, h, rgb);
    fill(p, x + w - 1.0, y, 1.0, h, rgb);
}

fn text(p: &mut Pixmap, x: f32, y: f32, s: &str, size: f32, rgb: (u8, u8, u8)) {
    let c = Color::new(
        rgb.0 as f32 / 255.0,
        rgb.1 as f32 / 255.0,
        rgb.2 as f32 / 255.0,
        1.0,
    );
    crate::tools::render_text_annotation(p, &Point::new(x, y), s, &c, size);
}

// ───────────────────────── where they go ─────────────────────────

/// A session's layout in physical pixels, and the scale it was made for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    pub layout: Layout,
    /// The scale factor of the monitor the controls are on.
    pub scale: f64,
}

/// Lay out a session for `area` on `monitors`, `scale_of` giving each
/// monitor's scale factor. The controls are sized for the monitor they go
/// on: first for the monitor the area is mostly on, then again if they
/// land on one with another scale.
pub fn plan(area: Rect, monitors: &[Monitor], scale_of: impl Fn(&Monitor) -> f64) -> Option<Plan> {
    let at = |r: &Rect| {
        let (cx, cy) = (r.x + (r.w / 2) as i32, r.y + (r.h / 2) as i32);
        crate::display::monitor_at(monitors, cx, cy)
    };
    let lay = |scale: f64| {
        let px = |v: f32| (v as f64 * scale).round().max(1.0) as u32;
        layout(area, monitors, px(BORDER), (px(W), px(H)), px(GAP))
    };
    let mut scale = at(&area).map(|m| scale_of(&m)).unwrap_or(1.0);
    let mut result = lay(scale)?;
    if let Some(there) = at(&result.controls).map(|m| scale_of(&m)) {
        if (there - scale).abs() > f64::EPSILON {
            if let Some(again) = lay(there) {
                result = again;
                scale = there;
            }
        }
    }
    Some(Plan {
        layout: result,
        scale,
    })
}

// ───────────────────────── the windows ─────────────────────────

/// One borderless, always-on-top window that never takes focus.
struct Pane {
    window: Arc<Window>,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    /// Where it belongs, in physical pixels.
    place: Rect,
}

impl Pane {
    /// Create it hidden; `show` puts it on screen.
    fn create(event_loop: &ActiveEventLoop, title: &str, place: Rect) -> Result<Self, String> {
        let size = winit::dpi::PhysicalSize::new(place.w.max(1), place.h.max(1));
        let at = winit::dpi::PhysicalPosition::new(place.x, place.y);
        let mut attrs = WindowAttributes::default()
            .with_title(title)
            .with_inner_size(size)
            .with_position(at)
            .with_decorations(false)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_active(false)
            .with_visible(false);
        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs = attrs.with_skip_taskbar(true);
        }
        #[cfg(target_os = "linux")]
        {
            use winit::platform::x11::{WindowAttributesExtX11, WindowType};
            // Like a notification: the window manager neither decorates,
            // moves nor focuses it.
            attrs = attrs
                .with_override_redirect(true)
                .with_x11_window_type(vec![WindowType::Notification]);
        }
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .map_err(|e| format!("couldn't open a window: {e}"))?,
        );
        keep_out_of_grabs(&window);
        // winit creates the window on the primary monitor, then moves it;
        // crossing to a monitor with another DPI rescales it.
        let _ = window.request_inner_size(size);
        window.set_outer_position(at);
        let context = softbuffer::Context::new(Arc::clone(&window))
            .map_err(|e| format!("couldn't draw a window: {e}"))?;
        let surface = softbuffer::Surface::new(&context, Arc::clone(&window))
            .map_err(|e| format!("couldn't draw a window: {e}"))?;
        Ok(Self {
            window,
            surface,
            place,
        })
    }

    fn show(&self) {
        self.window.set_visible(true);
        // After showing: winit sets the extended styles again whenever it
        // changes the window's flags, showing it included.
        #[cfg(target_os = "windows")]
        no_activate(&self.window);
    }

    /// Put the size and place computed for its monitor back (Windows
    /// rescales a window that moves to a monitor with another DPI).
    fn keep_place(&self, writer: &mut winit::event::InnerSizeWriter) {
        let size = winit::dpi::PhysicalSize::new(self.place.w.max(1), self.place.h.max(1));
        let _ = writer.request_inner_size(size);
        self.window
            .set_outer_position(winit::dpi::PhysicalPosition::new(
                self.place.x,
                self.place.y,
            ));
    }

    /// Fill it with one colour.
    fn paint(&mut self, rgb: (u8, u8, u8)) {
        let pixel = ((rgb.0 as u32) << 16) | ((rgb.1 as u32) << 8) | rgb.2 as u32;
        self.present(|_, _| pixel);
    }

    /// Show `pix`, stretched to the window if their sizes differ.
    fn draw(&mut self, pix: &Pixmap) {
        let src = pix.data();
        let (sw, sh) = (pix.width() as usize, pix.height() as usize);
        let size = self.window.inner_size();
        let (w, h) = (size.width.max(1) as usize, size.height.max(1) as usize);
        self.present(|x, y| {
            let sx = (x * sw / w).min(sw - 1);
            let sy = (y * sh / h).min(sh - 1);
            let i = (sy * sw + sx) * 4;
            ((src[i] as u32) << 16) | ((src[i + 1] as u32) << 8) | src[i + 2] as u32
        });
    }

    fn present(&mut self, pixel: impl Fn(usize, usize) -> u32) {
        let size = self.window.inner_size();
        let (Some(w), Some(h)) = (
            NonZeroU32::new(size.width.max(1)),
            NonZeroU32::new(size.height.max(1)),
        ) else {
            return;
        };
        if self.surface.resize(w, h).is_err() {
            return;
        }
        if let Ok(mut buf) = self.surface.buffer_mut() {
            let w = w.get() as usize;
            for (i, px) in buf.iter_mut().enumerate() {
                *px = pixel(i % w, i / w);
            }
            let _ = buf.present();
        }
    }
}

/// A scrolling capture under way (`AppState::Scrolling`): the worker
/// grabbing and stitching, and the windows that show it.
pub struct Running {
    pub worker: crate::scroll_session::Worker,
    pub windows: FrameWindows,
    /// The last popup that came up while it ran, shown when it ends.
    pub held: Option<(crate::toast::Spec, Option<Monitor>)>,
}

/// A session's windows on screen.
pub struct FrameWindows {
    /// Dropped before the controls' window, as it must be: fields drop in
    /// the order they are declared.
    bridge: Bridge,
    edges: Vec<Pane>,
    controls: Pane,
    pub view: ControlsView,
    scale: f64,
}

impl FrameWindows {
    /// Open the frame and the controls where `plan` puts them. `wake` is
    /// called when a screen reader presses a button.
    pub fn open(
        event_loop: &ActiveEventLoop,
        plan: &Plan,
        view: ControlsView,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Self, String> {
        let mut edges = Vec::with_capacity(4);
        for side in plan.layout.frame {
            edges.push(Pane::create(
                event_loop,
                "Screen Mark scrolling capture frame",
                side,
            )?);
        }
        let controls = Pane::create(
            event_loop,
            "Screen Mark scrolling capture",
            plan.layout.controls,
        )?;
        // Before it is first shown.
        let bridge = Bridge::new(event_loop, &controls.window, wake);
        let mut this = Self {
            edges,
            controls,
            bridge,
            view,
            scale: plan.scale,
        };
        for e in &mut this.edges {
            e.paint(crate::theme::accent());
        }
        this.refresh(Instant::now());
        for e in &this.edges {
            e.show();
        }
        this.controls.show();
        Ok(this)
    }

    /// Whether `id` is one of these windows.
    pub fn owns(&self, id: WindowId) -> bool {
        self.controls.window.id() == id || self.edges.iter().any(|e| e.window.id() == id)
    }

    /// Draw the controls again and tell a screen reader what changed.
    pub fn refresh(&mut self, now: Instant) {
        let pix = self.view.render(self.scale as f32);
        self.controls.draw(&pix);
        let snapshot = self.view.snapshot(now);
        self.bridge.update(snapshot, self.scale);
    }

    /// One of these windows' events; the button it pressed, if any. A
    /// button acts when the mouse is released over the one it went down on.
    pub fn window_event(&mut self, id: WindowId, event: WindowEvent) -> Option<Button> {
        if let Some(edge) = self.edges.iter_mut().find(|e| e.window.id() == id) {
            match event {
                WindowEvent::RedrawRequested | WindowEvent::Resized(_) => {
                    edge.paint(crate::theme::accent())
                }
                WindowEvent::ScaleFactorChanged {
                    mut inner_size_writer,
                    ..
                } => edge.keep_place(&mut inner_size_writer),
                _ => {}
            }
            return None;
        }
        let scale = self.scale as f32;
        match event {
            WindowEvent::RedrawRequested | WindowEvent::Resized(_) => {
                self.refresh(Instant::now());
                None
            }
            WindowEvent::ScaleFactorChanged {
                mut inner_size_writer,
                ..
            } => {
                self.controls.keep_place(&mut inner_size_writer);
                None
            }
            WindowEvent::CursorMoved { position, .. } => {
                let hover = self
                    .view
                    .button_at(position.x as f32 / scale, position.y as f32 / scale);
                if hover != self.view.hover {
                    self.view.hover = hover;
                    let icon = if hover.is_some() {
                        winit::window::CursorIcon::Pointer
                    } else {
                        winit::window::CursorIcon::Default
                    };
                    self.controls.window.set_cursor(icon);
                    self.refresh(Instant::now());
                }
                None
            }
            WindowEvent::CursorLeft { .. } => {
                if self.view.hover.take().is_some() || self.view.pressed.take().is_some() {
                    self.refresh(Instant::now());
                }
                None
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                let pressed = match state {
                    ElementState::Pressed => {
                        self.view.pressed = self.view.hover;
                        None
                    }
                    ElementState::Released => self
                        .view
                        .pressed
                        .take()
                        .filter(|b| self.view.hover == Some(*b)),
                };
                self.refresh(Instant::now());
                pressed
            }
            _ => None,
        }
    }

    /// The buttons a screen reader pressed since the last call.
    pub fn requests(&mut self) -> Vec<Button> {
        self.bridge
            .requests()
            .into_iter()
            .filter_map(|r| match r {
                Request::Press(i) => Button::ALL.get(i).copied(),
                Request::Focus(_) => None,
            })
            .collect()
    }
}

/// Keep the window out of screen grabs, this app's own included: Windows
/// leaves it out of every capture and shows what is under it instead.
/// Before Windows 10 2004 the call fails and the window stays in grabs.
/// Elsewhere it does nothing.
#[cfg(target_os = "windows")]
pub fn keep_out_of_grabs(window: &Window) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
    };
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(h) = window.window_handle() {
        if let RawWindowHandle::Win32(w) = h.as_raw() {
            let hwnd = HWND(w.hwnd.get() as *mut core::ffi::c_void);
            // SAFETY: `window` is alive, so its handle is too.
            if let Err(e) = unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) } {
                tracing::debug!("Scrolling capture window stays in screen grabs: {e}");
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn keep_out_of_grabs(_window: &Window) {}

#[cfg(target_os = "windows")]
fn no_activate(window: &Window) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(h) = window.window_handle() {
        if let RawWindowHandle::Win32(w) = h.as_raw() {
            let hwnd = HWND(w.hwnd.get() as *mut core::ffi::c_void);
            // SAFETY: `window` is alive, so its handle is too, and only numbers are passed.
            unsafe {
                let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                SetWindowLongPtrW(
                    hwnd,
                    GWL_EXSTYLE,
                    ex | WS_EX_NOACTIVATE.0 as isize | WS_EX_TOOLWINDOW.0 as isize,
                );
            }
        }
    }
}
