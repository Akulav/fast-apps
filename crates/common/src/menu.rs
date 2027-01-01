//! Right-click menus. Windows opens, places and closes them and handles the keyboard; every line is painted here, in
//! the colours of the app and with a symbol.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::theme::Theme;

/// A small picture for a line, such as a program's icon.
pub struct Picture {
    icon: HICON,
    /// How light it is, from 0 to 1. Many icons are white alone, made for a dark taskbar.
    light: f32,
}

/// How light a few pixels are together, each by how much of it can be seen. They are multiplied with that already.
fn lightness(bgra: &[u8]) -> f32 {
    let (light, seen) = bgra.as_chunks::<4>().0.iter().fold((0.0, 0.0), |(light, seen), p| {
        let [b, g, r, a] = p.map(|v| v as f32);
        (light + 0.2 * r + 0.7 * g + 0.1 * b, seen + a)
    });
    if seen > 0.0 { light / seen } else { 0.5 }
}

impl Picture {
    pub fn from_png(data: &[u8]) -> Option<Self> {
        if !data.starts_with(b"\x89PNG") {
            return None;
        }
        unsafe { CreateIconFromResourceEx(data, true, 0x30000, 0, 0, LR_DEFAULTCOLOR) }.ok().map(|icon| {
            let light = crate::shell::icon_pixels(icon).map_or(0.5, |p| lightness(&p.2));
            Picture { icon, light }
        })
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        let _ = unsafe { DestroyIcon(self.icon) };
    }
}

/// One line of a right-click menu. Without a name it is a separator.
pub struct Item<T> {
    /// What follows a tab stands on the right: the keys that do the same.
    pub name: String,
    /// A character of Windows' symbol font.
    pub symbol: &'static str,
    /// Shown instead of the symbol.
    pub picture: Option<Rc<Picture>>,
    pub enabled: bool,
    pub value: Option<T>,
}

impl<T> Item<T> {
    pub fn new(name: impl Into<String>, value: T) -> Self {
        Item { name: name.into(), symbol: "", picture: None, enabled: true, value: Some(value) }
    }
    pub fn symbol(mut self, symbol: &'static str) -> Self {
        self.symbol = symbol;
        self
    }
    pub fn picture(mut self, picture: Option<Picture>) -> Self {
        self.picture = picture.map(Rc::new);
        self
    }
    pub fn when(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    /// Only to read.
    pub fn info(name: impl Into<String>) -> Self {
        Item { name: name.into(), symbol: "", picture: None, enabled: false, value: None }
    }
    pub fn line() -> Self {
        Item::info("")
    }
}

/// What gets the messages of the menu that is open.
type Hook = Box<dyn Fn(u32, WPARAM, LPARAM) -> Option<LRESULT>>;
thread_local! { static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) }; }

/// Explorer's own right-click menu fills its submenus and draws its symbols when the window tells it to.
pub fn with_hook<R>(hook: Hook, show: impl FnOnce() -> R) -> R {
    HOOK.set(Some(hook));
    let result = show();
    HOOK.set(None);
    result
}

/// For the window procedure: messages that belong to the open menu.
pub fn message(message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    let known = [WM_INITMENUPOPUP, WM_DRAWITEM, WM_MEASUREITEM, WM_MENUCHAR, WM_ENTERIDLE, WM_MENURBUTTONUP];
    if !known.contains(&message) {
        return None;
    }
    HOOK.with_borrow(|h| h.as_ref()?(message, w, l))
}

struct Line {
    name: Vec<u16>,
    keys: Vec<u16>,
    symbol: Vec<u16>,
    picture: Option<Rc<Picture>>,
}

/// Made from those of the theme.
#[derive(Clone, Copy, Debug)]
struct Colours {
    behind: u32,
    /// Behind the line the mouse is on.
    hot: u32,
    line: u32,
    edge: u32,
    text: u32,
    dim: u32,
    faint: u32,
}

impl Colours {
    fn of(t: &Theme) -> Self {
        let behind = t.surface;
        Colours {
            behind,
            hot: t.raised,
            line: t.line,
            edge: mix(behind, t.text, 0.14),
            text: t.text,
            dim: t.dim,
            faint: mix(behind, t.dim, 0.65),
        }
    }
}

