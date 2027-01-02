//! Pictures: Direct3D 11 textures, scaled and blended by Direct2D on the graphics card.

use std::ops::{Deref, DerefMut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{E_INVALIDARG, ERROR_SUCCESS, HWND};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::core::{Interface, Result};
use windows_numerics::{Matrix3x2, Vector2};

use fast_common::canvas::{self, bitmap_properties, rect};
use fast_common::theme::Theme;

use crate::decode::{Pixels, Turn};
use crate::hdr::Screen;

const WHITE: u32 = 0xffffff;

/// The largest texture every Direct3D 11 card takes; larger pictures become several.
const MAX_SIDE: u32 = 16384;

/// The graphics device. Its methods may be called from any thread, so the decoding threads upload their own pictures.
pub struct Device {
    d3d: ID3D11Device,
    /// The window, to know which screen it is on.
    window: AtomicIsize,
    /// What that screen can show, once somebody asked.
    screen: Mutex<Option<Screen>>,
    hdr: AtomicBool,
}
unsafe impl Send for Device {}
unsafe impl Sync for Device {}

struct Tile {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    texture: ID3D11Texture2D,
}

/// A picture in graphics memory.
pub struct Texture {
    tiles: Vec<Tile>,
    pub width: u32,
    pub height: u32,
    pub transparent: bool,
    /// Half floats of light, for an HDR screen.
    pub wide: bool,
}
unsafe impl Send for Texture {}

impl Texture {
    pub fn bytes(&self) -> u64 {
        self.width as u64 * self.height as u64 * if self.wide { 8 } else { 4 }
    }
}

impl Device {
    pub fn new() -> Result<Self> {
        Ok(Device {
            d3d: canvas::device(false, false)?,
            window: AtomicIsize::new(0),
            screen: Mutex::new(None),
            hdr: AtomicBool::new(true),
        })
    }

    /// Tells the window, and whether HDR is wanted.
    pub fn set_window(&self, hwnd: HWND, hdr: bool) {
        self.window.store(hwnd.0 as isize, Ordering::Relaxed);
        self.hdr.store(hdr, Ordering::Relaxed);
    }

    /// The screen to make pictures for.
    pub fn screen(&self) -> Screen {
        if !self.hdr.load(Ordering::Relaxed) {
            return Screen::SDR;
        }
        *self.screen.lock().unwrap().get_or_insert_with(|| screen_of(HWND(self.window.load(Ordering::Relaxed) as _)))
    }

    /// Looks again. True if pictures made for the old screen are wrong now.
    pub fn screen_changed(&self) -> bool {
        let now = screen_of(HWND(self.window.load(Ordering::Relaxed) as _));
        let before = self.screen.lock().unwrap().replace(now);
        self.hdr.load(Ordering::Relaxed) && before.is_some_and(|b| b != now)
    }

    /// Lets go of what was dropped. Direct3D does that only when something is drawn, and nothing is while the window is
    /// minimized: gigabytes came together there. Only from the window's thread.
    pub fn flush(&self) {
        if let Ok(context) = unsafe { self.d3d.GetImmediateContext() } {
            unsafe { context.Flush() };
        }
    }

    pub fn upload(&self, pixels: &Pixels) -> Result<Texture> {
        let (width, height) = (pixels.width, pixels.height);
        let pixel = if pixels.wide { 8 } else { 4 };
        // Direct3D reads as much as the size says: never past the end because of a decoder's mistake
        if (pixels.rgba.len() as u64) < width as u64 * height as u64 * pixel as u64 {
            return Err(E_INVALIDARG.into());
        }
        let mut tiles = Vec::new();
        for y in (0..height).step_by(MAX_SIDE as usize) {
            for x in (0..width).step_by(MAX_SIDE as usize) {
                let (w, h) = ((width - x).min(MAX_SIDE), (height - y).min(MAX_SIDE));
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: if pixels.wide { DXGI_FORMAT_R16G16B16A16_FLOAT } else { DXGI_FORMAT_R8G8B8A8_UNORM },
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    ..Default::default()
                };
                let offset = (y as usize * width as usize + x as usize) * pixel;
                let data = D3D11_SUBRESOURCE_DATA {
                    pSysMem: pixels.rgba[offset..].as_ptr().cast(),
                    SysMemPitch: width * pixel as u32,
                    SysMemSlicePitch: 0,
                };
                let mut texture = None;
                unsafe { self.d3d.CreateTexture2D(&desc, Some(&data), Some(&mut texture))? };
                tiles.push(Tile { x, y, width: w, height: h, texture: texture.unwrap() });
            }
        }
        Ok(Texture { tiles, width, height, transparent: pixels.transparent, wide: pixels.wide })
    }
}

