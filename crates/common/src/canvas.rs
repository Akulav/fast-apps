//! Drawing on the graphics card: Direct2D on a Direct3D 11 swap chain, text by DirectWrite. Used by a window's thread.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HMODULE, HWND, POINT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{ClientToScreen, InvalidateRect};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, VIRTUAL_KEY, VK_DOWN, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, DestroyIcon, GetCaretBlinkTime, LR_DEFAULTCOLOR, SPI_GETCLIENTAREAANIMATION, SetTimer,
    SystemParametersInfoW,
};
use windows::core::{BOOL, Interface, PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::glow::{self, Glow, Look};
use crate::theme::{Theme, Tint};

pub type Rect = D2D_RECT_F;

/// How round things are, at 96 dpi: cards, what lies over a window, and what can be pressed or written in.
pub const CARD: f32 = 14.0;
pub const PANEL: f32 = 18.0;
pub const CONTROL: f32 = 10.0;

pub fn rect(left: f32, top: f32, right: f32, bottom: f32) -> Rect {
    Rect { left, top, right, bottom }
}

pub fn inside(r: &Rect, x: f32, y: f32) -> bool {
    (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)
}

/// Makes a box smaller on all sides.
pub fn inset(r: Rect, by: f32) -> Rect {
    rect(r.left + by, r.top + by, r.right - by, r.bottom - by)
}

pub fn moved(r: Rect, x: f32, y: f32) -> Rect {
    rect(r.left + x, r.top + y, r.right + x, r.bottom + y)
}

/// sRGB to linear light.
pub fn linear(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

pub fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    let c = |shift: u32| (rgb >> shift & 255) as f32 / 255.0;
    D2D1_COLOR_F { r: c(16), g: c(8), b: c(0), a }
}

/// The graphics device. The software renderer is for PCs without a usable graphics driver.
/// `small`: for a small window that is there all the time, such as the taskbar. The processor draws it as fast, without the
/// 30 MB and the tenth of a second that a graphics driver takes in every program.
/// `video`: it also decodes films, which happens on other threads.
pub fn device(video: bool, small: bool) -> Result<ID3D11Device> {
    let create = |kind, more| {
        let mut device = None;
        let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | more;
        let (none, version) = (HMODULE::default(), D3D11_SDK_VERSION);
        unsafe {
            D3D11CreateDevice(None, kind, none, flags, Some(&levels), version, Some(&mut device), None, None)?;
        }
        Ok::<ID3D11Device, windows::core::Error>(device.unwrap())
    };
    let none = D3D11_CREATE_DEVICE_FLAG(0);
    if small && let Ok(device) = create(D3D_DRIVER_TYPE_WARP, none) {
        return Ok(device);
    }
    if video && let Ok(device) = create(D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_VIDEO_SUPPORT) {
        let _ = unsafe { device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true) };
        return Ok(device);
    }
    let device = create(D3D_DRIVER_TYPE_HARDWARE, none).or_else(|_| create(D3D_DRIVER_TYPE_WARP, none))?;
    if video {
        let _ = unsafe { device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true) };
    }
    Ok(device)
}

/// The font with Windows' symbols: Windows 11 has a newer one, with rounder lines.
pub fn symbols() -> PCWSTR {
    static NEW: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        let windows = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        std::path::Path::new(&windows).join("Fonts\\SegoeIcons.ttf").exists()
    });
    if *NEW { w!("Segoe Fluent Icons") } else { w!("Segoe MDL2 Assets") }
}

/// Has DirectWrite find the fonts, which it then remembers for the canvas.
pub fn load_fonts() -> Result<IDWriteFactory> {
    let (style, stretch) = (DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL);
    unsafe {
        let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        for (family, weight, text) in [
            (w!("Segoe UI"), DWRITE_FONT_WEIGHT_NORMAL, "Fast"),
            (w!("Segoe UI"), DWRITE_FONT_WEIGHT_SEMI_BOLD, "Fast"),
            (symbols(), DWRITE_FONT_WEIGHT_NORMAL, "\u{E8BB}"),
        ] {
            let format = write.CreateTextFormat(family, None, weight, style, stretch, 12.0, w!("en-us"))?;
            let text: Vec<u16> = text.encode_utf16().collect();
            let mut metrics = DWRITE_TEXT_METRICS::default();
            write.CreateTextLayout(&text, &format, 1000.0, 100.0)?.GetMetrics(&mut metrics)?;
        }
        Ok(write)
    }
}

/// How a text is written.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Font {
    /// In hundredths of a pixel.
    size: u32,
    bold: bool,
    symbols: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Centre,
    Right,
}

/// A small picture on the graphics card, such as an icon.
#[derive(Clone)]
pub struct Image {
    bitmap: ID2D1Bitmap1,
    pub width: f32,
    pub height: f32,
}

/// A font in which every letter is as wide as the next, in one size.
#[derive(Clone, Copy, Default)]
pub struct Mono {
    /// How wide a letter is, and how high a line, in pixels.
    pub cell: f32,
    pub line: f32,
}

/// A line of text that is ready to be drawn.
struct Laid {
    text: Box<str>,
    layout: IDWriteTextLayout,
    metrics: DWRITE_TEXT_METRICS,
    /// The frame it was last seen in.
    seen: u32,
}

/// How many lines are kept. Beyond that those are dropped that the last frame didn't need.
const LINES: usize = 600;

/// What a kept line is, where it is not a line with an alignment.
const MEASURED: u8 = 10;
const SYMBOL: u8 = 11;
const CODE: u8 = 12;

/// The window's timer for the next blink of the caret.
pub const BLINK: usize = 0xFA58;
/// A caret that nothing happens to stops blinking after this, as Windows' own do: an idle window draws nothing.
const BLINKS: Duration = Duration::from_secs(5);

/// Can a caret be seen that has been where it is for so long, and when does that change? `half`: how long it is there
/// and how long it is gone, None if it shouldn't blink.
fn blink(since: Duration, half: Option<Duration>) -> (bool, Option<Duration>) {
    let Some(half) = half.filter(|h| !h.is_zero() && since < BLINKS) else { return (true, None) };
    let times = (since.as_nanos() / half.as_nanos()) as u32;
    (times.is_multiple_of(2), Some(half * (times + 1) - since))
}

/// Something between two states, and the frame it was last seen in.
struct Kept<T> {
    value: T,
    seen: u32,
}

/// The window's drawing surface.
/// A page that is longer than the window, in units of 96 dpi.
#[derive(Clone, Copy, Default)]
struct Long {
    page: u64,
    at: f32,
    /// Where it is drawn: it glides to `at`.
    shown: f32,
    /// How far it can go.
    most: f32,
    /// The frame it was last drawn in.
    seen: u32,
    /// The keyboard went on to something: it has to be seen.
    follow: bool,
}

pub struct Canvas {
    hwnd: HWND,
    long: Cell<Long>,
    glows: RefCell<HashMap<&'static str, Kept<Glow>>>,
    fades: RefCell<HashMap<u64, Kept<f32>>>,
    /// When the last frame began, and how long before this one that was.
    clock: Cell<Instant>,
    time: Cell<f32>,
    /// How long the screen shows a frame, in seconds.
    beat: Cell<f32>,
    /// Something is still on its way: another frame follows this one.
    moving: Cell<bool>,
    /// The highlights as they were before this frame.
    before: RefCell<HashMap<&'static str, Glow>>,
    /// One of them has to go somewhere else than it knew, and this frame is drawn again for it.
    late: Cell<bool>,
    again: Cell<bool>,
    /// Animations are turned off in Windows.
    still: Cell<bool>,
    /// Where text can be written in this frame: the mouse looks different there.
    writable: RefCell<Vec<Rect>>,
    /// The caret as it was last drawn, and since when it is like that.
    caret: Cell<Option<(u64, Instant)>>,
    /// When it blinks next.
    blink: Cell<Option<Duration>>,
    pub context: ID2D1DeviceContext,
    pub swapchain: IDXGISwapChain1,
    /// What puts a see-through window on the screen. Has to stay as long as the window.
    composed: Option<(IDCompositionDevice, IDCompositionTarget, IDCompositionVisual)>,
    write: IDWriteFactory,
    brush: ID2D1SolidColorBrush,
    /// What is behind everything, and the background and the wallpaper it is made for.
    light: RefCell<Option<(u32, u32, ID2D1Bitmap1, bool)>>,
    /// The colours behind this window belong to a place on the screen: they stay there when it is moved.
    pub placed: Cell<bool>,
    /// The processor draws this window.
    software: bool,
    /// Frosted glass as it was drawn last, and for what: what, where on the screen, and how large.
    glass: RefCell<Option<(Glass, ID2D1Bitmap1)>>,
    /// The shine on a tile.
    shine: RefCell<Option<ID2D1Bitmap1>>,
    /// The fine grain on glass.
    grain: RefCell<Option<ID2D1BitmapBrush1>>,
    /// The light on the edge of glass: brightest at the top.
    rim: RefCell<Option<ID2D1LinearGradientBrush>>,
    /// What came into the window last, and how far it has come.
    coming: Cell<(u64, f32, u32)>,
    formats: RefCell<HashMap<Font, IDWriteTextFormat>>,
    /// Something lies over all that the window shows.
    over: Cell<bool>,
    /// The font of `code` as it was used last, and its size.
    mono: RefCell<Option<(u32, IDWriteTextFormat, Mono)>>,
    inks: RefCell<HashMap<u32, ID2D1SolidColorBrush>>,
    dots: RefCell<HashMap<Font, IDWriteInlineObject>>,
    /// Lines of text drawn lately. Most of them are the same in the next frame, and laying them out takes longest.
    lines: RefCell<HashMap<u64, Laid>>,
    frame: Cell<u32>,
    pub width: f32,
    pub height: f32,
    /// 1 at 96 dpi.
    pub dpi: f32,
    pub theme: Theme,
    /// Set while the window is composed in HDR: how bright white is.
    pub white: Option<f32>,
}