/// How round a menu is, and the line the mouse is on in it, at 96 dpi.
const ROUND: f32 = 14.0;
const ROUND_LINE: f32 = 9.0;
/// Room for the shadow, and how far it falls.
const SHADOW: f32 = 18.0;
const FALLS: f32 = 4.0;

/// The small round corners and the thin edge that Windows 11 gives its own menus. Older ones refuse, and nothing happens.
fn shape(menu: HWND, edge: u32) {
    let (corners, edge) = (DWMWCP_ROUND, colour(edge));
    unsafe {
        let _ = DwmSetWindowAttribute(menu, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const corners).cast(), 4);
        let _ = DwmSetWindowAttribute(menu, DWMWA_BORDER_COLOR, (&raw const edge).cast(), 4);
    }
}

/// How far a point is outside a box with round corners that starts at 0, 0. Inside it is less than nothing.
fn away(x: f32, y: f32, size: (f32, f32), radius: f32) -> f32 {
    let (x, y) = ((x - size.0 / 2.0).abs() - size.0 / 2.0 + radius, (y - size.1 / 2.0).abs() - size.1 / 2.0 + radius);
    x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - radius
}

/// The rounder box behind a menu with its edge and shadow, as pixels with their transparency, and its size.
fn paint_behind(menu: (i32, i32), d: f32, t: &Colours, shadow: f32) -> (i32, i32, Vec<u32>) {
    let room = (SHADOW * d).round();
    let (w, h) = (menu.0 + 2 * room as i32, menu.1 + 2 * room as i32);
    let (size, radius, edge) = ((menu.0 as f32, menu.1 as f32), ROUND * d, d.round().max(1.0));
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let (x, y) = (x as f32 + 0.5 - room, y as f32 + 0.5 - room);
            let far = away(x, y, size, radius);
            let part = (0.5 - far).clamp(0.0, 1.0);
            let dark = if part < 1.0 {
                let falls = FALLS * d;
                let near = (1.0 - (away(x, y - falls, size, radius) + falls) / room).clamp(0.0, 1.0);
                shadow * near * near * (1.0 - part)
            } else {
                0.0
            };
            let rgb = mix(t.edge, t.behind, (0.5 - far - edge).clamp(0.0, 1.0));
            let one = |shift: u32| (((rgb >> shift & 255) as f32 * part).round() as u32) << shift;
            pixels.push((((part + dark) * 255.0).round() as u32) << 24 | one(16) | one(8) | one(0));
        }
    }
    (w, h, pixels)
}

/// Windows can't make its menus rounder, only cut them, which leaves rough corners. So the menu is cut a little smaller,
/// and this window right behind it shows the smooth edge and the shadow. Clicks go through it.
struct Behind {
    window: HWND,
    menu: HWND,
}

impl Behind {
    fn new(menu: HWND, look: &Look) -> Option<Behind> {
        unsafe {
            let mut area = RECT::default();
            GetWindowRect(menu, &mut area).ok()?;
            let (w, h) = (area.right - area.left, area.bottom - area.top);
            if !(1..8192).contains(&w) || !(1..8192).contains(&h) {
                return None;
            }
            let shadow = if look.theme.dark { 0.45 } else { 0.22 };
            let (width, height, pixels) = paint_behind((w, h), look.d, &look.colours, shadow);

            let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
            let window =
                CreateWindowExW(style, w!("Static"), None, WS_POPUP, 0, 0, 0, 0, None, None, None, None).ok()?;
            let behind = Behind { window, menu };

            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height, // from the top
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            if !bits.is_null() {
                // it was made with this many pixels
                std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());
            }
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, bitmap.into());
            let room = (SHADOW * look.d).round() as i32;
            let (at, size) = (POINT { x: area.left - room, y: area.top - room }, SIZE { cx: width, cy: height });
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..Default::default()
            };
            let (from, none) = (POINT::default(), COLORREF(0));
            let shown = UpdateLayeredWindow(
                window,
                None,
                Some(&at),
                Some(&size),
                Some(dc),
                Some(&from),
                none,
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
            let _ = DeleteObject(bitmap.into());
            shown.ok()?;
            SetWindowPos(window, Some(menu), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW)
                .ok()?;

            // inside the edge, so that its rough corners lie on the same colour
            let (edge, round) = (look.d.round().max(1.0) as i32, (2.0 * ROUND * look.d) as i32);
            let inner = CreateRoundRectRgn(edge, edge, w - edge + 1, h - edge + 1, round, round);
            if SetWindowRgn(menu, Some(inner), true) == 0 {
                let _ = DeleteObject(inner.into()); // otherwise it is Windows' now
                return None;
            }
            Some(behind)
        }
    }
}

