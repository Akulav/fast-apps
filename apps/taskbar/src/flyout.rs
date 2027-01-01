//! The icons of other programs, above the arrow: only the icons, and the name of the one the mouse is on.

use std::cell::{Cell, RefCell};

use fast_common::canvas::{self, CONTROL, Canvas, Image, PANEL, Rect, inset, rect};
use fast_common::shell;
use fast_common::theme::Theme;
use fast_common::window;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

use crate::tip;
use crate::tray::{Choice, Icon};

/// An icon with the room around it, the icon itself, and the edge, at 96 dpi.
const CELL: f32 = 44.0;
const SIDE: f32 = 22.0;
const PAD: f32 = 8.0;
const SHADOW: f32 = 18.0;
/// How many are next to each other at most.
const WIDE: usize = 6;
const TIP: usize = 1;

struct Flyout {
    canvas: Canvas,
    icons: Vec<(Icon, Option<(Image, f32)>)>,
    hot: Option<usize>,
    held: Option<usize>,
    done: Option<Choice>,
}

thread_local! {
    static OPEN: RefCell<Option<Flyout>> = const { RefCell::new(None) };
    static WINDOW: Cell<isize> = const { Cell::new(0) };
}

/// None while it is busy or closed already.
fn with<R>(f: impl FnOnce(&mut Flyout) -> R) -> Option<R> {
    OPEN.with(|o| o.try_borrow_mut().ok()?.as_mut().map(f))
}

/// How many are next to each other, and how many rows that makes: never a last row with one alone if it can be helped.
fn grid(count: usize) -> (usize, usize) {
    let rows = count.div_ceil(WIDE).max(1);
    (count.div_ceil(rows).max(1), rows)
}

/// How light an icon is, from 0 to 1, by how much of it can be seen. Many are white alone, made for a dark taskbar.
fn lightness(bgra: &[u8]) -> f32 {
    let (light, seen) = bgra.as_chunks::<4>().0.iter().fold((0.0, 0.0), |(light, seen), p| {
        let [b, g, r, a] = p.map(|v| v as f32);
        (light + 0.2 * r + 0.7 * g + 0.1 * b, seen + a)
    });
    if seen > 0.0 { light / seen } else { 0.5 }
}

impl Flyout {
    fn cell(&self, at: usize) -> Rect {
        let (d, wide) = (self.canvas.dpi, grid(self.icons.len()).0);
        let from = (SHADOW + PAD) * d;
        let (x, y) = (from + (at % wide) as f32 * CELL * d, from + (at / wide) as f32 * CELL * d);
        rect(x, y, x + CELL * d, y + CELL * d)
    }

    fn at(&self, l: LPARAM) -> Option<usize> {
        let (x, y) = (l.0 as i16 as f32, (l.0 >> 16) as i16 as f32);
        (0..self.icons.len()).find(|i| canvas::inside(&self.cell(*i), x, y))
    }

    fn paint(&self) -> Result<()> {
        let c = &self.canvas;
        c.begin(c.theme.background);
        self.draw()?;
        c.end()
    }

    fn draw(&self) -> Result<()> {
        let (c, t) = (&self.canvas, self.canvas.theme);
        let d = c.dpi;
        let panel = inset(rect(0.0, 0.0, c.width, c.height), (SHADOW * d).round());
        c.shadow(panel, PANEL);
        c.panel(panel, PANEL);
        for (at, (icon, image)) in self.icons.iter().enumerate() {
            let cell = self.cell(at);
            let hot = c.fade("icon", cell, self.hot == Some(at));
            let held = c.fade("held", cell, self.held == Some(at));
            c.round_box(inset(cell, 2.0 * d), CONTROL, t.text, 0.1 * hot);
            let (x, y) = ((cell.left + cell.right) / 2.0, (cell.top + cell.bottom) / 2.0);
            let half = SIDE / 2.0 * d * (1.0 + 0.1 * hot - 0.16 * held);
            let place = |half: f32| rect(x - half, y - half, x + half, y + half);
            match image {
                Some((image, light)) => {
                    // one that could hardly be seen stands on a small box of the other kind
                    let hidden = if t.dark { *light < 0.2 } else { *light > 0.8 };
                    if hidden {
                        c.round_box(place(half * 1.2), 7.0, t.text, 0.72);
                    }
                    c.draw_image(image, place(if hidden { half * 0.85 } else { half }), 1.0);
                }
                None => c.symbol(if icon.more { "\u{E70E}" } else { "\u{ECAA}" }, cell, 16.0, t.text)?,
            }
        }
        Ok(())
    }
}