/// A part of a small picture that is stretched over `area`, `w` by `h` from the corner at 0, 0: as smooth as the graphics
/// card does it, for windows that the processor draws. The last of the four colours is how solid a pixel is: always.
fn stretch(
    pixels: &[[u16; 4]],
    (wide, high): (usize, usize),
    area: Rect,
    (w, h): (usize, usize),
    grain: f32,
) -> Vec<[u8; 4]> {
    assert_eq!(pixels.len(), wide * high);
    // which four neighbours a place lies between, and how much there is of each
    let taps = |at: usize, from: f32, to: f32, size: usize| {
        let place = (at as f32 + 0.5 - from) * size as f32 / (to - from).max(1.0) - 0.5;
        let (first, f) = (place.floor(), place - place.floor());
        let parts = [
            (1.0 - f).powi(3) / 6.0,
            (3.0 * f.powi(3) - 6.0 * f * f + 4.0) / 6.0,
            (-3.0 * f.powi(3) + 3.0 * f * f + 3.0 * f + 1.0) / 6.0,
            f.powi(3) / 6.0,
        ];
        std::array::from_fn::<_, 4, _>(|i| ((first + i as f32 - 1.0).clamp(0.0, size as f32 - 1.0) as usize, parts[i]))
    };
    let across: Vec<_> = (0..w).map(|x| taps(x, area.left, area.right, wide)).collect();
    let mut large = Vec::with_capacity(w * h);
    for y in 0..h {
        let down = taps(y, area.top, area.bottom, high);
        let line: Vec<[f32; 3]> = (0..wide)
            .map(|x| [0, 1, 2].map(|c| down.iter().map(|(y, part)| pixels[y * wide + x][c] as f32 * part).sum()))
            .collect();
        large.extend(across.iter().enumerate().map(|(at, taps)| {
            let grain = 0.5 + speck(at % GRAIN, y % GRAIN) * grain;
            let [red, green, blue] = [0, 1, 2]
                .map(|c| (taps.iter().map(|(x, part)| line[*x][c] * part).sum::<f32>() / 257.0 + grain).max(0.0) as u8);
            [blue, green, red, 255]
        }));
    }
    large
}

/// Where a list is that rolls to a row.
pub struct Roll {
    /// The first row that can be seen.
    pub first: usize,
    /// How far that one is moved up, in pixels.
    pub up: f32,
    /// The same in rows, for the line at the edge.
    pub at: f32,
}

pub struct Clip<'a>(&'a Canvas);

impl Drop for Clip<'_> {
    fn drop(&mut self) {
        unsafe { self.0.context.PopAxisAlignedClip() };
    }
}

/// How long and wide the piece of grain is that lies next to itself again and again.
const GRAIN: usize = 128;

/// One point of the grain, between -1 and 1: the same each time, and without a pattern.
fn speck(x: usize, y: usize) -> f32 {
    let mut v = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32 + 1).wrapping_mul(0x85EB_CA77);
    v = (v ^ v >> 15).wrapping_mul(0x2C1B_3C6D);
    v = (v ^ v >> 12).wrapping_mul(0x297A_2D39);
    (v >> 15) as f32 / 65_536.0 - 1.0
}

/// How long the screen shows one frame, in seconds.
fn beat() -> f32 {
    let mut info = DWM_TIMING_INFO { cbSize: size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
    let rate = match unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut info) } {
        Ok(()) => info.rateRefresh.uiNumerator as f32 / info.rateRefresh.uiDenominator.max(1) as f32,
        Err(_) => 60.0,
    };
    1.0 / rate.clamp(24.0, 1000.0)
}

/// Frames are shown evenly, but this program is not woken evenly: what moves goes on by whole frames, or it would tremble.
fn in_step(passed: f32, beat: f32) -> f32 {
    if passed < beat * 0.5 { passed } else { (passed / beat).round().max(1.0) * beat }
}

/// The background and the wallpaper the glass is made of, and its box on the screen.
type Glass = (u32, u32, [i32; 6]);

pub fn bitmap_properties(
    format: DXGI_FORMAT,
    alpha: D2D1_ALPHA_MODE,
    options: D2D1_BITMAP_OPTIONS,
) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format, alphaMode: alpha },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: options,
        ..Default::default()
    }
}

impl Canvas {
    pub fn new(device: &ID3D11Device, hwnd: HWND, width: u32, height: u32, dpi: f32, theme: Theme) -> Result<Self> {
        Self::make(device, hwnd, (width, height), dpi, theme, false)
    }

    /// For a window made with WS_EX_NOREDIRECTIONBITMAP: where nothing is drawn, one sees what is behind it.
    pub fn see_through(device: &ID3D11Device, hwnd: HWND, size: (u32, u32), dpi: f32, theme: Theme) -> Result<Self> {
        Self::make(device, hwnd, size, dpi, theme, true)
    }