impl Behind {
    /// Windows lays a hard shadow of its own under a menu, in a window right behind it.
    fn hide_old_shadow(&self) {
        let mut window = self.window;
        for _ in 0..3 {
            let Ok(next) = (unsafe { GetWindow(window, GW_HWNDNEXT) }) else { return };
            let mut name = [0u16; 16];
            let length = unsafe { GetClassNameW(next, &mut name) }.max(0) as usize;
            let ours = unsafe { GetWindowThreadProcessId(next, None) == GetWindowThreadProcessId(self.window, None) };
            if ours && String::from_utf16_lossy(&name[..length]) == "SysShadow" {
                let _ = unsafe { ShowWindow(next, SW_HIDE) };
                return;
            }
            window = next;
        }
    }
}

impl Drop for Behind {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.window);
            // Windows may use the same window for the next menu
            if IsWindow(Some(self.menu)).as_bool() {
                SetWindowRgn(self.menu, None, false);
            }
        }
    }
}

struct Look {
    lines: Vec<Line>,
    theme: Theme,
    colours: Colours,
    d: f32,
    font: HFONT,
    symbols: HFONT,
    /// Room for the symbols, if there are any.
    indent: i32,
    behind: RefCell<Option<Behind>>,
    shaped: Cell<bool>,
}

impl Drop for Look {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.font.into());
            let _ = DeleteObject(self.symbols.into());
        }
    }
}

fn colour(rgb: u32) -> COLORREF {
    COLORREF((rgb & 0xff) << 16 | rgb & 0xff00 | rgb >> 16)
}

fn mix(a: u32, b: u32, part: f32) -> u32 {
    let one = |shift: u32| {
        let (a, b) = ((a >> shift & 255) as f32, (b >> shift & 255) as f32);
        ((a + (b - a) * part).round() as u32) << shift
    };
    one(16) | one(8) | one(0)
}

fn fill(dc: HDC, area: RECT, rgb: u32) {
    unsafe {
        let brush = CreateSolidBrush(colour(rgb));
        FillRect(dc, &area, brush);
        let _ = DeleteObject(brush.into());
    }
}

/// A box with smooth round corners, which GDI can't draw.
fn round(dc: HDC, area: RECT, radius: f32, rgb: u32, behind: u32) {
    fill(dc, area, rgb);
    let size = radius.ceil() as i32;
    for y in 0..size {
        for x in 0..size {
            let away = (radius - x as f32 - 0.5).hypot(radius - y as f32 - 0.5);
            let outside = (away - radius + 0.5).clamp(0.0, 1.0);
            if outside > 0.0 {
                let c = colour(mix(rgb, behind, outside));
                for px in [area.left + x, area.right - 1 - x] {
                    for py in [area.top + y, area.bottom - 1 - y] {
                        let _ = unsafe { SetPixelV(dc, px, py, c) };
                    }
                }
            }
        }
    }
}

impl Look {
    fn new<T>(hwnd: HWND, items: &[Item<T>]) -> Self {
        let d = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
        let font = |size: f32, family: PCWSTR| unsafe {
            let (weight, quality) = (FW_NORMAL.0 as i32, CLEARTYPE_QUALITY);
            let height = -(size * d).round() as i32;
            let (set, precision, clip) = (DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS);
            CreateFontW(height, 0, 0, 0, weight, 0, 0, 0, set, precision, clip, quality, 0, family)
        };
        let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let lines = items.iter().map(|item| {
            let (name, keys) = item.name.split_once('\t').unwrap_or((&item.name, ""));
            Line {
                name: wide(&name.replace("&&", "&")),
                keys: wide(keys),
                symbol: wide(item.symbol),
                picture: item.picture.clone(),
            }
        });
        let theme = Theme::current();
        Look {
            lines: lines.collect(),
            theme,
            colours: Colours::of(&theme),
            d,
            font: font(13.0, w!("Segoe UI")),
            symbols: font(15.0, w!("Segoe MDL2 Assets")),
            indent: if items.iter().any(|i| !i.symbol.is_empty() || i.picture.is_some()) {
                (28.0 * d) as i32
            } else {
                0
            },
            behind: RefCell::new(None),
            shaped: Cell::new(false),
        }
    }