/// Asks Windows whether this window's screen is in HDR mode, how bright it gets and how bright white is on it.
fn screen_of(hwnd: HWND) -> Screen {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let Some(desc) = output(monitor) else {
        return Screen::SDR;
    };
    if desc.ColorSpace != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
        return Screen::SDR;
    }
    let white = white_level(&desc.DeviceName).unwrap_or(200.0);
    // some screens don't say; most HDR ones manage 400 nits
    let peak = if desc.MaxLuminance > 80.0 { desc.MaxLuminance } else { 400.0 };
    if peak < white * 1.1 { Screen::SDR } else { Screen { headroom: peak / white, white: white / 80.0 } }
}

fn output(monitor: HMONITOR) -> Option<DXGI_OUTPUT_DESC1> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let adapters = (0..).map_while(|i| factory.EnumAdapters1(i).ok());
        adapters
            .flat_map(|a| (0..).map_while(move |i| a.EnumOutputs(i).ok()))
            .filter_map(|o| o.cast::<IDXGIOutput6>().ok()?.GetDesc1().ok())
            .find(|d| d.Monitor == monitor)
    }
}

/// The "SDR content brightness" slider in Windows' display settings, in nits.
fn white_level(screen: &[u16; 32]) -> Option<f32> {
    unsafe {
        let (mut paths, mut modes) = (0, 0);
        let sizes = GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes);
        (sizes == ERROR_SUCCESS).then_some(())?;
        let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        let (p, m) = (path.as_mut_ptr(), mode.as_mut_ptr());
        let found = QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, p, &mut modes, m, None);
        (found == ERROR_SUCCESS).then_some(())?;
        path[..paths as usize].iter().find_map(|p| {
            let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            name.header.size = size_of_val(&name) as u32;
            (name.header.adapterId, name.header.id) = (p.sourceInfo.adapterId, p.sourceInfo.id);
            (DisplayConfigGetDeviceInfo(&mut name.header) == 0 && name.viewGdiDeviceName == *screen).then_some(())?;
            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
            white.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
            white.header.size = size_of_val(&white) as u32;
            (white.header.adapterId, white.header.id) = (p.targetInfo.adapterId, p.targetInfo.id);
            (DisplayConfigGetDeviceInfo(&mut white.header) == 0).then_some(white.SDRWhiteLevel as f32 / 1000.0 * 80.0)
        })
    }
}

/// The squares behind see-through pictures.
fn checker(canvas: &canvas::Canvas) -> Result<ID2D1BitmapBrush1> {
    let (one, other): (u32, u32) =
        if canvas.theme.dark { (0xff33_3842, 0xff24_2831) } else { (0xffff_ffff, 0xffd9_dde5) };
    let cells = [one, other, other, one];
    let props = bitmap_properties(DXGI_FORMAT_B8G8R8A8_UNORM, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BITMAP_OPTIONS_NONE);
    let size = D2D_SIZE_U { width: 2, height: 2 };
    unsafe {
        let bitmap = canvas.context.CreateBitmap(size, Some(cells.as_ptr().cast()), 8, &props)?;
        let wrap = D2D1_BITMAP_BRUSH_PROPERTIES1 {
            extendModeX: D2D1_EXTEND_MODE_WRAP,
            extendModeY: D2D1_EXTEND_MODE_WRAP,
            interpolationMode: D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
        };
        canvas.context.CreateBitmapBrush(&bitmap, Some(&wrap), None)
    }
}

