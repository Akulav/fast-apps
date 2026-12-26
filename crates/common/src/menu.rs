//! Right-click menus. Windows opens, places and closes them and handles the keyboard; every line is painted here, in
//! the colours of the app and with a symbol.

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::theme::Theme;

/// One line of a right-click menu. Without a name it is a separator.
pub struct Item<T> {
    /// What follows a tab stands on the right: the keys that do the same.
    pub name: String,
    /// A character of Windows' symbol font.
    pub symbol: &'static str,
    pub enabled: bool,
    pub value: Option<T>,
}

impl<T> Item<T> {
    pub fn new(name: impl Into<String>, value: T) -> Self {
        Item { name: name.into(), symbol: "", enabled: true, value: Some(value) }
    }
    pub fn symbol(mut self, symbol: &'static str) -> Self {
        self.symbol = symbol;
        self
    }
    pub fn when(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    /// Only to read.
    pub fn info(name: impl Into<String>) -> Self {
        Item { name: name.into(), symbol: "", enabled: false, value: None }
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
    if !matches!(message, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
        return None;
    }
    HOOK.with_borrow(|h| h.as_ref()?(message, w, l))
}

struct Line {
    name: Vec<u16>,
    keys: Vec<u16>,
    symbol: Vec<u16>,
}

/// The colours of Windows 11's own menus.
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

const DARK: Colours = Colours {
    behind: 0x2c2c2c,
    hot: 0x3a3a3a,
    line: 0x424242,
    edge: 0x454545,
    text: 0xffffff,
    dim: 0xc5c5c5,
    faint: 0x7a7a7a,
};
const LIGHT: Colours = Colours {
    behind: 0xf9f9f9,
    hot: 0xededed,
    line: 0xe0e0e0,
    edge: 0xd0d0d0,
    text: 0x1b1b1b,
    dim: 0x5d5d5d,
    faint: 0xa0a0a0,
};

/// Round corners and a thin edge, as Windows 11 gives its own menus. Older ones refuse, and nothing happens.
fn shape(menu: HWND, edge: u32) {
    let (corners, edge) = (DWMWCP_ROUND, colour(edge));
    unsafe {
        let _ = DwmSetWindowAttribute(menu, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const corners).cast(), 4);
        let _ = DwmSetWindowAttribute(menu, DWMWA_BORDER_COLOR, (&raw const edge).cast(), 4);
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
            Line { name: wide(&name.replace("&&", "&")), keys: wide(keys), symbol: wide(item.symbol) }
        });
        let theme = Theme::current();
        Look {
            lines: lines.collect(),
            theme,
            colours: if theme.dark { DARK } else { LIGHT },
            d,
            font: font(13.0, w!("Segoe UI")),
            symbols: font(15.0, w!("Segoe MDL2 Assets")),
            indent: if items.iter().any(|i| !i.symbol.is_empty()) { (28.0 * d) as i32 } else { 0 },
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
            if item.itemData == 0 {
                shape(WindowFromDC(item.hDC), t.edge);
            }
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
                    round(dc, inner, 4.0 * self.d, t.hot, t.behind);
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
                write(&line.symbol, self.symbols, symbol, if grey { t.faint } else { t.text }, DT_CENTER);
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
            _ => return None,
        }
        Some(LRESULT(1))
    }
}

/// Shows a menu at the mouse and waits for a choice. Only from `Cx::later`.
pub fn menu<T>(hwnd: HWND, items: Vec<Item<T>>) -> Option<T> {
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
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let hook = move |message, w, l| look.message(message, w, l);
        let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON;
        let chosen = with_hook(Box::new(hook), || TrackPopupMenu(menu, flags, at.x, at.y, None, hwnd, None).0 as usize);
        let _ = DestroyMenu(menu);
        let _ = DeleteObject(behind.into());
        items.into_iter().nth(chosen.checked_sub(1)?)?.value
    }
}