    fn px(&self, size: f32) -> i32 {
        (size * self.d).round() as i32
    }

    fn width(&self, text: &[u16]) -> i32 {
        unsafe {
            let dc = GetDC(None);
            let old = SelectObject(dc, self.font.into());
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(dc, text, &mut size);
            SelectObject(dc, old);
            ReleaseDC(None, dc);
            size.cx
        }
    }

    fn measure(&self, m: &mut MEASUREITEMSTRUCT) {
        let Some(line) = self.lines.get(m.itemData) else { return };
        if line.name.is_empty() {
            (m.itemWidth, m.itemHeight) = (1, self.px(9.0) as u32);
            return;
        }
        let keys = if line.keys.is_empty() { 0 } else { self.width(&line.keys) + self.px(32.0) };
        // a very long file name is cut
        let name = self.width(&line.name).min(self.px(340.0));
        let width = (name + keys + self.indent + self.px(32.0)).max(self.px(200.0));
        (m.itemWidth, m.itemHeight) = (width as u32, self.px(32.0) as u32);
    }

    fn draw(&self, item: &DRAWITEMSTRUCT) {
        let Some(line) = self.lines.get(item.itemData) else { return };
        let (at, t) = (item.rcItem, &self.colours);
        let (width, height) = (at.right - at.left, at.bottom - at.top);
        let area = RECT { left: 0, top: 0, right: width, bottom: height };
        unsafe {
            self.shape(WindowFromDC(item.hDC));
            // first in memory, so that nothing flickers
            let dc = CreateCompatibleDC(Some(item.hDC));
            let bitmap = CreateCompatibleBitmap(item.hDC, width, height);
            let old = SelectObject(dc, bitmap.into());
            fill(dc, area, t.behind);
            if line.name.is_empty() {
                let y = height / 2;
                let edge = self.px(10.0);
                fill(dc, RECT { left: edge, top: y, right: width - edge, bottom: y + self.px(1.0).max(1) }, t.line);
            } else {
                let grey = item.itemState.0 & ODS_GRAYED.0 != 0;
                if item.itemState.0 & ODS_SELECTED.0 != 0 && !grey {
                    let (x, y) = (self.px(4.0), self.px(1.0));
                    let inner = RECT { left: x, top: y, right: width - x, bottom: height - y };
                    round(dc, inner, ROUND_LINE * self.d, t.hot, t.behind);
                }
                SetBkMode(dc, TRANSPARENT);
                let flags = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;
                let write = |text: &[u16], font: HFONT, mut area: RECT, rgb: u32, more: DRAW_TEXT_FORMAT| {
                    if text.is_empty() {
                        return; // Windows would read where nothing is
                    }
                    let old = SelectObject(dc, font.into());
                    SetTextColor(dc, colour(rgb));
                    DrawTextW(dc, &mut text.to_vec(), &mut area, flags | more);
                    SelectObject(dc, old);
                };
                let left = self.px(14.0);
                let symbol = RECT { left, right: left + self.px(18.0), ..area };
                if let Some(picture) = &line.picture {
                    let hidden = if self.theme.dark { picture.light < 0.2 } else { picture.light > 0.8 };
                    let side = self.px(if hidden { 14.0 } else { 16.0 });
                    let (x, y) = (left + (self.px(18.0) - side) / 2, (height - side) / 2);
                    if hidden {
                        // on a small box of the other kind, or it could hardly be seen
                        let more = self.px(3.0);
                        let tile =
                            RECT { left: x - more, top: y - more, right: x + side + more, bottom: y + side + more };
                        let under = if item.itemState.0 & ODS_SELECTED.0 != 0 && !grey { t.hot } else { t.behind };
                        round(dc, tile, 5.0 * self.d, mix(t.behind, t.text, 0.75), under);
                    }
                    let _ = DrawIconEx(dc, x, y, picture.icon, side, side, 0, None, DI_NORMAL);
                } else {
                    write(&line.symbol, self.symbols, symbol, if grey { t.faint } else { t.text }, DT_CENTER);
                }
                let keys = RECT { right: width - self.px(16.0), ..area };
                write(&line.keys, self.font, keys, if grey { t.faint } else { t.dim }, DT_RIGHT);
                let taken = if line.keys.is_empty() { 0 } else { self.width(&line.keys) + self.px(12.0) };
                let name = RECT { left: left + self.indent, right: keys.right - taken, ..area };
                // a line that is only to read, like a file's size, must stay readable
                let ink = if !grey {
                    t.text
                } else if line.symbol.is_empty() {
                    t.dim
                } else {
                    t.faint
                };
                write(&line.name, self.font, name, ink, DT_END_ELLIPSIS);
            }
            let _ = BitBlt(item.hDC, at.left, at.top, width, height, Some(dc), 0, 0, SRCCOPY);
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
        }
    }