/// True if it was open. Only from `Cx::later`, or from the bar's own thread.
pub fn close() -> bool {
    let window = WINDOW.get();
    window != 0 && with(|f| f.done = f.done.or(Some(None))).is_some() && {
        let _ = unsafe { PostMessageW(Some(HWND(window as _)), WM_NULL, WPARAM(0), LPARAM(0)) };
        true
    }
}

/// Shows them above a point of the screen and waits for a choice: which one, and if it was the right button. Only from
/// `Cx::later`.
pub fn choose(bar: HWND, icons: Vec<Icon>, x: i32, bar_area: RECT) -> Choice {
    let window = match open(bar, icons, x, bar_area) {
        Ok(window) => window,
        Err(_) => return None,
    };
    WINDOW.set(window.0 as isize);
    let mut message = MSG::default();
    let mut choice = None;
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        if let Some(done) = with(|f| f.done).flatten() {
            choice = done;
            break;
        }
    }
    if message.message == WM_QUIT {
        unsafe { PostQuitMessage(0) }; // the bar ends: it has to hear of it too
    }
    WINDOW.set(0);
    tip::hide(bar);
    let _ = unsafe { ShowWindow(window, SW_HIDE) };
    OPEN.with(|o| o.take());
    let _ = unsafe { DestroyWindow(window) };
    choice
}

fn open(bar: HWND, icons: Vec<Icon>, x: i32, bar_area: RECT) -> Result<HWND> {
    let d = unsafe { GetDpiForWindow(bar) }.max(96) as f32 / 96.0;
    let (wide, rows) = grid(icons.len());
    let size = |count: usize| ((count as f32 * CELL + 2.0 * (PAD + SHADOW)) * d).round() as i32;
    let (w, h) = (size(wide), size(rows));
    let screen = fast_common::frost::screen(POINT { x, y: bar_area.top });
    let near = ((SHADOW - 8.0) * d) as i32; // so far from the edges
    let left = (x - w / 2).min(screen.right - w + near).max(screen.left - near);
    let above = bar_area.top > (screen.top + screen.bottom) / 2 || window::aside().is_some();
    let top = if above { bar_area.top - h + near } else { bar_area.bottom - near };
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: GetModuleHandleW(None)?.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("FastTaskbarIcons"),
            ..Default::default()
        };
        RegisterClassW(&class); // it stays, so the next time this does nothing
        let (name, style) = (class.lpszClassName, WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP);
        let words = w!("Icons of other programs");
        let window =
            CreateWindowExW(style, name, words, WS_POPUP, left, top, w, h, None, None, Some(class.hInstance), None)?;
        let canvas = canvas::device(false, true)
            .and_then(|device| Canvas::see_through(&device, window, (w as u32, h as u32), d, Theme::current()));
        let canvas = match canvas {
            Ok(canvas) => canvas,
            Err(e) => {
                let _ = DestroyWindow(window);
                return Err(e);
            }
        };
        let image = |icon: &Icon| {
            let (w, h, pixels) = shell::png_icon(icon.picture.as_deref()?)?;
            Some((canvas.image(w, h, &pixels).ok()?, lightness(&pixels)))
        };
        let icons = icons.into_iter().map(|icon| (image(&icon), icon)).map(|(image, icon)| (icon, image)).collect();
        let flyout = Flyout { canvas, icons, hot: None, held: None, done: None };
        let _ = flyout.paint();
        let _ = flyout.canvas.rise(if above { 14.0 } else { -14.0 });
        OPEN.with(|o| o.replace(Some(flyout)));
        if window::aside().is_some() {
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        } else {
            let _ = ShowWindow(window, SW_SHOW);
            window::to_front(window); // or a click next to it would not close it
        }
        Ok(window)
    }
}

