//! A window's own picture through Windows.Graphics.Capture, for window
//! capture of a window that another one covers (see `covered_window`,
//! which makes the decisions).
//!
//! Each picture is fetched on a thread of its own: a WinRT apartment, a
//! Direct3D 11 device (WARP, the software one: 2 to 5 ms to make, where a
//! hardware device takes 150 ms to over a second), a free-threaded frame
//! pool and one frame, copied out through a staging texture. The pointer
//! is left out of the picture, and the yellow capture border is turned off
//! where Windows allows it (build 20348 and later, unpackaged, without
//! asking the user); Windows 10 always draws it.

use std::ffi::c_void;
use std::sync::{mpsc, OnceLock};
use std::time::{Duration, Instant};

use windows::core::{factory, Interface, HSTRING};
use windows::Foundation::Metadata::ApiInformation;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice};
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowDisplayAffinity, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow,
};

use crate::covered_window::{self, Refusal, WindowFrame, WindowState};
use crate::window_detect::{DetectedWindow, WinRect};

/// How long to wait for the window's first frame. One comes in 13 to
/// 110 ms; a window excluded from capture never sends one.
const FIRST_FRAME: Duration = Duration::from_millis(500);

const SESSION: &str = "Windows.Graphics.Capture.GraphicsCaptureSession";

/// Whether this system can take a window's own picture (see
/// `covered_window::can_capture_windows`). Asked once, on a thread of its
/// own so the caller's COM apartment doesn't matter.
pub fn available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let asked = std::thread::spawn(|| {
            let _apartment = Apartment::enter();
            let supported = GraphicsCaptureSession::IsSupported().unwrap_or(false);
            covered_window::can_capture_windows(
                supported,
                property_present("IsCursorCaptureEnabled"),
            )
        })
        .join()
        .unwrap_or(false);
        tracing::info!("Window pictures (Windows.Graphics.Capture): {asked}");
        asked
    })
}

/// Fetch `window`'s own picture, cut to its frame as the picker saw it.
/// Blocks for up to about half a second; call it off the event loop.
pub fn fetch(window: DetectedWindow) -> Result<WindowFrame, Refusal> {
    let _apartment = Apartment::enter();
    let started = Instant::now();
    let result = capture(window);
    match &result {
        Ok(frame) => tracing::info!(
            "Took the window's own picture, {} x {}, in {} ms",
            frame.width,
            frame.height,
            started.elapsed().as_millis()
        ),
        Err(why) => tracing::info!("Window picture not used: {why:?}"),
    }
    result
}

/// The calling thread's WinRT apartment (multithreaded), left again when
/// dropped. Every WinRT object made on the thread must be gone by then.
///
/// The multithreaded apartment itself is kept for the life of the process.
/// The `windows` crate keeps the activation factories it gets in a cache
/// shared by every thread; when the last thread in the apartment leaves,
/// the apartment ends and those factories with it, and the next thread to
/// use the cache crashes. Each picture is fetched on a new thread, so
/// without this the second one would.
struct Apartment(bool);

impl Apartment {
    fn enter() -> Self {
        static KEPT: OnceLock<()> = OnceLock::new();
        KEPT.get_or_init(|| {
            // SAFETY: plain call. The usage it adds is never taken back.
            if let Err(e) = unsafe { CoIncrementMTAUsage() } {
                tracing::warn!("Couldn't keep the COM apartment: {}", e.message());
            }
        });
        // SAFETY: plain call; a thread that already has an apartment of
        // another kind gets an error, and then nothing is undone on drop.
        Apartment(unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: pairs the successful RoInitialize on this thread.
            unsafe { RoUninitialize() };
        }
    }
}

fn property_present(name: &str) -> bool {
    ApiInformation::IsPropertyPresent(&HSTRING::from(SESSION), &HSTRING::from(name))
        .unwrap_or(false)
}

fn failed(e: windows::core::Error) -> Refusal {
    Refusal::Failed(format!("{:#010x} {}", e.code().0, e.message()))
}

fn hwnd(handle: isize) -> HWND {
    HWND(handle as *mut c_void)
}

/// What is known about the window now (see `covered_window::refusal_before`).
fn window_state(window: &DetectedWindow) -> WindowState {
    let h = hwnd(window.handle);
    // SAFETY: these only read; any handle value is allowed, a stale one
    // just fails.
    unsafe {
        let exists = IsWindow(Some(h)).as_bool();
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let mut affinity = 0u32;
        let affinity = GetWindowDisplayAffinity(h, &mut affinity)
            .ok()
            .map(|_| affinity);
        WindowState {
            exists,
            same_owner: pid == window.pid,
            minimized: IsIconic(h).as_bool(),
            affinity,
        }
    }
}

/// The window's frame and window rectangle now, as (x, y, width, height).
fn rects_now(handle: isize) -> (WinRect, WinRect) {
    let h = hwnd(handle);
    let mut outer = RECT::default();
    let mut bounds = RECT::default();
    // SAFETY: both write into the RECTs given, of the size given.
    unsafe {
        let _ = GetWindowRect(h, &mut outer);
        if DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut bounds as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_err()
        {
            bounds = outer;
        }
    }
    let r = |r: RECT| (r.left, r.top, r.right - r.left, r.bottom - r.top);
    (r(bounds), r(outer))
}

struct D3d {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    winrt: IDirect3DDevice,
}