    /// Once, as soon as the menu's window is known.
    fn shape(&self, menu: HWND) {
        if menu.is_invalid() || self.shaped.replace(true) {
            return;
        }
        let behind = Behind::new(menu, self);
        if behind.is_none() {
            shape(menu, self.colours.edge);
        }
        self.behind.replace(behind);
    }

    /// The line a typed letter means, and if it is the only one with it.
    fn letter(&self, menu: HMENU, letter: char) -> Option<(usize, bool)> {
        let first = |l: &Line| char::decode_utf16(l.name.iter().copied()).next()?.ok()?.to_lowercase().next();
        let state = |i: usize| unsafe { GetMenuState(menu, i as u32, MF_BYPOSITION) };
        let letter = letter.to_lowercase().next();
        let fits = |i: &usize| first(&self.lines[*i]) == letter && state(*i) & MF_GRAYED.0 == 0;
        let all: Vec<usize> = (0..self.lines.len()).filter(fits).collect();
        let now = (0..self.lines.len()).find(|i| state(*i) & MF_HILITE.0 != 0);
        let next = all.iter().find(|i| now.is_some_and(|n| **i > n)).or(all.first())?;
        Some((*next, all.len() == 1))
    }

    fn message(&self, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match message {
            WM_MEASUREITEM => {
                let m = unsafe { &mut *(l.0 as *mut MEASUREITEMSTRUCT) };
                (m.CtlType == ODT_MENU).then(|| self.measure(m))?;
            }
            WM_DRAWITEM => {
                let item = unsafe { &*(l.0 as *const DRAWITEMSTRUCT) };
                (item.CtlType == ODT_MENU).then(|| self.draw(item))?;
            }
            WM_MENUCHAR => {
                let (at, only) = self.letter(HMENU(l.0 as _), char::from_u32(w.0 as u32 & 0xffff)?)?;
                let what = if only { MNC_EXECUTE } else { MNC_SELECT };
                return Some(LRESULT((what << 16) as isize | at as isize));
            }
            // the menu is open and waits
            WM_ENTERIDLE if w.0 == MSGF_MENU as usize => {
                self.shape(HWND(l.0 as _));
                if let Some(behind) = &*self.behind.borrow() {
                    behind.hide_old_shadow();
                }
                return Some(LRESULT(0));
            }
            _ => return None,
        }
        Some(LRESULT(1))
    }
}

/// Shows a menu at the mouse and waits for a choice. Only from `Cx::later`.
pub fn menu<T>(hwnd: HWND, items: Vec<Item<T>>) -> Option<T> {
    let mut at = POINT::default();
    let _ = unsafe { GetCursorPos(&mut at) };
    menu_at(hwnd, items, at)
}

/// The same at another place on the screen.
pub fn menu_at<T>(hwnd: HWND, items: Vec<Item<T>>, at: POINT) -> Option<T> {
    open(hwnd, items, at, false).map(|chosen| chosen.0)
}

/// The same, where the right button means something else: true if that one was used.
pub fn menu_either<T>(hwnd: HWND, items: Vec<Item<T>>, at: POINT) -> Option<(T, bool)> {
    open(hwnd, items, at, true)
}