fn hover(hwnd: HWND, hot: Option<usize>) {
    if with(|f| std::mem::replace(&mut f.hot, hot) != hot) == Some(true) {
        tip::hide(hwnd);
        unsafe {
            if hot.is_some() {
                SetTimer(Some(hwnd), TIP, 350, None);
            }
            redraw(hwnd);
        }
    }
}

unsafe fn redraw(hwnd: HWND) {
    let _ = unsafe { windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, false) };
}

fn key(hwnd: HWND, code: VIRTUAL_KEY) {
    let step = |by: isize| {
        let hot = with(|f| {
            let count = f.icons.len() as isize;
            Some(f.hot.map_or(0, |h| (h as isize + by).rem_euclid(count)) as usize)
        });
        hover(hwnd, hot.flatten());
    };
    let wide = with(|f| grid(f.icons.len()).0).unwrap_or(1) as isize;
    match code {
        VK_ESCAPE => drop(with(|f| f.done = Some(None))),
        VK_LEFT => step(-1),
        VK_RIGHT | VK_TAB => step(1),
        VK_UP => step(-wide),
        VK_DOWN => step(wide),
        VK_RETURN | VK_SPACE => drop(with(|f| f.done = f.hot.map(|h| Some((h, false))))),
        VK_APPS => drop(with(|f| f.done = f.hot.map(|h| Some((h, true))))),
        _ => {}
    }
}

extern "system" fn procedure(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            if with(|f| f.paint()).is_some_and(|p| p.is_err()) {
                with(|f| f.done = Some(None)); // the graphics are gone: another click opens it anew
            }
        }
        WM_MOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                ..Default::default()
            };
            let _ = unsafe { TrackMouseEvent(&mut track) };
            hover(hwnd, with(|f| f.at(l)).flatten());
        }
        WM_MOUSELEAVE => hover(hwnd, None),
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            with(|f| f.held = f.at(l));
            unsafe { redraw(hwnd) };
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            with(|f| {
                let held = f.held.take();
                if let Some(at) = f.at(l).filter(|at| held == Some(*at)) {
                    f.done = Some(Some((at, message == WM_RBUTTONUP)));
                }
            });
            unsafe { redraw(hwnd) };
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => key(hwnd, VIRTUAL_KEY(w.0 as u16)),
        WM_ACTIVATE if w.0 as u32 & 0xffff == WA_INACTIVE => {
            with(|f| f.done = f.done.or(Some(None)));
            // it may have been told directly, without a message that wakes the loop
            let _ = unsafe { PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0)) };
        }
        WM_CLOSE => drop(with(|f| f.done = Some(None))),
        WM_TIMER if w.0 == TIP => {
            let _ = unsafe { KillTimer(Some(hwnd), TIP) };
            let tip = with(|f| {
                let hot = f.hot?;
                let (cell, dark) = (f.cell(hot), f.canvas.theme.dark);
                Some((f.icons[hot].0.name.clone(), cell, dark))
            });
            let mut area = RECT::default();
            if let Some((name, cell, dark)) = tip.flatten()
                && unsafe { GetWindowRect(hwnd, &mut area) }.is_ok()
            {
                let x = area.left + ((cell.left + cell.right) / 2.0) as i32;
                tip::show(hwnd, &name, x, area.top + cell.top as i32 - 4, dark);
            }
        }
        _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows() {
        assert_eq!([1, 4, 6, 7, 8, 13, 40].map(grid), [(1, 1), (4, 1), (6, 1), (4, 2), (4, 2), (5, 3), (6, 7)]);
        assert!((1..=40).all(|n| grid(n).0 * grid(n).1 >= n && grid(n).0 <= WIDE));
    }

    #[test]
    fn how_light_an_icon_is() {
        assert!(lightness(&[255, 255, 255, 255, 0, 0, 0, 0]) > 0.99, "what can't be seen doesn't count");
        assert!(lightness(&[128, 128, 128, 128]) > 0.99, "half transparent white is white");
        assert!(lightness(&[0, 0, 0, 255]) < 0.01);
        assert_eq!(lightness(&[0; 4]), 0.5);
    }
}