    fn make(
        device: &ID3D11Device,
        hwnd: HWND,
        (width, height): (u32, u32),
        dpi: f32,
        theme: Theme,
        see_through: bool,
    ) -> Result<Self> {
        unsafe {
            let dxgi: IDXGIDevice1 = device.cast()?;
            dxgi.SetMaximumFrameLatency(1)?; // the newest mouse position, not one from three frames ago
            let adapter = dxgi.GetAdapter()?;
            // Microsoft's own adapter is the software renderer
            let software = adapter.GetDesc().is_ok_and(|d| (d.VendorId, d.DeviceId) == (0x1414, 0x8c));
            let factory: IDXGIFactory2 = adapter.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width.max(1),
                Height: height.max(1),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: if see_through { DXGI_SCALING_STRETCH } else { DXGI_SCALING_NONE },
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: if see_through { DXGI_ALPHA_MODE_PREMULTIPLIED } else { DXGI_ALPHA_MODE_IGNORE },
                ..Default::default()
            };
            let (swapchain, composed) = if see_through {
                let swapchain = factory.CreateSwapChainForComposition(device, &desc, None)?;
                let composer: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
                let target = composer.CreateTargetForHwnd(hwnd, true)?;
                let visual = composer.CreateVisual()?;
                visual.SetContent(&swapchain)?;
                target.SetRoot(&visual)?;
                composer.Commit()?;
                (swapchain, Some((composer, target, visual)))
            } else {
                let swapchain = factory.CreateSwapChainForHwnd(device, hwnd, &desc, None, None)?;
                factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
                (swapchain, None)
            };

            let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let context = d2d.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            context.SetUnitMode(D2D1_UNIT_MODE_PIXELS);
            // straight edges on whole pixels: no seam between the tiles of a huge picture
            context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = context.CreateSolidColorBrush(&color(theme.text, 1.0), None)?;
            let write = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut canvas = Canvas {
                hwnd,
                long: Default::default(),
                glows: Default::default(),
                fades: Default::default(),
                clock: Cell::new(Instant::now()),
                time: Default::default(),
                beat: Cell::new(1.0 / 60.0),
                moving: Default::default(),
                before: Default::default(),
                late: Default::default(),
                again: Default::default(),
                still: Default::default(),
                writable: Default::default(),
                caret: Default::default(),
                blink: Default::default(),
                context,
                swapchain,
                composed,
                write,
                brush,
                light: Default::default(),
                placed: Default::default(),
                software,
                glass: Default::default(),
                shine: Default::default(),
                grain: Default::default(),
                rim: Default::default(),
                coming: Default::default(),
                formats: Default::default(),
                over: Default::default(),
                mono: Default::default(),
                inks: Default::default(),
                dots: Default::default(),
                lines: Default::default(),
                frame: Default::default(),
                width: width as f32,
                height: height as f32,
                dpi,
                theme,
                white: None,
            };
            canvas.attach()?;
            Ok(canvas)
        }
    }

    /// Points Direct2D at the window's back buffer.
    fn attach(&mut self) -> Result<()> {
        let alpha = if self.composed.is_some() { D2D1_ALPHA_MODE_PREMULTIPLIED } else { D2D1_ALPHA_MODE_IGNORE };
        let props =
            bitmap_properties(self.format(), alpha, D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW);
        unsafe {
            let surface: IDXGISurface = self.swapchain.GetBuffer(0)?;
            let target = self.context.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.context.SetTarget(&target);
        }
        Ok(())
    }

    fn format(&self) -> DXGI_FORMAT {
        if self.white.is_some() { DXGI_FORMAT_R16G16B16A16_FLOAT } else { DXGI_FORMAT_B8G8R8A8_UNORM }
    }

    /// Switches the window to HDR and back; `white` is how bright white is. Normal content keeps the smaller, faster
    /// format.
    pub fn compose_hdr(&mut self, white: Option<f32>) -> Result<()> {
        if self.white == white {
            return Ok(());
        }
        let other_format = self.white.is_some() != white.is_some();
        self.white = white;
        if other_format {
            let space = if white.is_some() {
                DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709
            } else {
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
            };
            unsafe {
                self.context.SetTarget(None);
                let (w, h) = (self.width as u32, self.height as u32);
                self.swapchain.ResizeBuffers(0, w, h, self.format(), DXGI_SWAP_CHAIN_FLAG(0))?;
                self.swapchain.cast::<IDXGISwapChain3>()?.SetColorSpace1(space)?;
            }
            self.attach()?;
        }
        Ok(())
    }

    /// A theme colour as the window needs it now.
    fn color(&self, rgb: u32, a: f32) -> D2D1_COLOR_F {
        let c = color(rgb, a);
        match self.white {
            Some(white) => D2D1_COLOR_F { r: linear(c.r) * white, g: linear(c.g) * white, b: linear(c.b) * white, a },
            None => c,
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        let (width, height) = (width.max(1), height.max(1));
        if (width as f32, height as f32) == (self.width, self.height) {
            return Ok(());
        }
        (self.width, self.height) = (width as f32, height as f32);
        unsafe {
            self.context.SetTarget(None);
            self.swapchain.ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        self.attach()
    }

    pub fn begin(&self, background: u32) {
        self.frame.set(self.frame.get().wrapping_add(1));
        // after a rest the first step is as long as a frame: what is lit answers at once
        let passed = self.clock.replace(Instant::now()).elapsed().as_secs_f32();
        self.time.set(if self.moving.replace(false) {
            in_step(passed, self.beat.get()).min(1.0 / 30.0)
        } else {
            self.beat.set(beat());
            passed.min(1.0 / 60.0)
        });
        let mut on = BOOL(1);
        let _ =
            unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&raw mut on as _), Default::default()) };
        self.still.set(!on.as_bool());
        self.again.set(false);
        self.before.borrow_mut().clear();
        self.writable.borrow_mut().clear();
        unsafe {
            self.context.BeginDraw();
            self.context.SetTransform(&Matrix3x2::identity());
            let solid = if self.composed.is_some() { 0.0 } else { 1.0 };
            self.context.Clear(Some(&self.color(background, solid)));
        }
    }

    /// Highlights are drawn before the things that say where they should be. If one of them has to go somewhere else,
    /// that came out only now: true once, and then everything is drawn again in the same frame. Otherwise every
    /// highlight would be a frame late.
    pub fn once_more(&self, background: u32) -> bool {
        let gone = |(group, target): (&&'static str, &Glow)| {
            target.target.is_some() && self.glows.borrow().get(*group).is_some_and(|g| g.value.target.is_none())
        };
        if self.again.get() || !(self.late.take() || self.before.borrow().iter().any(gone)) {
            self.late.set(false);
            return false;
        }
        self.again.set(true);
        self.writable.borrow_mut().clear();
        unsafe {
            self.context.SetTransform(&Matrix3x2::identity());
            let solid = if self.composed.is_some() { 0.0 } else { 1.0 };
            self.context.Clear(Some(&self.color(background, solid)));
        }
        true
    }

    /// How long ago the last frame was, in seconds: for what moves by itself. Nothing when a frame is drawn again.
    pub fn passed(&self) -> f32 {
        if self.again.get() { 0.0 } else { self.time.get() }
    }

    /// Something of the app's own is on its way: another frame follows this one.
    pub fn keep_moving(&self) {
        self.moving.set(true);
    }

    pub fn end(&self) -> Result<()> {
        let frame = self.frame.get();
        self.glows.borrow_mut().retain(|_, g| g.seen == frame);
        self.fades.borrow_mut().retain(|_, f| f.seen == frame);
        // not before the frame is complete: a large screen shows more lines than this, and all of them are needed again
        let mut lines = self.lines.borrow_mut();
        if lines.len() > LINES {
            lines.retain(|_, line| line.seen == frame);
        }
        drop(lines);
        // nothing is lit there anymore: it still has to go out
        let leaving = self.glows.borrow().values().any(|g| g.value.target.is_none() && g.value.alpha > 0.0);
        if leaving {
            self.moving.set(true);
        }
        if self.moving.get() {
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
        }
        if let Some(next) = self.blink.take() {
            unsafe { SetTimer(Some(self.hwnd), BLINK, next.as_millis() as u32 + 1, None) };
        }
        unsafe {
            self.context.EndDraw(None, None)?;
            self.swapchain.Present(1, DXGI_PRESENT(0)).ok()?;
            // that waits for the screen, unless the graphics driver is set not to, as many players have it. A thousand
            // frames a second would only keep the processor busy.
            if self.moving.get() && self.clock.get().elapsed() < Duration::from_millis(2) {
                let _ = DwmFlush();
            }
            Ok(())
        }
    }

    /// The window is hidden for a while: gives back what can be made again.
    pub fn rest(&self) {
        self.lines.borrow_mut().clear();
        if let Ok(device) = unsafe { self.swapchain.GetDevice::<IDXGIDevice3>() } {
            unsafe { device.Trim() };
        }
    }

    pub fn paint(&self, rgb: u32, a: f32) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&self.color(rgb, a)) };
        &self.brush
    }

    // ---- writing ----

    /// Text can be written here.
    pub fn writable(&self, area: Rect) {
        self.writable.borrow_mut().push(area);
    }

    /// Something lies over all that was drawn so far: the text fields below it are out of reach, and the page
    /// stays where it is.
    pub fn covered(&self) {
        self.over.set(true);
        self.writable.borrow_mut().clear();
        self.long.set(Long { most: 0.0, ..self.long.get() });
    }

    /// Was that so in this picture?
    pub fn is_covered(&self) -> bool {
        self.over.get()
    }

    pub fn is_writable(&self, x: f32, y: f32) -> bool {
        self.writable.borrow().iter().any(|r| inside(r, x, y))
    }

    /// Should the caret be drawn now? It blinks, and starts over whenever `what`, the text and the place in it, changes.
    /// There is none in a window without the keyboard.
    pub fn caret(&self, what: impl Hash) -> bool {
        if unsafe { GetFocus() } != self.hwnd {
            return false;
        }
        let mut hash = DefaultHasher::new();
        what.hash(&mut hash);
        let what = hash.finish();
        let since = self.caret.get().filter(|c| c.0 == what).map_or_else(Instant::now, |c| c.1);
        self.caret.set(Some((what, since)));
        let half = Some(unsafe { GetCaretBlinkTime() }).filter(|t| *t != u32::MAX);
        let (there, next) = blink(since.elapsed(), half.map(|t| Duration::from_millis(t as u64)));
        self.blink.set(next);
        there
    }

    /// The window got the keyboard: the caret begins to blink again.
    pub fn wake_caret(&self) {
        self.caret.set(None);
    }

    // ---- highlights ----

    /// The highlight of a group of things. It is drawn before them, where `light` said in the last frame. `origin` is what
    /// it moves along with, such as a list that is scrolled.
    pub fn glow(&self, group: &'static str, origin: (f32, f32), look: Look) {
        let mut glows = self.glows.borrow_mut();
        let kept = glows.entry(group).or_insert_with(|| Kept { value: Glow::default(), seen: 0 });
        kept.seen = self.frame.get();
        let glow = &mut kept.value;
        if self.again.get()
            && let Some(before) = self.before.borrow().get(group)
        {
            // the same step once more, now that it is known where to
            let target = glow.target;
            *glow = before.towards(target);
        } else {
            self.before.borrow_mut().insert(group, glow.clone());
        }
        if !glow.step(self.time.get(), look.bouncy, self.dpi, self.still.get()) {
            self.moving.set(true);
        }
        if glow.alpha > 0.0 {
            let (area, radius) = glow.area();
            let area = moved(area, origin.0, origin.1);
            self.round_box(area, radius, look.rgb, look.alpha * glow.alpha);
            if look.line {
                self.ring(area, radius, look.rgb, glow.alpha);
            }
        }
        glow.target = None;
    }

    /// Says where the highlight of a group should go; after `glow`, with the same `origin`.
    pub fn light(&self, group: &'static str, origin: (f32, f32), area: Rect, radius: f32) {
        if let Some(kept) = self.glows.borrow_mut().get_mut(group) {
            let glow = &mut kept.value;
            let area = moved(area, -origin.0, -origin.1);
            let there = glow.area().0;
            let far =
                [area.left - there.left, area.top - there.top, area.right - there.right, area.bottom - there.bottom];
            if glow.alpha < 1.0 || far.iter().any(|f| f.abs() > 0.1) {
                self.moving.set(true);
            }
            let known = self.before.borrow().get(group).and_then(|b| b.target);
            if known.is_none_or(|k| k.0 != area) {
                self.late.set(true);
            }
            glow.target = Some((area, radius));
        }
    }

    /// Between 0 and 1: how far something that is on or off has come. `what` and the place tell them apart.
    pub fn fade(&self, what: impl Hash, area: Rect, on: bool) -> f32 {
        let mut hash = DefaultHasher::new();
        (what, area.left as i32, area.top as i32).hash(&mut hash);
        self.fade_of(hash.finish(), on)
    }

    /// The same for something that can move, known by a number of its own.
    pub fn fade_of(&self, id: u64, on: bool) -> f32 {
        let target = if on { 1.0 } else { 0.0 };
        let mut fades = self.fades.borrow_mut();
        let kept = fades.entry(id).or_insert(Kept { value: target, seen: 0 });
        if kept.seen != self.frame.get() {
            kept.seen = self.frame.get();
            if self.still.get() {
                kept.value = target;
            } else if !glow::ease(&mut kept.value, target, self.time.get()) {
                self.moving.set(true);
            }
        }
        kept.value
    }

    /// Where something is on its way to another place, known by a number of its own. What is new is there at once, and
    /// what has more than `far` to go begins that far away.
    pub fn slide(&self, id: u64, to: f32, far: f32) -> f32 {
        let mut fades = self.fades.borrow_mut();
        let kept = fades.entry(id).or_insert(Kept { value: to, seen: 0 });
        if kept.seen != self.frame.get() {
            kept.seen = self.frame.get();
            kept.value = kept.value.clamp(to - far, to + far);
            kept.value += (to - kept.value) * (1.0 - (-self.time.get() / 0.05).exp());
            if self.still.get() || (to - kept.value).abs() < 0.3 {
                kept.value = to;
            } else {
                self.moving.set(true);
            }
        }
        kept.value
    }

    /// From 0 to 1 once something is there for the first time. What a window begins with is simply `there`.
    pub fn arrives(&self, id: u64, there: bool) -> f32 {
        let value = if there { 1.0 } else { 0.0 };
        self.fades.borrow_mut().entry(id).or_insert(Kept { value, seen: 0 });
        self.fade_of(id, true)
    }

    /// A list that is scrolled to a row rolls there. One more row than there is room for has to be drawn, and nothing
    /// outside of the list (`clip`, `page::within`).
    pub fn roll(&self, list: impl Hash, to: usize, row: f32) -> Roll {
        let mut hash = DefaultHasher::new();
        ("roll", list).hash(&mut hash);
        let at = self.slide(hash.finish(), to as f32 * row, 24.0 * row).max(0.0);
        let first = (at / row + 0.001) as usize;
        Roll { first, up: (at - first as f32 * row).round().max(0.0), at: at / row }
    }

    // ---- shapes ----

    /// Runs with smooth edges.
    pub fn smooth(&self, draw: impl FnOnce()) {
        unsafe { self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        draw();
        unsafe { self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED) };
    }

    /// What is raised is no colour of its own: a thin veil over the glass, which keeps the colours behind it.
    fn veil(&self, rgb: u32, a: f32) -> (u32, f32) {
        let (own, share) = veil(self.theme.dark);
        if rgb == self.theme.raised { (own, share * a) } else { (rgb, a) }
    }

    pub fn fill(&self, r: Rect, rgb: u32, a: f32) {
        let (rgb, a) = self.veil(rgb, a);
        unsafe { self.context.FillRectangle(&r, self.paint(rgb, a)) };
    }

    pub fn round_box(&self, r: Rect, radius: f32, rgb: u32, a: f32) {
        let (rgb, a) = self.veil(rgb, a);
        let radius = radius * self.dpi;
        let shape = D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
        self.smooth(|| unsafe { self.context.FillRoundedRectangle(&shape, self.paint(rgb, a)) });
    }

    /// The colours behind everything: our own, or the wallpaper behind frosted glass. Without it a window is one flat colour.
    pub fn backdrop(&self) {
        if self.composed.is_some() || self.white.is_some() {
            return;
        }
        // a straight line from one colour to the next would be seen as an edge
        let mode = if self.software { D2D1_INTERPOLATION_MODE_LINEAR } else { D2D1_INTERPOLATION_MODE_CUBIC };
        self.with_light(|bitmap, area| unsafe {
            self.context.DrawBitmap(bitmap, Some(&area), 1.0, mode, None, None);
        });
        if let Some(grain) = self.grain() {
            unsafe { self.context.FillRectangle(&rect(0.0, 0.0, self.width, self.height), &grain) };
        }
    }

    /// Glass is not perfectly even. Without this fine grain a soft dark colour would end in steps, which a screen shows as
    /// rings.
    fn grain(&self) -> Option<ID2D1BitmapBrush1> {
        // the processor would have to do it in every frame: its glass has the grain in it already
        if self.software || self.white.is_some() {
            return None;
        }
        let mut grain = self.grain.borrow_mut();
        if grain.is_none() {
            let props =
                bitmap_properties(DXGI_FORMAT_B8G8R8A8_UNORM, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BITMAP_OPTIONS_NONE);
            let side = GRAIN as u32;
            let size = D2D_SIZE_U { width: side, height: side };
            // white or black, both nearly invisible
            let dot =
                |(at, _): (usize, &())| match speck(at % GRAIN, at / GRAIN) * if self.theme.dark { 3.0 } else { 4.0 } {
                    v if v >= 0.0 => [v.round() as u8; 4],
                    v => [0, 0, 0, (-v).round() as u8],
                };
            let pixels: Vec<[u8; 4]> = [(); GRAIN * GRAIN].iter().enumerate().map(dot).collect();
            let repeat = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                extendModeX: D2D1_EXTEND_MODE_WRAP,
                extendModeY: D2D1_EXTEND_MODE_WRAP,
                interpolationMode: D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            };
            *grain = unsafe {
                let bitmap = self.context.CreateBitmap(size, Some(pixels.as_ptr().cast()), side * 4, &props).ok()?;
                Some(self.context.CreateBitmapBrush(&bitmap, Some(&repeat), None).ok()?)
            };
        }
        grain.clone()
    }

    /// A colour that goes out from top to bottom.
    fn fading(&self, rgb: u32, a: f32, (top, bottom): (f32, f32)) -> Result<ID2D1LinearGradientBrush> {
        let stop = |position: f32, a: f32| D2D1_GRADIENT_STOP { position, color: color(rgb, a) };
        let place = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: Vector2 { x: 0.0, y: top },
            endPoint: Vector2 { x: 0.0, y: bottom.max(top + 1.0) },
        };
        unsafe {
            let plain: ID2D1RenderTarget = self.context.cast()?;
            let stops = [stop(0.0, a), stop(1.0, a * 0.1)];
            let stops = plain.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            self.context.CreateLinearGradientBrush(&place, None, &stops)
        }
    }

    /// The edge of glass, as light falls on it from above.
    fn rim(&self, r: Rect, radius: f32, strength: f32) {
        let mut rim = self.rim.borrow_mut();
        if rim.is_none() {
            let stop = |position: f32, a: f32| D2D1_GRADIENT_STOP { position, color: color(0xffffff, a) };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default();
            *rim = unsafe {
                let stops = [stop(0.0, 1.0), stop(0.35, 0.42), stop(1.0, 0.3)];
                let stops = self
                    .context
                    .cast::<ID2D1RenderTarget>()
                    .and_then(|c| c.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP));
                stops.and_then(|s| self.context.CreateLinearGradientBrush(&props, None, &s)).ok()
            };
        }
        let Some(brush) = &*rim else { return self.edge(r, radius, 0xffffff, strength * 0.5) };
        let (r, radius) = (inset(r, 0.5), radius * self.dpi - 0.5);
        let shape = D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
        unsafe {
            brush.SetStartPoint(Vector2 { x: 0.0, y: r.top });
            brush.SetEndPoint(Vector2 { x: 0.0, y: r.bottom.min(r.top + 160.0 * self.dpi) });
            brush.SetOpacity(strength);
        }
        self.smooth(|| unsafe { self.context.DrawRoundedRectangle(&shape, brush, 1.0, None) });
    }

    /// The same in a part of the window that was drawn on.
    pub fn backdrop_in(&self, area: Rect) {
        self.clipped(area, || {
            self.fill(area, self.theme.background, 1.0);
            self.backdrop();
        });
    }

    /// A soft shadow around a panel, a little lower than it: one line next to the other, as nothing is seen below the panel.
    pub fn shadow(&self, panel: Rect, radius: f32) {
        let d = self.dpi;
        let (lower, wide) = ((3.0 * d).round(), (14.0 * d).round());
        let mut shade = 0.0;
        for i in (1 - lower as i32..=wide as i32).rev() {
            let i = i as f32;
            if i >= 1.0 {
                shade += (1.0 - shade) * 0.035 * (1.0 - i / wide);
            }
            let around = rect(panel.left - i, panel.top - i + lower, panel.right + i, panel.bottom + i + lower);
            self.edge(around, radius + i / d, 0x000000, shade);
        }
    }

    /// A box of frosted glass.
    pub fn frosted(&self, r: Rect, radius: f32) {
        let radius = radius * self.dpi;
        let shape = D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
        let mut done = false;
        self.with_light(|bitmap, area| {
            let size = unsafe { bitmap.GetSize() };
            let scale = ((area.right - area.left) / size.width, (area.bottom - area.top) / size.height);
            // smooth stretching is a lot of work for the processor, and the next frame has the same
            let kept = if self.software { self.keep_glass(r, area) } else { None };
            if let Some(brush) = kept.or_else(|| self.stretched(bitmap, (area.left, area.top), scale)) {
                self.smooth(|| unsafe {
                    self.context.FillRoundedRectangle(&shape, &brush);
                    if let Some(grain) = self.grain() {
                        self.context.FillRoundedRectangle(&shape, &grain);
                    }
                });
                done = true;
            }
        });
        if !done {
            self.round_box(r, radius / self.dpi, self.theme.surface, 1.0);
        }
    }

    fn keep_glass(&self, r: Rect, area: Rect) -> Option<ID2D1BitmapBrush1> {
        let (w, h) = ((r.right - r.left).ceil(), (r.bottom - r.top).ceil());
        let inner = rect(area.left - r.left, area.top - r.top, area.right - r.left, area.bottom - r.top);
        let place = [inner.left as i32, inner.top as i32, area.right as i32, area.bottom as i32, w as i32, h as i32];
        let (background, turn, placed) = self.light.borrow().as_ref().map(|l| (l.0, l.1, l.3))?;
        let what = (background, turn, place);
        let mut glass = self.glass.borrow_mut();
        unsafe {
            if glass.as_ref().is_none_or(|g| g.0 != what) {
                let (pixels, size) = match crate::frost::pixels(&self.theme).filter(|_| placed) {
                    Some(pixels) => (pixels, crate::frost::SIZE),
                    None => (light_pixels(&self.theme), (LIGHT_SIZE.0 as usize, LIGHT_SIZE.1 as usize)),
                };
                let large = stretch(&pixels, size, inner, (w as usize, h as usize), 1.5);
                let (format, alpha) = (DXGI_FORMAT_B8G8R8A8_UNORM, D2D1_ALPHA_MODE_PREMULTIPLIED);
                let props = bitmap_properties(format, alpha, D2D1_BITMAP_OPTIONS_NONE);
                let size = D2D_SIZE_U { width: w as u32, height: h as u32 };
                let picture =
                    self.context.CreateBitmap(size, Some(large.as_ptr().cast()), w as u32 * 4, &props).ok()?;
                *glass = Some((what, picture));
            }
            let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            };
            let brush = self.context.CreateBitmapBrush(&glass.as_ref()?.1, Some(&props), None).ok()?;
            brush.SetTransform(&Matrix3x2 { m11: 1.0, m12: 0.0, m21: 0.0, m22: 1.0, m31: r.left, m32: r.top });
            Some(brush)
        }
    }

    fn stretched(
        &self,
        bitmap: &ID2D1Bitmap1,
        (x, y): (f32, f32),
        (wide, high): (f32, f32),
    ) -> Option<ID2D1BitmapBrush1> {
        let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_INTERPOLATION_MODE_CUBIC,
        };
        let place = Matrix3x2 { m11: wide, m12: 0.0, m21: 0.0, m22: high, m31: x, m32: y };
        unsafe {
            let brush = self.context.CreateBitmapBrush(bitmap, Some(&props), None).ok()?;
            brush.SetTransform(&place);
            Some(brush)
        }
    }

    /// The little picture of what is behind everything, and the box in this window it belongs to.
    fn with_light(&self, draw: impl FnOnce(&ID2D1Bitmap1, Rect)) {
        if crate::frost::turn() == 0 {
            crate::frost::first(self.hwnd);
        }
        let mut light = self.light.borrow_mut();
        let turn = crate::frost::turn();
        if light.as_ref().is_none_or(|l| (l.0, l.1) != (self.theme.background, turn)) {
            let frost = crate::frost::pixels(&self.theme);
            let placed = frost.is_some();
            let (w, h) = if placed { (crate::frost::SIZE.0 as u32, crate::frost::SIZE.1 as u32) } else { LIGHT_SIZE };
            let Some(bitmap) = self.tiny((w, h), &frost.unwrap_or_else(|| light_pixels(&self.theme))) else { return };
            *light = Some((self.theme.background, turn, bitmap, placed));
        }
        let Some((_, _, bitmap, placed)) = light.clone() else { return };
        drop(light);
        self.placed.set(placed);
        let mut area = rect(0.0, 0.0, self.width, self.height);
        if placed {
            let (mut corner, mut middle) =
                (POINT::default(), POINT { x: self.width as i32 / 2, y: self.height as i32 / 2 });
            unsafe {
                let _ = ClientToScreen(self.hwnd, &mut corner);
                let _ = ClientToScreen(self.hwnd, &mut middle);
            }
            let s = crate::frost::screen(middle);
            let part = |v: i32, from: i32| (v - from) as f32;
            area =
                rect(part(s.left, corner.x), part(s.top, corner.y), part(s.right, corner.x), part(s.bottom, corner.y));
        } else {
            area.top = area.top.min(self.height - LIGHT_HIGH * self.dpi);
        }
        draw(&bitmap, area);
    }

    /// A picture that is stretched later. Finer steps than a screen has: none of them can be seen.
    fn tiny(&self, (w, h): (u32, u32), pixels: &[[u16; 4]]) -> Option<ID2D1Bitmap1> {
        assert_eq!(pixels.len(), (w * h) as usize);
        let format = DXGI_FORMAT_R16G16B16A16_UNORM;
        let props = bitmap_properties(format, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BITMAP_OPTIONS_NONE);
        let size = D2D_SIZE_U { width: w, height: h };
        unsafe { self.context.CreateBitmap(size, Some(pixels.as_ptr().cast()), w * 8, &props) }.ok()
    }

    /// What is shown here now comes up softly when it is something else than before. Only for one place in a window.
    pub fn arriving<R>(&self, what: impl Hash, draw: impl FnOnce() -> R) -> R {
        let mut hash = DefaultHasher::new();
        what.hash(&mut hash);
        let what = hash.finish();
        let (known, mut way, seen) = self.coming.get();
        let frame = self.frame.get();
        // what a window begins with is simply there
        if seen == 0 || self.still.get() {
            way = 1.0;
        } else if known != what {
            way = 0.0;
        }
        if way < 1.0 {
            way += (1.0 - way) * (1.0 - (-self.passed() / 0.06).exp());
            if way > 0.995 {
                way = 1.0;
            } else {
                self.keep_moving();
            }
        }
        self.coming.set((what, way, frame));
        if way >= 1.0 {
            return draw();
        }
        let far = 16.0 * self.dpi * (1.0 - way);
        let all = rect(0.0, 0.0, self.width, self.height);
        let layer = D2D1_LAYER_PARAMETERS1 {
            contentBounds: all,
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_ALIASED,
            maskTransform: Matrix3x2::identity(),
            opacity: way,
            ..Default::default()
        };
        unsafe {
            self.context.PushLayer(&layer, None);
            self.context.SetTransform(&Matrix3x2::translation(0.0, far));
        }
        let result = draw();
        unsafe {
            self.context.SetTransform(&Matrix3x2::identity());
            self.context.PopLayer();
        }
        result
    }

    /// A window without a frame comes up from a little below, or from above. Windows moves it by itself, whatever the app
    /// does meanwhile.
    pub fn rise(&self, from: f32) -> Result<()> {
        let mut on = BOOL(1);
        unsafe {
            let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&raw mut on as _), Default::default());
            let Some((composer, _, visual)) = self.composed.as_ref().filter(|_| on.as_bool()) else { return Ok(()) };
            // fast at first, and then ever slower: what is left of the way goes with the cube of the time that is left
            let ease = |from: f32, to: f32, time: f32| {
                let (way, animation) = (to - from, composer.CreateAnimation()?);
                let (a, b, c) = (3.0 * way / time, -3.0 * way / time.powi(2), way / time.powi(3));
                animation.AddCubic(0.0, from, a, b, c)?;
                animation.End(time as f64, to)?;
                Ok::<_, windows::core::Error>(animation)
            };
            visual.SetOffsetY(&ease(from * self.dpi, 0.0, 0.26)?)?;
            let look = composer.CreateEffectGroup()?;
            look.SetOpacity(&ease(0.0, 1.0, 0.16)?)?;
            visual.SetEffect(&look)?;
            composer.Commit()
        }
    }

    /// A card: a little lighter than what is behind it, with a thin edge.
    pub fn card(&self, r: Rect, radius: f32) {
        self.card_shown(r, radius, 1.0);
    }

    /// The same for one that comes and goes, such as with the mouse.
    pub fn card_shown(&self, r: Rect, radius: f32, shown: f32) {
        if shown > 0.0 {
            self.round_box(r, radius, 0xffffff, if self.theme.dark { 0.055 } else { 0.66 } * shown);
            if self.theme.dark {
                self.rim(r, radius, 0.15 * shown);
            } else {
                self.edge(r, radius, 0x1c1a1f, 0.07 * shown);
            }
        }
    }

    /// Something that lies over the rest of the window: nothing of that can be seen through it.
    pub fn panel(&self, r: Rect, radius: f32) {
        self.frosted(r, radius);
        self.round_box(r, radius, 0xffffff, if self.theme.dark { 0.05 } else { 0.55 });
        if self.theme.dark {
            self.rim(r, radius, 0.26);
        } else {
            self.edge(r, radius, self.theme.text, 0.12);
        }
    }

    /// The chosen one of a few things next to each other, on a box in `raised`.
    pub fn chosen(&self, r: Rect, radius: f32, shown: f32) {
        if shown > 0.0 {
            self.round_box(r, radius, 0xffffff, if self.theme.dark { 0.15 } else { 0.95 } * shown);
            self.edge(r, radius, self.theme.text, 0.07 * shown);
        }
    }

    /// Where something can be written.
    pub fn field(&self, r: Rect, writing: bool) {
        self.card(r, CONTROL);
        if writing {
            self.ring(r, CONTROL, self.theme.accent, 1.0);
        }
    }

    /// A symbol on a small box in its own colour.
    pub fn tile(&self, symbol: &str, r: Rect, rgb: u32) -> Result<()> {
        let side = (r.bottom - r.top) / self.dpi;
        self.round_box(r, side * 0.28, rgb, if self.theme.dark { 0.18 } else { 0.14 });
        self.symbol(symbol, r, side * 0.47, rgb)
    }

    /// A white symbol on a box in a strong colour with a soft shine.
    pub fn badge(&self, symbol: &str, r: Rect, tint: Tint) -> Result<()> {
        let side = (r.bottom - r.top) / self.dpi;
        let radius = side * 0.235;
        self.round_box(r, radius, tint.strong(), 1.0);
        if self.shine.borrow().is_none() {
            // white at the top and black at the bottom, both nearly invisible
            let steps = (0..16).map(|i| {
                let at = (i as f32 + 0.5) / 16.0;
                let (white, black) = ((0.5 - at).max(0.0) * 0.5, (at - 0.5).max(0.0) * 0.26);
                let of = |v: f32| (v * 65535.0) as u16;
                [of(white), of(white), of(white), of(white + black)]
            });
            *self.shine.borrow_mut() = self.tiny((1, 16), &steps.collect::<Vec<_>>());
        }
        if let Some(shine) = &*self.shine.borrow()
            && let Some(brush) = self.stretched(shine, (r.left, r.top), (r.right - r.left, (r.bottom - r.top) / 16.0))
        {
            let round = radius * self.dpi;
            let shape = D2D1_ROUNDED_RECT { rect: r, radiusX: round, radiusY: round };
            self.smooth(|| unsafe { self.context.FillRoundedRectangle(&shape, &brush) });
        }
        self.symbol(symbol, r, side * 0.56, 0xffffff)
    }

    /// A switch; `way` is how far it has come to being on.
    pub fn switch(&self, r: Rect, way: f32) {
        let (d, t) = (self.dpi, self.theme);
        let half = (r.bottom - r.top) / 2.0;
        self.round_box(r, half / d, if t.dark { 0xffffff } else { 0x1c1a1f }, if t.dark { 0.17 } else { 0.16 });
        self.round_box(r, half / d, t.accent, way);
        let (x, y) = (r.left + half + (r.right - r.left - 2.0 * half) * way, r.top + half);
        let knob = |more: f32, down: f32, rgb: u32, a: f32| {
            let size = half - 2.0 * d + more;
            self.round_box(rect(x - size, y - size + down, x + size, y + size + down), size / d, rgb, a);
        };
        knob(0.8 * d, 0.9 * d, 0x000000, 0.18);
        knob(0.0, 0.0, 0xffffff, 1.0);
    }

    /// A line one pixel wide, just inside a box.
    pub fn edge(&self, r: Rect, radius: f32, rgb: u32, a: f32) {
        let (r, radius) = (inset(r, 0.5), radius * self.dpi - 0.5);
        let shape = D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
        self.smooth(|| unsafe { self.context.DrawRoundedRectangle(&shape, self.paint(rgb, a), 1.0, None) });
    }

    /// A thin outline around a box.
    pub fn outline(&self, r: Rect, radius: f32, rgb: u32) {
        self.ring(r, radius, rgb, 1.0);
    }

    pub fn ring(&self, r: Rect, radius: f32, rgb: u32, a: f32) {
        let (radius, width) = (radius * self.dpi, 1.5 * self.dpi);
        let shape = D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
        self.smooth(|| unsafe { self.context.DrawRoundedRectangle(&shape, self.paint(rgb, a), width, None) });
    }

    pub fn circle(&self, x: f32, y: f32, radius: f32, rgb: u32) {
        let circle = D2D1_ELLIPSE { point: Vector2 { x, y }, radiusX: radius, radiusY: radius };
        self.smooth(|| unsafe { self.context.FillEllipse(&circle, self.paint(rgb, 1.0)) });
    }

    /// A part of a circle's line, between 0 and 1, from the top on clockwise, with round ends.
    pub fn arc(&self, (x, y): (f32, f32), radius: f32, part: f32, width: f32, rgb: u32, a: f32) -> Result<()> {
        let part = if part.is_finite() { part.clamp(0.0, 1.0) } else { 0.0 };
        let brush = self.paint(rgb, a);
        if part >= 0.999 {
            let circle = D2D1_ELLIPSE { point: Vector2 { x, y }, radiusX: radius, radiusY: radius };
            self.smooth(|| unsafe { self.context.DrawEllipse(&circle, brush, width * self.dpi, None) });
            return Ok(());
        }
        let (sin, cos) = (part * std::f32::consts::TAU).sin_cos();
        let arc = D2D1_ARC_SEGMENT {
            point: Vector2 { x: x + radius * sin, y: y - radius * cos },
            size: D2D_SIZE_F { width: radius, height: radius },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: if part > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
        };
        let (path, style) = unsafe {
            let factory = self.context.GetFactory()?;
            let path = factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(Vector2 { x, y: y - radius }, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&arc);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            let round = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                ..Default::default()
            };
            (path, factory.CreateStrokeStyle(&round, None)?)
        };
        self.smooth(|| unsafe { self.context.DrawGeometry(&path, brush, width * self.dpi, Some(&style)) });
        Ok(())
    }

    pub fn line(&self, from: (f32, f32), to: (f32, f32), width: f32, rgb: u32) {
        let point = |p: (f32, f32)| Vector2 { x: p.0, y: p.1 };
        self.smooth(|| unsafe {
            self.context.DrawLine(point(from), point(to), self.paint(rgb, 1.0), width * self.dpi, None)
        });
    }

    /// A line through values between 0 and 1, from the left edge of a box to the right one, with its colour below it:
    /// `fill` is how strong that is at the line. It fades to the bottom.
    pub fn graph(&self, area: Rect, values: &[(f32, f32)], rgb: u32, width: f32, fill: f32) -> Result<()> {
        let ([(first, _), .., (last, _)], down) = (values, area.bottom - area.top) else { return Ok(()) };
        let along = |x: f32| area.left + (area.right - area.left) * x;
        let point = |(x, v): &(f32, f32)| Vector2 {
            x: along(*x),
            y: area.bottom - down * if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 },
        };
        let points: Vec<Vector2> = values.iter().map(point).collect();
        let shape = |filled: bool| unsafe {
            let path = self.context.GetFactory()?.CreatePathGeometry()?;
            let sink = path.Open()?;
            let begin = if filled { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW };
            let corner = |x| Vector2 { x, y: area.bottom };
            sink.BeginFigure(if filled { corner(along(*first)) } else { points[0] }, begin);
            sink.AddLines(&points);
            if filled {
                sink.AddLine(corner(along(*last)));
            }
            sink.EndFigure(if filled { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
            sink.Close()?;
            Ok::<_, windows::core::Error>(path)
        };
        let line = shape(false)?;
        let below = if fill > 0.0 {
            let top = points.iter().map(|p| p.y).fold(area.bottom, f32::min);
            Some((shape(true)?, self.fading(rgb, fill, (top, area.bottom))?))
        } else {
            None
        };
        let joined = D2D1_STROKE_STYLE_PROPERTIES { lineJoin: D2D1_LINE_JOIN_ROUND, ..Default::default() };
        let style = unsafe { self.context.GetFactory()?.CreateStrokeStyle(&joined, None)? };
        self.smooth(|| unsafe {
            if let Some((below, brush)) = &below {
                self.context.FillGeometry(below, brush, None);
            }
            self.context.DrawGeometry(&line, self.paint(rgb, 1.0), width * self.dpi, Some(&style));
        });
        Ok(())
    }

    /// How far this page is scrolled, and if it has to go to what the keyboard has reached. One that was not there a frame
    /// ago begins at the top.
    pub(crate) fn scrolled(&self, page: u64) -> (f32, bool) {
        let mut long = self.long.get();
        let there = long.page == page && self.frame.get().wrapping_sub(long.seen) <= 1;
        if !there {
            long = Long::default();
        }
        long.shown = self.glide(long.shown, long.at);
        self.long.set(long);
        (long.shown, long.follow)
    }

    /// `to`: where the keyboard wants it, if it does.
    pub(crate) fn set_scrolled(&self, page: u64, to: Option<f32>, most: f32) {
        let long = self.long.get();
        let at = to.unwrap_or(long.at).clamp(0.0, most);
        if at != long.at {
            self.keep_moving();
        }
        let shown = long.shown.min(most);
        self.long.set(Long { page, at, shown, most, seen: self.frame.get(), follow: false });
    }

    /// A place on its way to another, in units of 96 dpi: fast at first, then softly.
    pub fn glide(&self, from: f32, to: f32) -> f32 {
        let way = to - from;
        if way.abs() < 0.3 || self.still.get() {
            return to;
        }
        self.keep_moving();
        from + way * (1.0 - (-self.passed() / 0.055).exp())
    }

    /// Moves the page that is shown. False if there is none, or if all of it can be seen.
    pub fn scroll(&self, by: f32) -> bool {
        let long = self.long.get();
        let can = long.most > 0.0 && long.seen == self.frame.get();
        if can {
            self.long.set(Long { at: (long.at + by).clamp(0.0, long.most), follow: false, ..long });
        }
        can
    }

    /// What a key does to a page. True if that was all it is for.
    pub fn scroll_key(&self, key: VIRTUAL_KEY) -> bool {
        let far = self.height / self.dpi * 0.7;
        match key {
            VK_PRIOR => self.scroll(-far),
            VK_NEXT => self.scroll(far),
            VK_TAB | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN => {
                self.long.set(Long { follow: true, ..self.long.get() });
                false
            }
            _ => false,
        }
    }

    /// Nothing that is drawn leaves the box, for as long as this is kept.
    pub fn clip(&self, r: Rect) -> Clip<'_> {
        unsafe { self.context.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_ALIASED) };
        Clip(self)
    }

    /// Nothing drawn meanwhile leaves the box.
    pub fn clipped<R>(&self, r: Rect, draw: impl FnOnce() -> R) -> R {
        unsafe { self.context.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_ALIASED) };
        let result = draw();
        unsafe { self.context.PopAxisAlignedClip() };
        result
    }

    // ---- text ----

    fn font(&self, size: f32, bold: bool, symbols: bool) -> Result<(Font, IDWriteTextFormat)> {
        let font = Font { size: (size * self.dpi * 100.0) as u32, bold, symbols };
        if let Some(format) = self.formats.borrow().get(&font) {
            return Ok((font, format.clone()));
        }
        let weight = if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        let family = if symbols { self::symbols() } else { w!("Segoe UI") };
        let (style, stretch) = (DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL);
        let format =
            unsafe { self.write.CreateTextFormat(family, None, weight, style, stretch, size * self.dpi, w!("en-us"))? };
        self.formats.borrow_mut().insert(font, format.clone());
        Ok((font, format))
    }

    /// Text laid out to a width, for measuring and drawing.
    pub fn layout(&self, text: &str, size: f32, bold: bool, width: f32) -> Result<IDWriteTextLayout> {
        let text: Vec<u16> = text.encode_utf16().collect();
        let (_, format) = self.font(size, bold, false)?;
        unsafe { self.write.CreateTextLayout(&text, &format, width.max(0.0), 10000.0) }
    }

    pub fn draw_layout(&self, layout: &IDWriteTextLayout, x: f32, y: f32, rgb: u32) {
        let at = Vector2 { x, y };
        unsafe { self.context.DrawTextLayout(at, layout, self.paint(rgb, 1.0), D2D1_DRAW_TEXT_OPTIONS_NONE) };
    }

    /// Text with its top-left corner at a point, wrapped to a width. Returns its height.
    #[allow(clippy::too_many_arguments)]
    pub fn text(&self, text: &str, x: f32, y: f32, width: f32, size: f32, bold: bool, rgb: u32) -> Result<f32> {
        let layout = self.layout(text, size, bold, width)?;
        self.draw_layout(&layout, x.round(), y.round(), rgb);
        Ok(metrics(&layout)?.height)
    }

    /// Text in a box with some places in it marked, given as bytes from and to. Wrapped, or as one line that is moved so
    /// that the first mark can be seen. What doesn't fit is cut off.
    pub fn marked(&self, text: &str, marks: &[(usize, usize)], r: Rect, size: f32, wrap: bool, rgb: u32) -> Result<()> {
        let layout = self.layout(text, size, false, if wrap { r.right - r.left } else { 100_000.0 })?;
        let units = |to: usize| text.get(..to).map_or(0, |t| t.encode_utf16().count()) as u32;
        let mut boxes = Vec::new();
        for (from, to) in marks.iter().take(64) {
            // one for each line it goes over
            let (mut found, mut count) = ([DWRITE_HIT_TEST_METRICS::default(); 8], 0);
            let (from, to) = (units(*from), units(*to));
            unsafe { layout.HitTestTextRange(from, to - from.min(to), 0.0, 0.0, Some(&mut found), &mut count)? };
            boxes.extend(found.into_iter().take(count as usize));
        }
        let room = r.right - r.left;
        let first = boxes.first().map_or(0.0, |b| b.left + b.width);
        let x = if wrap || first < room * 0.8 { r.left } else { r.left - (first - room * 0.5) }.round();
        // no half lines
        let lines = metrics(&layout)?;
        let high = lines.height / lines.lineCount.max(1) as f32;
        let r = rect(r.left, r.top, r.right, r.top + ((r.bottom - r.top) / high + 0.1).floor().max(1.0) * high);
        self.clipped(r, || {
            for b in &boxes {
                let left = x + b.left;
                let area = rect(left - self.dpi, r.top + b.top, left + b.width + self.dpi, r.top + b.top + b.height);
                self.round_box(area, 3.0, self.theme.accent, 0.34);
            }
            self.draw_layout(&layout, x, r.top.round(), rgb);
        });
        Ok(())
    }

    /// One line of text in the vertical middle of a box, cut off with "…" where it doesn't fit.
    pub fn line_in(&self, text: &str, r: Rect, size: f32, bold: bool, align: Align, rgb: u32) -> Result<()> {
        let width = r.right - r.left;
        if width < 1.0 || text.is_empty() {
            return Ok(());
        }
        let laid = self.kept(text, size, bold, align as u8, width, || {
            let layout = self.layout(text, size, bold, width)?;
            let (font, format) = self.font(size, bold, false)?;
            unsafe {
                layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let trimming =
                    DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                let known = self.dots.borrow().get(&font).cloned();
                let dots = match known {
                    Some(dots) => dots,
                    None => {
                        let dots = self.write.CreateEllipsisTrimmingSign(&format)?;
                        self.dots.borrow_mut().insert(font, dots.clone());
                        dots
                    }
                };
                layout.SetTrimming(&trimming, &dots)?;
                layout.SetTextAlignment(match align {
                    Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                    Align::Centre => DWRITE_TEXT_ALIGNMENT_CENTER,
                    Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
                })?;
            }
            Ok(layout)
        })?;
        self.draw_layout(&laid.0, r.left.round(), ((r.top + r.bottom - laid.1.height) / 2.0).round(), rgb);
        Ok(())
    }

    /// A line as it was laid out before, or a new one. `kind` keeps those apart that differ in anything else.
    fn kept(
        &self,
        text: &str,
        size: f32,
        bold: bool,
        kind: u8,
        width: f32,
        make: impl FnOnce() -> Result<IDWriteTextLayout>,
    ) -> Result<(IDWriteTextLayout, DWRITE_TEXT_METRICS)> {
        let mut key = DefaultHasher::new();
        (text, size.to_bits(), bold, kind, width.to_bits(), self.dpi.to_bits()).hash(&mut key);
        let (key, seen) = (key.finish(), self.frame.get());
        let mut lines = self.lines.borrow_mut();
        if let Some(line) = lines.get_mut(&key).filter(|l| &*l.text == text) {
            line.seen = seen;
            return Ok((line.layout.clone(), line.metrics));
        }
        let layout = make()?;
        let metrics = metrics(&layout)?;
        lines.insert(key, Laid { text: text.into(), layout: layout.clone(), metrics, seen });
        Ok((layout, metrics))
    }

    fn mono_font(&self, size: f32) -> Result<(IDWriteTextFormat, Mono)> {
        let wanted = (size * self.dpi * 100.0) as u32;
        if let Some((_, format, mono)) = self.mono.borrow().as_ref().filter(|m| m.0 == wanted) {
            return Ok((format.clone(), *mono));
        }
        static NEW: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
            let windows = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
            std::path::Path::new(&windows).join("Fonts\\CascadiaMono.ttf").exists()
        });
        let family = if *NEW { w!("Cascadia Mono") } else { w!("Consolas") };
        let (weight, style, stretch) =
            (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL);
        unsafe {
            let size = size * self.dpi;
            let format = self.write.CreateTextFormat(family, None, weight, style, stretch, size, w!("en-us"))?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let m = metrics(&self.write.CreateTextLayout(&[b'x' as u16; 100], &format, 100_000.0, 1000.0)?)?;
            let mono = Mono { cell: m.width / 100.0, line: (m.height * 1.14).round() };
            *self.mono.borrow_mut() = Some((wanted, format.clone(), mono));
            Ok((format, mono))
        }
    }

    pub fn mono(&self, size: f32) -> Result<Mono> {
        Ok(self.mono_font(size)?.1)
    }

    /// A piece of a program in the middle of a line that is `Mono::line` high. `colours`: where each one begins and ends,
    /// in units of UTF-16; the rest is in `rgb`.
    pub fn code(&self, text: &str, colours: &[(u32, u32, u32)], x: f32, y: f32, size: f32, rgb: u32) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let (format, mono) = self.mono_font(size)?;
        // the same words in other colours are another line
        let mut hash = DefaultHasher::new();
        colours.hash(&mut hash);
        let laid = self.kept(text, size, false, CODE, f32::from_bits(hash.finish() as u32), || {
            let text: Vec<u16> = text.encode_utf16().collect();
            let layout = unsafe { self.write.CreateTextLayout(&text, &format, 1_000_000.0, 1000.0)? };
            let mut inks = self.inks.borrow_mut();
            for &(from, to, rgb) in colours {
                let ink = match inks.get(&rgb) {
                    Some(ink) => ink.clone(),
                    None => {
                        let ink = unsafe { self.context.CreateSolidColorBrush(&color(rgb, 1.0), None)? };
                        inks.insert(rgb, ink.clone());
                        ink
                    }
                };
                let range = DWRITE_TEXT_RANGE { startPosition: from, length: to - from };
                unsafe { layout.SetDrawingEffect(&ink, range)? };
            }
            Ok(layout)
        })?;
        let at = Vector2 { x, y: (y + (mono.line - laid.1.height) / 2.0).round() };
        let options = D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
        unsafe { self.context.DrawTextLayout(at, &laid.0, self.paint(rgb, 1.0), options) };
        Ok(())
    }

    /// How wide a line of text is.
    pub fn measure(&self, text: &str, size: f32, bold: bool) -> Result<f32> {
        let laid = self.kept(text, size, bold, MEASURED, 100_000.0, || self.layout(text, size, bold, 100_000.0))?;
        Ok(laid.1.widthIncludingTrailingWhitespace.ceil())
    }

    /// How high a text is, wrapped to a width.
    pub fn measure_height(&self, text: &str, size: f32, width: f32) -> Result<f32> {
        Ok(metrics(&self.layout(text, size, false, width)?)?.height.ceil())
    }

    /// Width and height of a laid out text.
    pub fn size_of(&self, layout: &IDWriteTextLayout) -> Result<(f32, f32)> {
        let m = metrics(layout)?;
        Ok((m.width.ceil(), m.height.ceil()))
    }

    /// A symbol of a button that has nothing to do just now.
    pub fn resting(&self, symbol: &str, area: Rect, size: f32) -> Result<()> {
        let t = self.theme;
        self.symbol(symbol, area, size, mix(t.background, t.dim, 0.45))
    }

    /// One of Windows' own symbols, in the middle of a box.
    pub fn symbol(&self, symbol: &str, r: Rect, size: f32, rgb: u32) -> Result<()> {
        let width = r.right - r.left;
        let laid = self.kept(symbol, size, false, SYMBOL, width, || {
            let text: Vec<u16> = symbol.encode_utf16().collect();
            let (_, format) = self.font(size, false, true)?;
            unsafe {
                let layout = self.write.CreateTextLayout(&text, &format, width, 1000.0)?;
                layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                Ok(layout)
            }
        })?;
        self.draw_layout(&laid.0, r.left, ((r.top + r.bottom - laid.1.height) / 2.0).round(), rgb);
        Ok(())
    }

    /// A title and a line of text in the middle of a box.
    pub fn message(&self, area: Rect, title: &str, body: &str) -> Result<()> {
        let room = area.right - area.left;
        let width = (room - 48.0 * self.dpi).clamp(1.0, 640.0 * self.dpi);
        let x = (area.left + (room - width) / 2.0).round();
        let mut y = ((area.top + area.bottom) / 2.0 - 34.0 * self.dpi).round();
        for (text, size, bold, rgb) in [(title, 20.0, true, self.theme.text), (body, 14.0, false, self.theme.dim)] {
            let layout = self.layout(text, size, bold, width)?;
            unsafe { layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)? };
            self.draw_layout(&layout, x, y, rgb);
            y += (metrics(&layout)?.height + 8.0 * self.dpi).round();
        }
        Ok(())
    }

    /// A two-column list on a card in the middle, such as the keys.
    pub fn list(&self, rows: &[(&str, &str)], column: f32) -> Result<()> {
        let d = self.dpi;
        let (width, pad) = (460.0 * d, 24.0 * d);
        let line = (26.0 * d).min((self.height - 2.0 * pad) / rows.len() as f32); // closer together in a low window
        let height = rows.len() as f32 * line + 2.0 * pad;
        let (x, y) = (((self.width - width) / 2.0).round(), ((self.height - height) / 2.0).round());
        let card = rect(x, y, x + width, y + height);
        self.panel(card, PANEL);
        for (i, (key, what)) in rows.iter().enumerate() {
            let y = y + pad + i as f32 * line;
            let middle = x + pad + column * d;
            self.line_in(key, rect(x + pad, y, middle, y + line), 14.0, true, Align::Left, self.theme.text)?;
            let area = rect(middle, y, x + width - pad, y + line);
            self.line_in(what, area, 14.0, false, Align::Left, self.theme.dim)?;
        }
        Ok(())
    }

    pub fn notice_box(&self) -> Rect {
        let (w, h, d) = (420.0 * self.dpi, 38.0 * self.dpi, self.dpi);
        let (x, y) = (((self.width - w) / 2.0).round(), (self.height - h - 24.0 * d).round());
        rect(x, y, x + w, y + h)
    }

    pub fn in_notice(&self, x: f32, y: f32) -> bool {
        inside(&self.notice_box(), x, y)
    }

    /// A line at the bottom that goes away by itself.
    pub fn notice(&self, text: &str) -> Result<()> {
        let mut area = self.notice_box();
        // longer words get more room
        let more = (self.measure(text, 13.0, true)? + 48.0 * self.dpi - (area.right - area.left)).max(0.0) / 2.0;
        area.left = (area.left - more).max(16.0 * self.dpi).round();
        area.right = (area.right + more).min(self.width - 16.0 * self.dpi).round();
        self.panel(area, 19.0);
        self.line_in(text, inset(area, 6.0 * self.dpi), 13.0, true, Align::Centre, self.theme.text)
    }

    // ---- small pictures ----

    /// Uploads BGRA pixels, multiplied by their alpha.
    pub fn image(&self, width: u32, height: u32, bgra: &[u8]) -> Result<Image> {
        assert_eq!(bgra.len(), width as usize * height as usize * 4);
        let alpha = D2D1_ALPHA_MODE_PREMULTIPLIED;
        let props = bitmap_properties(DXGI_FORMAT_B8G8R8A8_UNORM, alpha, D2D1_BITMAP_OPTIONS_NONE);
        let size = D2D_SIZE_U { width, height };
        let bitmap = unsafe { self.context.CreateBitmap(size, Some(bgra.as_ptr().cast()), width * 4, &props)? };
        Ok(Image { bitmap, width: width as f32, height: height as f32 })
    }

    /// The largest picture of an `.ico` file.
    pub fn icon(&self, ico: &[u8]) -> Option<Image> {
        // each entry: width, height, colours, 0, planes, bits, size, offset; 0 is 256
        let entries = ico.get(6..)?.as_chunks::<16>().0;
        let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
        let largest = entries.iter().take(count).max_by_key(|e| (e[0] as u32).wrapping_sub(1) & 255)?;
        let number = |at: usize| u32::from_le_bytes(largest[at..at + 4].try_into().unwrap()) as usize;
        let data = ico.get(number(12)..number(12) + number(8))?;
        unsafe {
            let icon = CreateIconFromResourceEx(data, true, 0x30000, 256, 256, LR_DEFAULTCOLOR).ok()?;
            let pixels = crate::shell::icon_pixels(icon);
            let _ = DestroyIcon(icon);
            let (w, h, bgra) = pixels?;
            self.image(w, h, &bgra).ok()
        }
    }

    /// Draws a picture into a box.
    pub fn draw_image(&self, image: &Image, area: Rect, opacity: f32) {
        let same = (area.right - area.left - image.width).abs() < 0.5;
        // the best one loads Direct3D's compiler where the processor draws: 11 MB and half a second, for an icon that moves
        let mode = match same {
            true => D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            false if self.software => D2D1_INTERPOLATION_MODE_LINEAR,
            false => D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
        };
        unsafe { self.context.DrawBitmap(&image.bitmap, Some(&area), opacity, mode, None, None) };
    }
}