fn open<T>(hwnd: HWND, items: Vec<Item<T>>, at: POINT, either: bool) -> Option<(T, bool)> {
    let look = Rc::new(Look::new(hwnd, &items));
    look.theme.apply_to_menus(); // its frame
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let behind = CreateSolidBrush(colour(look.colours.behind));
        let info = MENUINFO {
            cbSize: size_of::<MENUINFO>() as u32,
            fMask: MIM_BACKGROUND | MIM_STYLE,
            dwStyle: MNS_NOCHECK,
            hbrBack: behind,
            ..Default::default()
        };
        let _ = SetMenuInfo(menu, &info);
        for (i, item) in items.iter().enumerate() {
            // the text is for screen readers
            let text = HSTRING::from(&item.name);
            let separator = if item.name.is_empty() { MFT_SEPARATOR } else { Default::default() };
            let info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_DATA | MIIM_STRING,
                fType: MFT_OWNERDRAW | separator,
                fState: if item.enabled { MFS_ENABLED } else { MFS_DISABLED },
                wID: i as u32 + 1,
                dwItemData: i,
                dwTypeData: PWSTR(text.as_ptr() as _),
                cch: text.len() as u32,
                ..Default::default()
            };
            let _ = InsertMenuItemW(menu, i as u32, true, &info);
        }
        let right = Rc::new(Cell::new(None));
        let pressed = right.clone();
        let hook = move |message, w: WPARAM, l| {
            if message == WM_MENURBUTTONUP {
                pressed.set(Some(w.0));
                let _ = EndMenu();
                return Some(LRESULT(0));
            }
            look.message(message, w, l)
        };
        // at once, and drawn right into its window. Windows tells of the right button only if it doesn't choose.
        let button = if either { TPM_LEFTBUTTON } else { TPM_RIGHTBUTTON };
        let flags = TPM_RETURNCMD | button | TPM_NOANIMATION;
        let chosen = with_hook(Box::new(hook), || TrackPopupMenu(menu, flags, at.x, at.y, None, hwnd, None).0 as usize);
        let _ = DestroyMenu(menu);
        let _ = DeleteObject(behind.into());
        let at = right.get().or(chosen.checked_sub(1))?;
        items.into_iter().nth(at)?.value.map(|value| (value, right.get().is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_light_an_icon_is() {
        assert!(lightness(&[255, 255, 255, 255, 0, 0, 0, 0]) > 0.99, "what can't be seen doesn't count");
        assert!(lightness(&[128, 128, 128, 128]) > 0.99, "half transparent white is white");
        assert!(lightness(&[0, 0, 0, 255]) < 0.01);
        assert_eq!(lightness(&[0; 4]), 0.5);
    }

    /// Draws a line as Windows asks for it.
    #[test]
    fn a_line_with_a_picture() {
        let png = include_bytes!("../../../assets/icons/fast-files.png");
        assert!(Picture::from_png(b"no picture").is_none() && Picture::from_png(&png[..20]).is_none());
        let items = [Item::new("Fast Files", 1).picture(Picture::from_png(png)), Item::new("Another", 2)];
        let look = Look::new(HWND::default(), &items);
        let (w, h) = (look.px(200.0), look.px(32.0));
        let count = |line: usize| unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(dc, bitmap.into());
            let area = RECT { left: 0, top: 0, right: w, bottom: h };
            look.draw(&DRAWITEMSTRUCT { itemData: line, hDC: dc, rcItem: area, ..Default::default() });
            let behind = colour(look.colours.behind);
            let room = (0..look.indent + look.px(8.0)).flat_map(|x| (0..h).map(move |y| (x, y)));
            let count = room.filter(|(x, y)| GetPixel(dc, *x, *y) != behind).count();
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            count
        };
        assert!(look.indent > 0 && count(0) > 100, "the picture is there");
        assert_eq!(count(1), 0, "the room for it stays free");
    }

    #[test]
    fn behind_a_menu() {
        let colours = Colours::of(&crate::theme::DARK);
        for d in [1.0, 1.25, 2.0] {
            let (w, h, pixels) = paint_behind((200, 120), d, &colours, 0.45);
            assert_eq!(pixels.len(), (w * h) as usize);
            let at = |x: i32, y: i32| pixels[(y * w + x) as usize];
            let room = (SHADOW * d).round() as i32;
            // the menu's colour in the middle and its edge around it
            assert_eq!(at(w / 2, h / 2), 0xff00_0000 | colours.behind);
            assert_eq!(at(w / 2, room), 0xff00_0000 | colours.edge);
            // the shadow ends before the window does
            for x in 0..w {
                assert!(at(x, 0) >> 24 <= 2 && at(x, h - 1) >> 24 <= 2);
            }
            // the corner is round, and no colour is brighter than its transparency allows
            assert!(at(room, room) >> 24 < 128);
            assert!(pixels.iter().all(|p| (0..3).all(|i| p >> (8 * i) & 255 <= p >> 24)));
        }
    }
}