/// Where a picture goes: its size on screen before turning, its turn, and the top-left corner after it.
pub struct Placement {
    pub width: f32,
    pub height: f32,
    pub turn: Turn,
    pub left: f32,
    pub top: f32,
}

impl Placement {
    /// Maps the unturned rectangle (0, 0, width, height) to its place in the window.
    fn matrix(&self) -> Matrix3x2 {
        let (w, h) = (self.width, self.height);
        // mirror left-right first ...
        let (a, e) = if self.turn.mirror { (-1.0, w) } else { (1.0, 0.0) };
        // ... then turn clockwise, keeping the corner at 0, 0
        let (m11, m12, m21, m22, dx, dy) = match self.turn.quarters % 4 {
            0 => (a, 0.0, 0.0, 1.0, e, 0.0),
            1 => (0.0, a, -1.0, 0.0, h, e),
            2 => (-a, 0.0, 0.0, -1.0, w - e, h),
            _ => (0.0, -a, 1.0, 0.0, 0.0, w - e),
        };
        Matrix3x2 { m11, m12, m21, m22, m31: dx + self.left, m32: dy + self.top }
    }
}

/// The shared canvas, and what only pictures need.
pub struct Canvas {
    base: canvas::Canvas,
    checker: ID2D1BitmapBrush1,
    /// Around the picture: black instead of the theme's background.
    pub black: bool,
}

impl Deref for Canvas {
    type Target = canvas::Canvas;
    fn deref(&self) -> &canvas::Canvas {
        &self.base
    }
}

impl DerefMut for Canvas {
    fn deref_mut(&mut self) -> &mut canvas::Canvas {
        &mut self.base
    }
}

impl Canvas {
    pub fn new(device: &Device, hwnd: HWND, width: u32, height: u32, dpi: f32, theme: Theme) -> Result<Self> {
        let base = canvas::Canvas::new(&device.d3d, hwnd, width, height, dpi, theme)?;
        let checker = checker(&base)?;
        let mut canvas = Canvas { base, checker, black: false };
        canvas.set_dpi(dpi);
        Ok(canvas)
    }

    pub fn set_dpi(&mut self, dpi: f32) {
        self.dpi = dpi;
        let cell = 10.0 * dpi;
        unsafe { self.checker.SetTransform(&Matrix3x2::scale(cell, cell)) };
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        if let Ok(checker) = checker(self) {
            self.checker = checker;
        }
        self.set_dpi(self.dpi);
    }

    /// `plain`: in the theme's colour, even if pictures are on black.
    pub fn begin(&self, plain: bool) {
        self.base.begin(if plain { self.theme.background } else { self.background() });
        if plain {
            self.base.backdrop();
        }
    }

    fn background(&self) -> u32 {
        if self.black { 0 } else { self.theme.background }
    }

    /// The message in the middle, readable on a black background too.
    pub fn message(&self, title: &str, body: &str) -> Result<()> {
        let area = rect(0.0, 0.0, self.width, self.height);
        if self.black && !self.theme.dark {
            let card = rect(
                self.width / 2.0 - 340.0 * self.dpi,
                self.height / 2.0 - 70.0 * self.dpi,
                self.width / 2.0 + 340.0 * self.dpi,
                self.height / 2.0 + 60.0 * self.dpi,
            );
            self.round_box(card, 16.0, self.theme.surface, 1.0);
        }
        self.base.message(area, title, body)
    }

    pub fn picture(&self, texture: &Texture, place: &Placement) -> Result<()> {
        self.bitmap(texture, place, texture.transparent)
    }

