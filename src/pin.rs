//! Pinned always-on-top capture windows.
//!
//! A pin shows a captured selection in a borderless floating window framed by
//! a themed border. Drag to move, middle-click to copy, right-click to
//! reveal the backing temp file, Escape or close to dismiss.
//!
//! A capture that fits the screen is pinned 1:1 where it was captured. A
//! bigger one, a long page marked up in the editor, opens fit to the
//! screen (`PinView`): as wide as the screen allows and no taller than it.
//! The wheel and the arrow, Page and Home/End keys scroll it; Ctrl+wheel
//! and Ctrl+Plus/Minus zoom out to the whole capture and back to 1:1.
//!
//! The border and shadow are only how the pin looks on screen. What a
//! middle-click copies, and the temp file a right-click reveals, is the
//! capture itself, at full size.

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::Arc;

use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, Window, WindowAttributes, WindowId, WindowLevel};

use crate::display::{Monitor, Rect};

/// Border thickness for pinned windows (themed frame)
const PIN_BORDER: u32 = 3;
/// Shadow offset for pinned windows
const PIN_SHADOW: u32 = 2;
/// The border and shadow together, across or down.
const PIN_FRAME: u32 = PIN_BORDER * 2 + PIN_SHADOW;
/// Room left between a pin that had to be fit and the work area's edges.
const MARGIN: u32 = 16;
/// How far a wheel notch or an arrow key scrolls, in window pixels.
const STEP: f32 = 40.0;
/// How much a wheel notch or Ctrl+Plus zooms.
const ZOOM_STEP: f32 = 1.25;

/// What the app should do after a pin handled an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinEvent {
    Nothing,
    /// Escape or the window's close button.
    Close,
    /// Middle-click: copy `PinnedWindow::image` and report it like any
    /// other copy, so the `notifications` setting applies.
    Copy,
}

/// The pin's border and shadow, `total_w` x `total_h`, with nothing inside
/// the border yet.
fn draw_frame(total_w: u32, total_h: u32, accent: (u8, u8, u8)) -> Vec<u8> {
    let mut out = vec![0u8; total_w as usize * total_h as usize * 4];
    let stride = total_w as usize * 4;
    // Shadow (dark in both themes, offset bottom-right), then the border.
    for y in PIN_SHADOW..total_h {
        for x in PIN_SHADOW..total_w {
            out[y as usize * stride + x as usize * 4 + 3] = 100;
        }
    }
    let (r, g, b) = accent;
    for y in 0..total_h - PIN_SHADOW {
        for x in 0..total_w - PIN_SHADOW {
            let i = y as usize * stride + x as usize * 4;
            out[i..i + 4].copy_from_slice(&[r, g, b, 255]);
        }
    }
    out
}

/// `image` (RGBA8, `w` x `h`) with the pin's border and shadow drawn around
/// it. Returns the framed pixels and their size.
pub fn frame(image: &[u8], w: u32, h: u32, accent: (u8, u8, u8)) -> (Vec<u8>, u32, u32) {
    let total_w = w + PIN_FRAME;
    let total_h = h + PIN_FRAME;
    let mut out = draw_frame(total_w, total_h, accent);
    let stride = total_w as usize * 4;
    // The capture inside the border.
    let row = w as usize * 4;
    for y in 0..h as usize {
        let src = y * row;
        let dst = (y + PIN_BORDER as usize) * stride + PIN_BORDER as usize * 4;
        if let Some(line) = image.get(src..src + row) {
            out[dst..dst + row].copy_from_slice(line);
        }
    }
    (out, total_w, total_h)
}

/// How a pin shows its capture: the window's size and the part of the
/// capture in it. No window, so tests can drive it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PinView {
    pub image_w: u32,
    pub image_h: u32,
    /// The capture's part of the window, inside the border, in pixels.
    pub view_w: u32,
    pub view_h: u32,
    /// Window pixels per capture pixel: 1.0 at most.
    pub zoom: f32,
    /// The capture pixel at the view's top left; negative when the capture
    /// is smaller than the view and centred in it.
    left: f32,
    top: f32,
}