fn make_d3d(driver: D3D_DRIVER_TYPE) -> windows::core::Result<D3d> {
    let mut device = None;
    let mut context = None;
    // SAFETY: the out pointers are live locals of the types asked for.
    unsafe {
        D3D11CreateDevice(
            None::<&IDXGIAdapter>,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    let (Some(device), Some(context)) = (device, context) else {
        return Err(windows::core::Error::from_hresult(
            windows::Win32::Foundation::E_POINTER,
        ));
    };
    let dxgi: IDXGIDevice = device.cast()?;
    // SAFETY: a live DXGI device from the device just made.
    let winrt: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
    Ok(D3d {
        device,
        context,
        winrt,
    })
}

fn capture(window: DetectedWindow) -> Result<WindowFrame, Refusal> {
    if let Some(why) = covered_window::refusal_before(&window_state(&window)) {
        return Err(why);
    }
    let d3d = make_d3d(D3D_DRIVER_TYPE_WARP)
        .or_else(|_| make_d3d(D3D_DRIVER_TYPE_HARDWARE))
        .map_err(failed)?;
    let item: GraphicsCaptureItem = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        // SAFETY: a window handle; a stale one is refused with an error.
        .and_then(|interop| unsafe { interop.CreateForWindow(hwnd(window.handle)) })
        .map_err(failed)?;
    let size = item.Size().map_err(failed)?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &d3d.winrt,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        1,
        size,
    )
    .map_err(failed)?;
    let result = take_one(&d3d, &item, &pool, &window);
    let _ = pool.Close();
    result
}

/// Run a capture session on `item` until its first frame, and read that.
fn take_one(
    d3d: &D3d,
    item: &GraphicsCaptureItem,
    pool: &Direct3D11CaptureFramePool,
    window: &DetectedWindow,
) -> Result<WindowFrame, Refusal> {
    let (arrived_tx, arrived) = mpsc::channel::<()>();
    pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
        let _ = arrived_tx.send(());
        Ok(())
    }))
    .map_err(failed)?;
    let session = pool.CreateCaptureSession(item).map_err(failed)?;
    session.SetIsCursorCaptureEnabled(false).map_err(failed)?;
    if property_present("IsBorderRequired") {
        if let Err(e) = session.SetIsBorderRequired(false) {
            tracing::debug!("The capture border stays on: {}", e.message());
        }
    }
    let result = session.StartCapture().map_err(failed).and_then(|()| {
        arrived
            .recv_timeout(FIRST_FRAME)
            .map_err(|_| Refusal::NoFrame)?;
        let frame = pool.TryGetNextFrame().map_err(failed)?;
        read_frame(d3d, &frame, window)
    });
    let _ = session.Close();
    result
}

/// Copy the part of `frame` that is the window's frame out of the GPU, as
/// premultiplied RGBA.
fn read_frame(
    d3d: &D3d,
    frame: &Direct3D11CaptureFrame,
    window: &DetectedWindow,
) -> Result<WindowFrame, Refusal> {
    let access: IDirect3DDxgiInterfaceAccess =
        frame.Surface().and_then(|s| s.cast()).map_err(failed)?;
    // SAFETY: the surface of a frame from a pool of D3D11 textures.
    let texture: ID3D11Texture2D = unsafe { access.GetInterface() }.map_err(failed)?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: writes the texture's description into `desc`.
    unsafe { texture.GetDesc(&mut desc) };
    // The texture is the pool's size; the window's picture may be smaller.
    let content = frame.ContentSize().map_err(failed)?;
    let shown = (
        (content.Width.max(0) as u32).min(desc.Width),
        (content.Height.max(0) as u32).min(desc.Height),
    );
    let (bounds, outer) = rects_now(window.handle);
    let (cx, cy) = covered_window::crop_offset(shown, window.rect, bounds, outer)?;
    let (w, h) = (window.rect.2 as u32, window.rect.3 as u32);

    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    desc.MiscFlags = 0;
    let mut staging: Option<ID3D11Texture2D> = None;
    // SAFETY: a description copied from a live texture, made readable.
    unsafe { d3d.device.CreateTexture2D(&desc, None, Some(&mut staging)) }.map_err(failed)?;
    let staging = staging.ok_or(Refusal::Failed("no staging texture".into()))?;
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: both textures are live and alike; the map is undone below.
    unsafe {
        d3d.context.CopyResource(&staging, &texture);
        d3d.context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .map_err(failed)?;
    }
    let mut pixels = Vec::with_capacity(w as usize * h as usize * 4);
    for row in 0..h as usize {
        // SAFETY: `crop_offset` keeps (cx, cy) + (w, h) inside `shown`,
        // which is inside the texture; each row is RowPitch bytes apart.
        let src = unsafe {
            std::slice::from_raw_parts(
                (mapped.pData as *const u8)
                    .add((cy as usize + row) * mapped.RowPitch as usize + cx as usize * 4),
                w as usize * 4,
            )
        };
        for bgra in src.as_chunks::<4>().0 {
            pixels.extend_from_slice(&[bgra[2], bgra[1], bgra[0], bgra[3]]);
        }
    }
    // SAFETY: pairs the Map above.
    unsafe { d3d.context.Unmap(&staging, 0) };
    Ok(WindowFrame {
        width: w,
        height: h,
        pixels,
    })
}