    fn bitmap(&self, texture: &Texture, place: &Placement, checker: bool) -> Result<()> {
        let (sx, sy) = (place.width / texture.width as f32, place.height / texture.height as f32);
        let mode = if sx >= 4.0 || (sx - 1.0).abs() < 1e-4 {
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR // exact pixels
        } else {
            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
        };
        let format = if texture.wide { DXGI_FORMAT_R16G16B16A16_FLOAT } else { DXGI_FORMAT_R8G8B8A8_UNORM };
        let props = bitmap_properties(format, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BITMAP_OPTIONS_NONE);
        unsafe {
            if checker {
                let turned = place.turn.quarters % 2 == 1;
                let (w, h) = if turned { (place.height, place.width) } else { (place.width, place.height) };
                let area = rect(place.left, place.top, place.left + w, place.top + h);
                if self.white.is_some() {
                    self.context.FillRectangle(&area, self.paint(self.theme.raised, 1.0)); // the checker's colours are not light
                } else {
                    self.context.FillRectangle(&area, &self.checker);
                }
            }
            self.context.SetTransform(&place.matrix());
            for t in &texture.tiles {
                let surface: IDXGISurface = t.texture.cast()?;
                let bitmap = self.context.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
                let (x, y) = (t.x as f32 * sx, t.y as f32 * sy);
                let area = rect(x, y, x + t.width as f32 * sx, y + t.height as f32 * sy);
                self.context.DrawBitmap(&bitmap, Some(&area), 1.0, mode, None, None);
            }
            self.context.SetTransform(&Matrix3x2::identity());
        }
        Ok(())
    }

    /// Darkens everything outside the selection (left, top, right, bottom in the window) and draws its frame.
    pub fn selection(&self, area: [f32; 4]) {
        let [l, t, r, b] = area.map(f32::round);
        let (w, h, d) = (self.width, self.height, self.dpi);
        let fill = |r: D2D_RECT_F, rgb: u32, a: f32| unsafe { self.context.FillRectangle(&r, self.paint(rgb, a)) };
        for shade in [rect(0.0, 0.0, w, t), rect(0.0, b, w, h), rect(0.0, t, l, b), rect(r, t, w, b)] {
            fill(shade, 0x0a0c11, 0.65);
        }
        let thin = d.round().max(1.0);
        for i in 1..3 {
            let (x, y) = ((l + (r - l) * i as f32 / 3.0).round(), (t + (b - t) * i as f32 / 3.0).round());
            fill(rect(x, t, x + thin, b), WHITE, 0.3);
            fill(rect(l, y, r, y + thin), WHITE, 0.3);
        }
        for line in [rect(l, t, r, t + thin), rect(l, b - thin, r, b), rect(l, t, l + thin, b), rect(r - thin, t, r, b)]
        {
            fill(line, WHITE, 0.9);
        }
        let s = 5.0 * d;
        for (x, y) in [
            (l, t),
            (r, t),
            (l, b),
            (r, b),
            ((l + r) / 2.0, t),
            ((l + r) / 2.0, b),
            (l, (t + b) / 2.0),
            (r, (t + b) / 2.0),
        ] {
            fill(rect(x - s, y - s, x + s, y + s), WHITE, 1.0);
        }
    }

    /// Centre and radius of the previous (-1) or next (1) button.
    pub fn arrow_at(&self, side: i32) -> (f32, f32, f32) {
        let x = 40.0 * self.dpi;
        (if side < 0 { x } else { self.width - x }, self.height / 2.0, 22.0 * self.dpi)
    }