impl PinView {
    /// How a `image_w` x `image_h` capture opens on `monitor`. One that
    /// fits the monitor is shown 1:1 in a window its size, as before. A
    /// bigger one is fit to the work area's width (never scaled up) in a
    /// window no taller than the work area, and scrolls.
    pub fn open(image_w: u32, image_h: u32, monitor: &Monitor) -> Self {
        let (image_w, image_h) = (image_w.max(1), image_h.max(1));
        if image_w <= monitor.area.w && image_h <= monitor.area.h {
            return Self {
                image_w,
                image_h,
                view_w: image_w,
                view_h: image_h,
                zoom: 1.0,
                left: 0.0,
                top: 0.0,
            };
        }
        let room = |side: u32| side.saturating_sub(PIN_FRAME + 2 * MARGIN).max(1);
        let (room_w, room_h) = (room(monitor.work.w), room(monitor.work.h));
        let zoom = (room_w as f32 / image_w as f32).min(1.0);
        let view_w = ((image_w as f32 * zoom).round() as u32).clamp(1, room_w);
        let view_h = ((image_h as f32 * zoom).round() as u32).clamp(1, room_h);
        let mut view = Self {
            image_w,
            image_h,
            view_w,
            view_h,
            zoom,
            left: 0.0,
            top: 0.0,
        };
        view.clamp();
        view
    }

    /// Whether the pin can't sit 1:1 where it was captured: it is scaled
    /// or scrolls, and is placed on the work area instead.
    pub fn moves(&self) -> bool {
        self.zoom != 1.0 || (self.view_w, self.view_h) != (self.image_w, self.image_h)
    }

    /// The capture row at the top of the view.
    pub fn top(&self) -> f32 {
        self.top
    }

    /// The capture column at the left of the view.
    pub fn left(&self) -> f32 {
        self.left
    }

    /// The smallest zoom: the whole capture in the window.
    fn min_zoom(&self) -> f32 {
        (self.view_w as f32 / self.image_w as f32)
            .min(self.view_h as f32 / self.image_h as f32)
            .min(1.0)
    }

    /// Keep the view on the capture: a side bigger than the view stops at
    /// its edges, a smaller one is centred. At 1:1 the view stays on whole
    /// pixels, so the capture is drawn as it is.
    fn clamp(&mut self) {
        let place = |at: f32, image: u32, view: u32, zoom: f32| {
            let shown = view as f32 / zoom;
            // Half a pixel of slack: a view fit to a side shows all of it.
            if image as f32 <= shown + 0.5 {
                -(shown - image as f32) / 2.0
            } else {
                at.clamp(0.0, image as f32 - shown)
            }
        };
        self.left = place(self.left, self.image_w, self.view_w, self.zoom);
        self.top = place(self.top, self.image_h, self.view_h, self.zoom);
        if self.zoom == 1.0 {
            self.left = self.left.round();
            self.top = self.top.round();
        }
    }

    /// Scroll by (`dx`, `dy`) window pixels. True if the view moved.
    pub fn scroll(&mut self, dx: f32, dy: f32) -> bool {
        let before = (self.left, self.top);
        self.left += dx / self.zoom;
        self.top += dy / self.zoom;
        self.clamp();
        before != (self.left, self.top)
    }

    /// Scroll to the top (`end` false) or the bottom.
    pub fn scroll_to_end(&mut self, end: bool) -> bool {
        let dy = if end { f32::MAX / 4.0 } else { -f32::MAX / 4.0 };
        self.scroll(0.0, dy)
    }

    /// Zoom by `factor`, between the whole capture and 1:1, keeping the
    /// capture pixel under `anchor` (window pixels in the view) where it
    /// is. True if the zoom changed.
    pub fn zoom_by(&mut self, factor: f32, anchor: (f32, f32)) -> bool {
        let min = self.min_zoom();
        let mut zoom = (self.zoom * factor).clamp(min, 1.0);
        if (zoom - 1.0).abs() < 1e-3 {
            zoom = 1.0;
        }
        if zoom == self.zoom {
            return false;
        }
        let (ax, ay) = anchor;
        let under = (self.left + ax / self.zoom, self.top + ay / self.zoom);
        self.zoom = zoom;
        self.left = under.0 - ax / zoom;
        self.top = under.1 - ay / zoom;
        self.clamp();
        true
    }