/// The veil that `raised` is drawn as, and how much of it.
pub fn veil(dark: bool) -> (u32, f32) {
    if dark { (0xffffff, 0.09) } else { (0x1c1a1f, 0.1) }
}

/// A colour between two others.
pub fn mix(from: u32, to: u32, share: f32) -> u32 {
    (0..3).fold(0, |all, at| {
        let of = |rgb: u32| ((rgb >> (at * 8)) & 255) as f32;
        all | (((of(from) + (of(to) - of(from)) * share).round() as u32) << (at * 8))
    })
}

/// What is behind everything is a tiny picture that is stretched: brushes for it take megabytes in every window.
const LIGHT_SIZE: (u32, u32) = (32, 48);
/// So much of a window it is meant for at least, at 96 dpi: one that is as thin as the taskbar shows only its lower end.
const LIGHT_HIGH: f32 = 420.0;

/// Red, green, blue and alpha for each: warm and dark at the top, a soft light below it, and calm charcoal from there on.
pub fn light_pixels(theme: &Theme) -> Vec<[u16; 4]> {
    // how far down, and which colour is there
    let (steps, light) = if theme.dark {
        ([(0.0, 0x1a0e14), (0.14, 0x231a1d), (0.45, 0x231d1f), (1.0, theme.background)], (0x4a2f2c, 0.42))
    } else {
        ([(0.0, 0xf5e9ec), (0.14, 0xf6eff0), (0.45, 0xf5f1f2), (1.0, theme.background)], (0xffe4da, 0.55))
    };
    let channel = |rgb: u32, at: u32| ((rgb >> (at * 8)) & 255) as f32;
    let mut pixels = Vec::new();
    for y in 0..LIGHT_SIZE.1 {
        for x in 0..LIGHT_SIZE.0 {
            let (x, y) = ((x as f32 + 0.5) / LIGHT_SIZE.0 as f32, (y as f32 + 0.5) / LIGHT_SIZE.1 as f32);
            let below = steps.iter().position(|s| s.0 >= y).unwrap_or(steps.len() - 1).max(1);
            let (from, to) = (steps[below - 1], steps[below]);
            let way = ((y - from.0) / (to.0 - from.0)).clamp(0.0, 1.0);
            // it fades like light does, not in a straight line: no edge where it ends
            let way = way * way * (3.0 - 2.0 * way);
            let away = ((x - 0.34) / 0.8).hypot((y - 0.24) / 0.42).min(1.0);
            let share = light.1 * (1.0 - away * away).powi(2);
            let [r, g, b] = [2, 1, 0].map(|at| {
                let base = channel(from.1, at) + (channel(to.1, at) - channel(from.1, at)) * way;
                ((base + (channel(light.0, at) - base) * share) * 257.0).round() as u16
            });
            pixels.push([r, g, b, u16::MAX]);
        }
    }
    pixels
}