    pub fn arrow(&self, side: i32, hot: bool) {
        let (x, y, r) = self.arrow_at(side);
        let s = side as f32 * 5.0 * self.dpi;
        unsafe {
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let circle = D2D1_ELLIPSE { point: Vector2 { x, y }, radiusX: r, radiusY: r };
            self.context.FillEllipse(&circle, self.paint(self.theme.surface, if hot { 0.95 } else { 0.6 }));
            let ink = self.paint(self.theme.text, if hot { 1.0 } else { 0.75 });
            let tip = Vector2 { x: x + s * 0.7, y };
            for dy in [-1.0, 1.0] {
                let end = Vector2 { x: x - s * 0.5, y: y + dy * s.abs() * 1.2 };
                self.context.DrawLine(end, tip, ink, 2.0 * self.dpi, None);
            }
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hdr;
    use fast_common::theme::DARK;
    use image::metadata::Orientation::*;

    /// Draws in a hidden window, then reads what Windows would be given: light up to three times white must arrive.
    #[test]
    fn hdr_reaches_the_screen() {
        use windows::Win32::UI::WindowsAndMessaging::*;
        let style = WS_OVERLAPPEDWINDOW;
        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                windows::core::w!("STATIC"),
                None,
                style,
                0,
                0,
                64,
                64,
                None,
                None,
                None,
                None,
            )
        };
        let device = Device::new().unwrap();
        let mut canvas = Canvas::new(&device, hwnd.unwrap(), 32, 32, 1.0, DARK).unwrap();
        let screen = Screen { headroom: 4.0, white: 2.0 };
        let pixels =
            hdr::develop(16, 16, screen, |y, line| line.fill(if y < 8 { [2.0, 1.0, 0.5, 1.0] } else { [0.25; 4] }));
        let texture = device.upload(&Pixels { transparent: false, ..pixels }).unwrap();
        let read = |canvas: &Canvas, format| unsafe {
            let back: ID3D11Texture2D = canvas.swapchain.GetBuffer(0).unwrap();
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            back.GetDesc(&mut desc);
            assert_eq!(desc.Format, format);
            (desc.Usage, desc.BindFlags, desc.CPUAccessFlags, desc.MiscFlags) =
                (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32, 0);
            let mut copy = None;
            device.d3d.CreateTexture2D(&desc, None, Some(&mut copy)).unwrap();
            let (copy, context) = (copy.unwrap(), device.d3d.GetImmediateContext().unwrap());
            context.CopyResource(&copy, &back);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
            // the pixel at 16, 12: in the picture's upper half
            let row = map.pData.cast::<u8>().add(12 * map.RowPitch as usize);
            let pixel = if format == DXGI_FORMAT_R16G16B16A16_FLOAT {
                std::slice::from_raw_parts(row.cast::<half::f16>().add(16 * 4), 4).iter().map(|h| h.to_f32()).collect()
            } else {
                std::slice::from_raw_parts(row.add(16 * 4), 4).iter().map(|v| *v as f32).collect::<Vec<_>>()
            };
            context.Unmap(&copy, 0);
            pixel
        };
        let place = Placement { width: 16.0, height: 16.0, turn: Turn::default(), left: 8.0, top: 8.0 };
        canvas.compose_hdr(Some(screen.white)).unwrap();
        canvas.begin(false);
        canvas.picture(&texture, &place).unwrap();
        unsafe { canvas.context.EndDraw(None, None).unwrap() };
        let got = read(&canvas, DXGI_FORMAT_R16G16B16A16_FLOAT);
        assert!(got.iter().zip([4.0, 2.0, 1.0]).all(|(a, b)| (a - b).abs() < 0.02), "{got:?}");
        // and back to a normal picture
        canvas.compose_hdr(None).unwrap();
        canvas.begin(false);
        unsafe { canvas.context.EndDraw(None, None).unwrap() };
        let [blue, green, red, _] = DARK.background.to_le_bytes().map(|b| b as f32);
        assert_eq!(read(&canvas, DXGI_FORMAT_B8G8R8A8_UNORM)[..3], [blue, green, red]);
    }

    /// The matrix must put every pixel where the `image` crate's own orientation code puts it.
    #[test]
    fn turns_match_exif() {
        let (w, h) = (3u32, 2u32);
        let source = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8, y as u8, 0, 255]));
        for o in
            [NoTransforms, Rotate90, Rotate180, Rotate270, FlipHorizontal, FlipVertical, Rotate90FlipH, Rotate270FlipH]
        {
            let mut want = image::DynamicImage::ImageRgba8(source.clone());
            want.apply_orientation(o);
            let want = want.into_rgba8();
            let place = Placement { width: w as f32, height: h as f32, turn: o.into(), left: 0.0, top: 0.0 };
            let m = place.matrix();
            for (x, y, pixel) in source.enumerate_pixels() {
                let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                let (tx, ty) = (cx * m.m11 + cy * m.m21 + m.m31, cx * m.m12 + cy * m.m22 + m.m32);
                assert_eq!(want.get_pixel(tx as u32, ty as u32), pixel, "{o:?} at {x},{y}");
            }
        }
    }
}