    /// The window's pixels: the part of `image` (RGBA8, the full capture)
    /// in view, inside the border and shadow. Scaled-down parts average
    /// each block of the capture, so text stays readable.
    pub fn render(&self, image: &[u8], accent: (u8, u8, u8)) -> (Vec<u8>, u32, u32) {
        let total_w = self.view_w + PIN_FRAME;
        let total_h = self.view_h + PIN_FRAME;
        let mut out = draw_frame(total_w, total_h, accent);
        let stride = total_w as usize * 4;
        let (iw, ih) = (self.image_w as usize, self.image_h as usize);
        if image.len() < iw * ih * 4 {
            return (out, total_w, total_h);
        }
        // The capture pixels each window column and row covers; `None`
        // past the capture's edges, where the background shows.
        let spans = |start: f32, view: u32, image: usize| -> Vec<Option<(usize, usize)>> {
            (0..view)
                .map(|v| {
                    let a = start + v as f32 / self.zoom;
                    let b = start + (v + 1) as f32 / self.zoom;
                    if b <= 0.0 || a >= image as f32 {
                        return None;
                    }
                    let a = (a.max(0.0).floor() as usize).min(image - 1);
                    let b = (b.ceil() as usize).clamp(a + 1, image);
                    Some((a, b))
                })
                .collect()
        };
        let columns = spans(self.left, self.view_w, iw);
        let rows = spans(self.top, self.view_h, ih);
        let (r, g, b) = crate::theme::bg_2();
        for (vy, row) in rows.iter().enumerate() {
            let dst_row = (vy + PIN_BORDER as usize) * stride + PIN_BORDER as usize * 4;
            for (vx, column) in columns.iter().enumerate() {
                let d = dst_row + vx * 4;
                let (Some((y0, y1)), Some((x0, x1))) = (row, column) else {
                    out[d..d + 4].copy_from_slice(&[r, g, b, 255]);
                    continue;
                };
                // At most a 4 x 4 grid of samples a block.
                let (sx, sy) = (((x1 - x0) / 4).max(1), ((y1 - y0) / 4).max(1));
                let mut acc = [0u32; 4];
                let mut n = 0u32;
                for y in (*y0..*y1).step_by(sy) {
                    for x in (*x0..*x1).step_by(sx) {
                        let i = (y * iw + x) * 4;
                        for c in 0..4 {
                            acc[c] += image[i + c] as u32;
                        }
                        n += 1;
                    }
                }
                for c in 0..4 {
                    out[d + c] = (acc[c] / n.max(1)) as u8;
                }
            }
        }
        (out, total_w, total_h)
    }
}

pub struct PinnedWindow {
    window: Arc<Window>,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    /// What the window shows: the capture in view inside its border and
    /// shadow.
    pixels: Vec<u8>,
    width: u32,
    height: u32,
    /// The capture itself (RGBA8), as copied and as written to `temp_path`.
    image: Arc<Vec<u8>>,
    view: PinView,
    mods: ModifiersState,
    /// The pointer, in window pixels.
    cursor: (f64, f64),
    dragging: bool,
    drag_start: Option<winit::dpi::PhysicalPosition<f64>>,
    temp_path: PathBuf,
    /// Writes `temp_path` off the UI thread: a long capture takes a while
    /// to encode.
    writer: Option<std::thread::JoinHandle<()>>,
}

impl Drop for PinnedWindow {
    fn drop(&mut self) {
        // Clean the drag-and-drop temp file up on close AND on app exit,
        // once it is written.
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        let _ = std::fs::remove_file(&self.temp_path);
    }
}