pub fn metrics(layout: &IDWriteTextLayout) -> Result<DWRITE_TEXT_METRICS> {
    let mut metrics = DWRITE_TEXT_METRICS::default();
    unsafe { layout.GetMetrics(&mut metrics)? };
    Ok(metrics)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_pictures_are_stretched_smoothly() {
        let area = rect(-10.0, -5.0, 90.0, 45.0);
        let red = [65535, 0, 257 * 9, 65535];
        assert!(stretch(&[red; 8], (4, 2), area, (70, 30), 0.0).iter().all(|p| *p == [9, 0, 255, 255]));
        // from black to white it only gets brighter, without a jump
        let steps: Vec<[u16; 4]> = [0, 20000, 40000, 65535].map(|v| [v, v, v, 65535]).to_vec();
        let line = stretch(&steps, (4, 1), rect(0.0, 0.0, 400.0, 1.0), (400, 1), 0.0);
        assert!(line.windows(2).all(|p| p[1][0] >= p[0][0] && p[1][0] - p[0][0] <= 2));
        assert!(line[0][0] < 15 && line[399][0] > 235, "{:?} {:?}", line[0], line[399]);
        // places far outside take the colour at the edge
        assert_eq!(stretch(&steps, (4, 1), rect(500.0, 0.0, 900.0, 1.0), (3, 1), 0.0), [[0, 0, 0, 255]; 3]);
    }

    #[test]
    fn even_steps() {
        let beat = 1.0 / 165.0;
        for (passed, frames) in [(0.9, 1.0), (1.3, 1.0), (1.8, 2.0), (3.1, 3.0)] {
            assert!((in_step(passed * beat, beat) / beat - frames).abs() < 0.01);
        }
        assert_eq!(in_step(0.001, beat), 0.001, "faster than the screen");
    }

    #[test]
    fn grain_is_even() {
        let all: Vec<f32> = (0..GRAIN * GRAIN).map(|i| speck(i % GRAIN, i / GRAIN)).collect();
        assert!(all.iter().all(|v| (-1.0..1.0).contains(v)));
        assert!((all.iter().sum::<f32>() / all.len() as f32).abs() < 0.02, "neither lighter nor darker");
        // no lines, across or down
        for at in 0..GRAIN {
            let of = |f: &dyn Fn(usize) -> f32| (0..GRAIN).map(f).sum::<f32>().abs() / GRAIN as f32;
            assert!(of(&|i| speck(i, at)) < 0.25 && of(&|i| speck(at, i)) < 0.25);
        }
    }

    #[test]
    fn blinking() {
        let ms = Duration::from_millis;
        let half = Some(ms(500));
        assert_eq!(blink(ms(0), half), (true, Some(ms(500))));
        assert_eq!(blink(ms(499), half), (true, Some(ms(1))));
        assert_eq!(blink(ms(500), half), (false, Some(ms(500))));
        assert_eq!(blink(ms(1200), half), (true, Some(ms(300))));
        // it comes to rest, and can be seen then
        assert_eq!(blink(BLINKS, half), (true, None));
        // turned off in Windows
        assert_eq!((blink(ms(700), None), blink(ms(700), Some(ms(0)))), ((true, None), (true, None)));
    }
}