impl PinnedWindow {
    /// Create a pin for `pixels` (RGBA, `img_w` x `img_h`), positioned so the
    /// image content sits at screen position (`screen_x`, `screen_y`). A
    /// capture bigger than that monitor opens fit to it (`PinView::open`),
    /// kept on its work area.
    pub fn create(
        event_loop: &ActiveEventLoop,
        pixels: &[u8],
        img_w: u32,
        img_h: u32,
        screen_x: i32,
        screen_y: i32,
    ) -> Option<Self> {
        let expected = img_w as usize * img_h as usize * 4;
        if img_w == 0 || img_h == 0 || pixels.len() < expected {
            tracing::error!("Nothing to pin ({img_w}x{img_h}, {} bytes)", pixels.len());
            return None;
        }
        let image = Arc::new(pixels[..expected].to_vec());
        let monitor = crate::display::monitor_at(&crate::display::monitors(), screen_x, screen_y)
            .unwrap_or(Monitor {
                area: Rect::new(screen_x, screen_y, img_w, img_h),
                work: Rect::new(screen_x, screen_y, img_w, img_h),
            });
        let view = PinView::open(img_w, img_h, &monitor);
        let (framed, total_w, total_h) = view.render(&image, crate::theme::accent());

        let (mut pin_x, mut pin_y) = (screen_x - PIN_BORDER as i32, screen_y - PIN_BORDER as i32);
        if view.moves() {
            let work = monitor.work;
            let keep = |at: i32, start: i32, room: u32, size: u32| {
                let last = start as i64 + room as i64 - size as i64;
                (at as i64).clamp(start as i64, last.max(start as i64)) as i32
            };
            pin_x = keep(
                pin_x,
                work.x + MARGIN as i32,
                work.w - 2 * MARGIN.min(work.w / 2),
                total_w,
            );
            pin_y = keep(
                pin_y,
                work.y + MARGIN as i32,
                work.h - 2 * MARGIN.min(work.h / 2),
                total_h,
            );
        }

        let attrs = WindowAttributes::default()
            .with_title("Screen Mark Pin")
            .with_inner_size(winit::dpi::PhysicalSize::new(total_w, total_h))
            .with_position(winit::dpi::PhysicalPosition::new(pin_x, pin_y))
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_decorations(false);

        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                tracing::error!("Failed to create pin window: {e}");
                return None;
            }
        };

        let context = match softbuffer::Context::new(Arc::clone(&window)) {
            Ok(c) => c,
            Err(e) => {
                tracing::error!("Failed to create pin softbuffer context: {e}");
                return None;
            }
        };

        let surface = match softbuffer::Surface::new(&context, Arc::clone(&window)) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!("Failed to create pin softbuffer surface: {e}");
                return None;
            }
        };

        // Save the capture to a temp file for drag-and-drop / reveal
        // support, on a worker thread.
        let temp_path = {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            std::env::temp_dir().join(format!("screen-mark_pin_{ts}.png"))
        };
        let writer = {
            let image = Arc::clone(&image);
            let path = temp_path.clone();
            std::thread::Builder::new()
                .name("pin-file".into())
                .spawn(move || {
                    let saved = image::save_buffer_with_format(
                        &path,
                        &image,
                        img_w,
                        img_h,
                        image::ExtendedColorType::Rgba8,
                        image::ImageFormat::Png,
                    );
                    match saved {
                        Ok(()) => tracing::info!("Pin temp file saved to {}", path.display()),
                        Err(e) => {
                            tracing::warn!("Failed to save pin temp file: {e}");
                            let _ = std::fs::remove_file(&path);
                        }
                    }
                })
                .ok()
        };

        let mut pin = Self {
            window,
            surface,
            pixels: framed,
            width: total_w,
            height: total_h,
            image,
            view,
            mods: ModifiersState::empty(),
            cursor: (0.0, 0.0),
            dragging: false,
            drag_start: None,
            temp_path,
            writer,
        };
        pin.render();
        pin.window.set_cursor(CursorIcon::Grab);
        tracing::info!(
            "Pinned {img_w}x{img_h} capture to screen ({total_w}x{total_h} window, {:.0}%)",
            view.zoom * 100.0
        );
        Some(pin)
    }

    pub fn window_id(&self) -> WindowId {
        self.window.id()
    }

    /// The pinned capture (RGBA8) and its size, without the border and
    /// shadow the window draws around it.
    pub fn image(&self) -> (Arc<Vec<u8>>, u32, u32) {
        (
            Arc::clone(&self.image),
            self.view.image_w,
            self.view.image_h,
        )
    }

    pub fn render(&mut self) {
        let (w, h) = (self.width, self.height);
        if let (Some(nz_w), Some(nz_h)) = (NonZeroU32::new(w), NonZeroU32::new(h)) {
            if self.surface.resize(nz_w, nz_h).is_err() {
                return;
            }
            if let Ok(mut buffer) = self.surface.buffer_mut() {
                let pixel_count = (w * h) as usize;
                for (i, chunk) in self
                    .pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .take(pixel_count)
                    .enumerate()
                {
                    buffer[i] =
                        ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
                }
                let _ = buffer.present();
            }
        }
    }

    /// The view changed: draw it again.
    fn refresh(&mut self) {
        let (pixels, w, h) = self.view.render(&self.image, crate::theme::accent());
        self.pixels = pixels;
        self.width = w;
        self.height = h;
        self.window.request_redraw();
    }

    /// The pointer as a point in the view, for zooming around it.
    fn anchor(&self) -> (f32, f32) {
        let b = PIN_BORDER as f64;
        (
            (self.cursor.0 - b).clamp(0.0, self.view.view_w as f64) as f32,
            (self.cursor.1 - b).clamp(0.0, self.view.view_h as f64) as f32,
        )
    }

    /// Scroll or zoom for a key press; true if the view changed.
    fn key(&mut self, key: &Key) -> bool {
        let page = (self.view.view_h as f32 - STEP).max(STEP);
        let ctrl = self.mods.control_key();
        let centre = (self.view.view_w as f32 / 2.0, self.view.view_h as f32 / 2.0);
        match key {
            Key::Named(NamedKey::ArrowDown) => self.view.scroll(0.0, STEP),
            Key::Named(NamedKey::ArrowUp) => self.view.scroll(0.0, -STEP),
            Key::Named(NamedKey::ArrowRight) => self.view.scroll(STEP, 0.0),
            Key::Named(NamedKey::ArrowLeft) => self.view.scroll(-STEP, 0.0),
            Key::Named(NamedKey::PageDown) => self.view.scroll(0.0, page),
            Key::Named(NamedKey::PageUp) => self.view.scroll(0.0, -page),
            Key::Named(NamedKey::Home) => self.view.scroll_to_end(false),
            Key::Named(NamedKey::End) => self.view.scroll_to_end(true),
            Key::Character(c) if ctrl && (c == "+" || c == "=") => {
                self.view.zoom_by(ZOOM_STEP, centre)
            }
            Key::Character(c) if ctrl && c == "-" => self.view.zoom_by(1.0 / ZOOM_STEP, centre),
            _ => false,
        }
    }

    /// Handle an event for this pin's window.
    pub fn handle_event(&mut self, event: &WindowEvent) -> PinEvent {
        match event {
            WindowEvent::CloseRequested => return PinEvent::Close,

            WindowEvent::RedrawRequested => self.render(),

            WindowEvent::ModifiersChanged(mods) => self.mods = mods.state(),

            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if let Key::Named(NamedKey::Escape) = &event.logical_key {
                    return PinEvent::Close;
                }
                if self.key(&event.logical_key) {
                    self.refresh();
                }
            }

            WindowEvent::MouseWheel { delta, .. } => {
                // Notches up are positive; a touchpad gives pixels.
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x * STEP, y * STEP),
                    MouseScrollDelta::PixelDelta(p) => (p.x as f32, p.y as f32),
                };
                let changed = if self.mods.control_key() {
                    self.view.zoom_by(ZOOM_STEP.powf(dy / STEP), self.anchor())
                } else if self.mods.shift_key() {
                    self.view.scroll(-dy, 0.0)
                } else {
                    self.view.scroll(-dx, -dy)
                };
                if changed {
                    self.refresh();
                }
            }

            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
                ElementState::Pressed => {
                    self.dragging = true;
                    self.drag_start = None;
                    self.window.set_cursor(CursorIcon::Grabbing);
                }
                ElementState::Released => {
                    self.dragging = false;
                    self.drag_start = None;
                    self.window.set_cursor(CursorIcon::Grab);
                }
            },

            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } => {
                // Only once it is written in full.
                if self.writer.as_ref().is_none_or(|w| w.is_finished()) && self.temp_path.exists() {
                    reveal_in_file_manager(&self.temp_path);
                }
            }

            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Middle,
                ..
            } => return PinEvent::Copy,

            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x, position.y);
                if self.dragging {
                    if let Some(start) = self.drag_start {
                        let dx = position.x - start.x;
                        let dy = position.y - start.y;
                        if let Ok(current_pos) = self.window.outer_position() {
                            let new_x = current_pos.x + dx as i32;
                            let new_y = current_pos.y + dy as i32;
                            self.window
                                .set_outer_position(winit::dpi::PhysicalPosition::new(
                                    new_x, new_y,
                                ));
                        }
                        // Don't update drag_start — cursor position is window-relative,
                        // so it stays constant while the window tracks the cursor.
                    } else {
                        self.drag_start = Some(*position);
                    }
                }
            }

            _ => {}
        }
        PinEvent::Nothing
    }
}

#[cfg(target_os = "windows")]
fn reveal_in_file_manager(path: &std::path::Path) {
    let _ = std::process::Command::new("explorer")
        .arg("/select,")
        .arg(path)
        .spawn();
}

#[cfg(target_os = "linux")]
fn reveal_in_file_manager(path: &std::path::Path) {
    let _ = std::process::Command::new("xdg-open")
        .arg(path.parent().unwrap_or(path))
        .spawn();
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn reveal_in_file_manager(_path: &std::path::Path) {}
