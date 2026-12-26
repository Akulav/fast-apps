//! A window without Windows' title bar, drawn by the app, and the loop that feeds it. The photo viewer has its own.
//!
//! Windows calls back into the window from inside many of its functions (menus, dialogs, moving the window). The app's
//! state is borrowed while it handles an event, so everything of that kind goes through `Cx::later`, which runs it
//! after the event.

use std::cell::{Cell, RefCell};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result};

use crate::canvas::{Canvas, Rect, inside, rect};
use crate::registry;
use crate::theme::{self, Theme};

const WM_WAKE: u32 = WM_APP;
/// How high the strip with the window's buttons is, at 96 dpi.
pub const TITLE: f32 = 40.0;
const BUTTON: f32 = 46.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    pub code: VIRTUAL_KEY,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Key {
    /// Ctrl and this letter or key, nothing else.
    pub fn ctrl(&self, code: VIRTUAL_KEY) -> bool {
        self.ctrl && !self.shift && !self.alt && self.code == code
    }
    pub fn plain(&self, code: VIRTUAL_KEY) -> bool {
        !self.ctrl && !self.shift && !self.alt && self.code == code
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

pub enum Event<M> {
    Key(Key),
    Char(char),
    Move(f32, f32),
    Leave,
    Down {
        button: Button,
        x: f32,
        y: f32,
        double: bool,
    },
    Up {
        button: Button,
        x: f32,
        y: f32,
    },
    /// Something took the mouse away while a button was held.
    Lost,
    /// Notches, positive away from the user.
    Wheel {
        by: f32,
        ctrl: bool,
    },
    Timer(usize),
    /// The window is in front again, or no longer.
    Active(bool),
    Message(M),
}

/// What an app is to its window.
pub trait App: 'static {
    type Message: Send + 'static;
    fn draw(&mut self, canvas: &Canvas) -> Result<()>;
    fn event(&mut self, event: Event<Self::Message>, cx: &Cx<Self::Message>);
    /// Can the window be dragged here? Asked for the strip at the top.
    fn draggable(&self, _x: f32, _y: f32) -> bool {
        true
    }
    /// The colour behind the window's own buttons.
    fn title_colour(&self, theme: &Theme) -> u32 {
        theme.background
    }
}

/// Sends messages to the app from any thread.
pub struct Poster<M> {
    send: Sender<M>,
    hwnd: isize,
}

impl<M> Clone for Poster<M> {
    fn clone(&self) -> Self {
        Poster { send: self.send.clone(), hwnd: self.hwnd }
    }
}

impl<M: Send + 'static> Poster<M> {
    /// False if the window is gone.
    pub fn post(&self, message: M) -> bool {
        let sent = self.send.send(message).is_ok();
        let hwnd = HWND(self.hwnd as _);
        sent && unsafe { PostMessageW(Some(hwnd), WM_WAKE, WPARAM(0), LPARAM(0)) }.is_ok()
    }

    /// Runs something slow on a thread of its own and posts what it returns.
    pub fn run(&self, work: impl FnOnce() -> M + Send + 'static) {
        let poster = self.clone();
        std::thread::spawn(move || poster.post(work()));
    }

    pub fn hwnd(&self) -> HWND {
        HWND(self.hwnd as _)
    }
}

type Later = Box<dyn FnOnce(HWND)>;

/// What an app can ask of its window while it handles an event.
pub struct Cx<M> {
    pub hwnd: HWND,
    pub poster: Poster<M>,
    later: RefCell<Vec<Later>>,
}

impl<M: Send + 'static> Cx<M> {
    pub fn redraw(&self) {
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    /// Runs after this event, when the app's state is free: for menus, dialogs and everything else that shows a window.
    pub fn later(&self, work: impl FnOnce(HWND) + 'static) {
        self.later.borrow_mut().push(Box::new(work));
    }

    /// `Event::Timer(id)` after a while, again and again until `stop_timer`.
    pub fn timer(&self, id: usize, milliseconds: u32) {
        unsafe { SetTimer(Some(self.hwnd), id, milliseconds, None) };
    }

    pub fn stop_timer(&self, id: usize) {
        let _ = unsafe { KillTimer(Some(self.hwnd), id) };
    }

    /// Mouse events come here even from outside of the window, until the button is up.
    pub fn capture(&self) {
        unsafe { SetCapture(self.hwnd) };
    }

    pub fn release(&self) {
        self.later(|_| {
            let _ = unsafe { ReleaseCapture() };
        });
    }

    pub fn title(&self, text: &str) {
        let text = HSTRING::from(text);
        self.later(move |hwnd| {
            let _ = unsafe { SetWindowTextW(hwnd, &text) };
        });
    }

    pub fn close(&self) {
        let _ = unsafe { PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

/// The app with its message type forgotten, for the window procedure.
trait Running {
    fn paint(&mut self);
    fn canvas(&mut self) -> &mut Canvas;
    fn handle(&mut self, event: Event<()>) -> Vec<Later>;
    fn messages(&mut self) -> Vec<Later>;
    fn draggable(&self, x: f32, y: f32) -> bool;
    fn cx_redraw(&self);
}

struct Window<A: App> {
    app: A,
    canvas: Canvas,
    cx: Cx<A::Message>,
    messages: Receiver<A::Message>,
    started: Instant,
}

// OVER and HELD: which of the window's own buttons is under the mouse (HTMINBUTTON, HTMAXBUTTON, HTCLOSE), and which is held.
thread_local! {
    static RUNNING: RefCell<Option<Box<dyn Running>>> = const { RefCell::new(None) };
    static OVER: Cell<u32> = const { Cell::new(0) };
    static HELD: Cell<u32> = const { Cell::new(0) };
    static ZOOMED: Cell<bool> = const { Cell::new(false) };
    static KEY: Cell<&'static str> = const { Cell::new("") };
    static SMALLEST: Cell<(i32, i32)> = const { Cell::new((0, 0)) };
}

/// What gets the messages of a menu that isn't ours, while it is open.
type MenuHook = Box<dyn Fn(u32, WPARAM, LPARAM) -> Option<LRESULT>>;
thread_local! { static MENU_HOOK: RefCell<Option<MenuHook>> = const { RefCell::new(None) }; }

/// Explorer's own right-click menu fills its submenus and draws its symbols when the window tells it to.
pub fn with_menu_hook<R>(hook: MenuHook, show: impl FnOnce() -> R) -> R {
    MENU_HOOK.set(Some(hook));
    let result = show();
    MENU_HOOK.set(None);
    result
}

fn with<R>(f: impl FnOnce(&mut dyn Running) -> R) -> Option<R> {
    RUNNING.with(|r| r.try_borrow_mut().ok()?.as_mut().map(|r| f(&mut **r)))
}

/// The boxes of the window's own buttons.
fn buttons(width: f32, d: f32) -> [(u32, Rect, &'static str); 3] {
    let at = |i: f32| rect(width - BUTTON * d * (i + 1.0), 0.0, width - BUTTON * d * i, (TITLE - 6.0) * d);
    let zoomed = if ZOOMED.get() { "\u{E923}" } else { "\u{E922}" };
    [(HTMINBUTTON, at(2.0), "\u{E921}"), (HTMAXBUTTON, at(1.0), zoomed), (HTCLOSE, at(0.0), "\u{E8BB}")]
}

/// How much of the title strip the window's buttons take, at 96 dpi.
pub const BUTTONS: f32 = BUTTON * 3.0;

impl<A: App> Window<A> {
    fn draw(&mut self) -> Result<()> {
        let c = &self.canvas;
        c.begin(c.theme.background);
        self.app.draw(c)?;
        let t = c.theme;
        for (code, area, symbol) in buttons(c.width, c.dpi) {
            c.fill(area, self.app.title_colour(&t), 1.0);
            let (hot, held) = (OVER.get() == code, HELD.get() == code);
            let ink = if hot && code == HTCLOSE {
                c.fill(area, 0xc42b1c, if held { 0.8 } else { 1.0 });
                0xffffff
            } else {
                if hot {
                    c.fill(area, t.raised, if held { 1.0 } else { 0.7 });
                }
                t.text
            };
            c.symbol(symbol, area, 10.0, ink)?;
        }
        c.end()
    }
}

impl<A: App> Running for Window<A> {
    fn paint(&mut self) {
        if let Err(e) = self.draw() {
            // The graphics driver was updated or crashed: everything on the card is gone, so start over.
            if self.started.elapsed() > Duration::from_secs(5)
                && let Ok(exe) = std::env::current_exe()
            {
                let _ = std::process::Command::new(exe).args(std::env::args_os().skip(1)).spawn();
            } else {
                fail(&e);
            }
            std::process::exit(1);
        }
    }

    fn canvas(&mut self) -> &mut Canvas {
        &mut self.canvas
    }

    fn handle(&mut self, event: Event<()>) -> Vec<Later> {
        let event = match event {
            Event::Key(k) => Event::Key(k),
            Event::Char(c) => Event::Char(c),
            Event::Move(x, y) => Event::Move(x, y),
            Event::Leave => Event::Leave,
            Event::Down { button, x, y, double } => Event::Down { button, x, y, double },
            Event::Up { button, x, y } => Event::Up { button, x, y },
            Event::Lost => Event::Lost,
            Event::Wheel { by, ctrl } => Event::Wheel { by, ctrl },
            Event::Timer(id) => Event::Timer(id),
            Event::Active(a) => Event::Active(a),
            Event::Message(()) => return Vec::new(),
        };
        self.app.event(event, &self.cx);
        self.cx.later.take()
    }

    fn messages(&mut self) -> Vec<Later> {
        while let Ok(message) = self.messages.try_recv() {
            self.app.event(Event::Message(message), &self.cx);
        }
        self.cx.later.take()
    }

    fn draggable(&self, x: f32, y: f32) -> bool {
        self.app.draggable(x, y)
    }

    fn cx_redraw(&self) {
        self.cx.redraw();
    }
}

fn dispatch(hwnd: HWND, event: Event<()>) {
    for work in with(|r| r.handle(event)).unwrap_or_default() {
        work(hwnd);
    }
}

fn redraw() {
    with(|r| r.cx_redraw());
}

fn down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0 as i32) < 0 }
}

/// Which part of the window a point is in, now that the title bar is ours.
fn hit_test(hwnd: HWND, x: i32, y: i32) -> u32 {
    let mut at = POINT { x, y };
    unsafe {
        let _ = ScreenToClient(hwnd, &mut at);
        let mut client = RECT::default();
        let _ = GetClientRect(hwnd, &mut client);
        let d = GetDpiForWindow(hwnd) as f32 / 96.0;
        let (x, y) = (at.x as f32, at.y as f32);
        if let Some((code, _, _)) = buttons(client.right as f32, d).into_iter().find(|b| inside(&b.1, x, y)) {
            return code;
        }
        if !IsZoomed(hwnd).as_bool() && y < 6.0 * d {
            return HTTOP;
        }
        let strip = y < TITLE * d;
        if strip && with(|r| r.draggable(x, y)).unwrap_or(false) { HTCAPTION } else { HTCLIENT }
    }
}

/// The window's buttons follow the mouse. True if one of them is meant.
fn over_button(code: u32) -> bool {
    let button = matches!(code, HTMINBUTTON | HTMAXBUTTON | HTCLOSE);
    let now = if button { code } else { 0 };
    if OVER.replace(now) != now {
        redraw();
    }
    button
}

extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let (lx, ly) = (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
    let (x, y) = (lx as f32, ly as f32);
    let high = (wparam.0 >> 16) as u16;
    let other = || unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    if message == theme::changed_message() || message == WM_SETTINGCHANGE {
        let now = Theme::current();
        if with(|r| std::mem::replace(&mut r.canvas().theme, now) != now) == Some(true) {
            now.apply(hwnd);
            redraw();
        }
        return other();
    }
    if matches!(message, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR)
        && let Some(done) = MENU_HOOK.with_borrow(|h| h.as_ref()?(message, wparam, lparam))
    {
        return done;
    }
    match message {
        WM_WAKE => {
            for work in with(|r| r.messages()).unwrap_or_default() {
                work(hwnd);
            }
        }
        WM_NCCALCSIZE if wparam.0 != 0 => unsafe {
            // everything Windows would take at the top belongs to us; the invisible borders at the sides stay
            let area = &mut *(lparam.0 as *mut RECT);
            let top = area.top;
            other();
            area.top = top;
            if IsZoomed(hwnd).as_bool() {
                let dpi = GetDpiForWindow(hwnd);
                area.top +=
                    GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
            }
        },
        WM_NCHITTEST => {
            let place = other();
            return if place.0 as u32 == HTCLIENT { LRESULT(hit_test(hwnd, lx, ly) as isize) } else { place };
        }
        WM_NCMOUSEMOVE => {
            if over_button(wparam.0 as u32) {
                let size = size_of::<TRACKMOUSEEVENT>() as u32;
                let flags = TME_LEAVE | TME_NONCLIENT;
                let mut track = TRACKMOUSEEVENT { cbSize: size, dwFlags: flags, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = unsafe { TrackMouseEvent(&mut track) };
            }
            dispatch(hwnd, Event::Leave);
            return other();
        }
        WM_NCMOUSELEAVE => {
            over_button(0);
            HELD.set(0);
        }
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if over_button(wparam.0 as u32) => {
            HELD.set(wparam.0 as u32);
            redraw();
        }
        WM_NCLBUTTONUP if over_button(wparam.0 as u32) => {
            let code = wparam.0 as u32;
            if HELD.replace(0) == code {
                let command = match code {
                    HTMINBUTTON => SC_MINIMIZE,
                    HTMAXBUTTON if ZOOMED.get() => SC_RESTORE,
                    HTMAXBUTTON => SC_MAXIMIZE,
                    _ => SC_CLOSE,
                };
                OVER.set(0);
                let _ = unsafe { PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(command as usize), LPARAM(0)) };
            }
            redraw();
        }
        WM_PAINT => {
            // validate first: anything that changes while drawing asks for another WM_PAINT
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            with(|r| r.paint());
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_GETMINMAXINFO => {
            let scale = unsafe { GetDpiForWindow(hwnd) } as i32;
            let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            let (w, h) = SMALLEST.get();
            info.ptMinTrackSize = POINT { x: w * scale / 96, y: h * scale / 96 };
        }
        WM_SIZE if wparam.0 != SIZE_MINIMIZED as usize => {
            ZOOMED.set(wparam.0 == SIZE_MAXIMIZED as usize);
            with(|r| {
                let (width, height) = (lparam.0 as u32 & 0xffff, lparam.0 as u32 >> 16);
                if let Err(e) = r.canvas().resize(width, height) {
                    fail(&e);
                    std::process::exit(1);
                }
                r.paint(); // now, so the content follows the window's edge
            });
        }
        WM_DPICHANGED => {
            with(|r| r.canvas().dpi = (wparam.0 & 0xffff) as f32 / 96.0);
            let r = unsafe { *(lparam.0 as *const RECT) };
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = unsafe { SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, flags) };
        }
        WM_ACTIVATE => {
            dispatch(hwnd, Event::Active(wparam.0 & 0xffff != 0));
            return other();
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let key = Key {
                code: VIRTUAL_KEY(wparam.0 as u16),
                ctrl: down(VK_CONTROL),
                shift: down(VK_SHIFT),
                alt: message == WM_SYSKEYDOWN && down(VK_MENU),
            };
            dispatch(hwnd, Event::Key(key));
            if message == WM_SYSKEYDOWN {
                return other(); // Alt+F4, Alt+Space
            }
        }
        // no beep for Alt with a key of ours
        WM_SYSCHAR if wparam.0 != 0x20 => {}
        WM_CHAR => {
            // characters beyond the first 65536 come in two halves
            thread_local! { static FIRST: Cell<u16> = const { Cell::new(0) }; }
            let unit = wparam.0 as u16;
            let units = [FIRST.replace(unit), unit];
            let used = if (0xdc00..0xe000).contains(&unit) { &units[..] } else { &units[1..] };
            if let Some(Ok(c)) = char::decode_utf16(used.iter().copied()).next()
                && !(down(VK_CONTROL) && !down(VK_MENU))
            {
                dispatch(hwnd, Event::Char(c));
            }
        }
        WM_MOUSEMOVE => {
            over_button(0);
            let size = size_of::<TRACKMOUSEEVENT>() as u32;
            let mut track = TRACKMOUSEEVENT { cbSize: size, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            let _ = unsafe { TrackMouseEvent(&mut track) };
            dispatch(hwnd, Event::Move(x, y));
        }
        WM_MOUSELEAVE => dispatch(hwnd, Event::Leave),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
            let button = match message {
                WM_RBUTTONDOWN => Button::Right,
                WM_MBUTTONDOWN => Button::Middle,
                WM_XBUTTONDOWN if high == XBUTTON1 => Button::Back,
                WM_XBUTTONDOWN => Button::Forward,
                _ => Button::Left,
            };
            dispatch(hwnd, Event::Down { button, x, y, double: message == WM_LBUTTONDBLCLK });
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
            let button = match message {
                WM_RBUTTONUP => Button::Right,
                WM_MBUTTONUP => Button::Middle,
                _ => Button::Left,
            };
            dispatch(hwnd, Event::Up { button, x, y });
        }
        WM_CAPTURECHANGED => dispatch(hwnd, Event::Lost),
        WM_MOUSEWHEEL => {
            let event = Event::Wheel { by: high as i16 as f32 / 120.0, ctrl: wparam.0 & 8 != 0 };
            dispatch(hwnd, event);
        }
        WM_TIMER => dispatch(hwnd, Event::Timer(wparam.0)),
        WM_CLOSE => {
            save_placement(hwnd, KEY.get());
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return other(),
    }
    LRESULT(0)
}

pub fn save_placement(hwnd: HWND, key: &str) {
    let size = size_of::<WINDOWPLACEMENT>();
    let mut place = WINDOWPLACEMENT { length: size as u32, ..Default::default() };
    if unsafe { GetWindowPlacement(hwnd, &mut place) }.is_ok() {
        let bytes = unsafe { std::slice::from_raw_parts((&raw const place).cast::<u8>(), size) };
        registry::write_bytes(key, "Window", bytes);
    }
}

pub fn load_placement(key: &str) -> Option<WINDOWPLACEMENT> {
    let (bytes, size) = (registry::read_bytes(key, "Window")?, size_of::<WINDOWPLACEMENT>());
    (bytes.len() == size).then_some(())?;
    // plain numbers: any bytes are valid
    let place: WINDOWPLACEMENT = unsafe { bytes.as_ptr().cast::<WINDOWPLACEMENT>().read_unaligned() };
    (place.length as usize == size).then_some(place)
}

fn fail(e: &windows::core::Error) {
    let text = HSTRING::from(format!("The window can’t be drawn on this PC: {}", e.message()));
    unsafe { MessageBoxW(None, &text, windows::core::w!("Fast Apps"), MB_ICONERROR) };
}

pub struct Options {
    pub name: &'static str,
    /// Where the window's position is remembered, in the registry.
    pub key: &'static str,
    /// Its first and its smallest size, at 96 dpi.
    pub size: (i32, i32),
    pub smallest: (i32, i32),
}

/// Opens the window and runs until it is closed.
pub fn run<A: App>(options: Options, new: impl FnOnce(&Cx<A::Message>, &Canvas) -> A) -> ! {
    match open(options, new) {
        Ok(()) => std::process::exit(0), // no tidying up: Windows does it faster
        Err(e) => {
            fail(&e);
            std::process::exit(1)
        }
    }
}

fn open<A: App>(options: Options, new: impl FnOnce(&Cx<A::Message>, &Canvas) -> A) -> Result<()> {
    KEY.set(options.key);
    SMALLEST.set(options.smallest);
    let graphics = std::thread::spawn(crate::canvas::device);
    let theme = Theme::current();
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class_name = HSTRING::from(options.name.replace(' ', ""));
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hIcon: LoadIconW(Some(instance), PCWSTR(1 as _)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&class);
        let (name, d) = (HSTRING::from(options.name), CW_USEDEFAULT);
        let (style, extended) = (WS_OVERLAPPEDWINDOW, WINDOW_EX_STYLE(0));
        let class = class.lpszClassName;
        let hwnd = CreateWindowExW(extended, class, &name, style, d, d, d, d, None, None, Some(instance), None)?;
        theme.apply(hwnd);
        // keeps the shadow and the round corners
        let frame = MARGINS { cyTopHeight: 1, ..Default::default() };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &frame);

        let dpi = GetDpiForWindow(hwnd);
        let place = load_placement(options.key);
        if let Some(mut place) = place {
            place.showCmd = SW_HIDE.0 as u32;
            let _ = SetWindowPlacement(hwnd, &place);
        }
        let (w, h) = if place.is_some() { (0, 0) } else { options.size };
        let keep = if place.is_some() { SWP_NOSIZE } else { Default::default() };
        let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | keep;
        let (w, h) = (w * dpi as i32 / 96, h * dpi as i32 / 96);
        SetWindowPos(hwnd, None, 0, 0, w, h, flags)?;

        let mut client = RECT::default();
        GetClientRect(hwnd, &mut client)?;
        let device = graphics.join().unwrap()?;
        let dpi = GetDpiForWindow(hwnd) as f32 / 96.0;
        let canvas = Canvas::new(&device, hwnd, client.right as u32, client.bottom as u32, dpi, theme)?;
        let (send, messages) = channel();
        let poster = Poster { send, hwnd: hwnd.0 as isize };
        let cx = Cx { hwnd, poster, later: Default::default() };
        let app = new(&cx, &canvas);
        let started = Instant::now();
        let window: Box<dyn Running> = Box::new(Window { app, canvas, cx, messages, started });
        RUNNING.with(|r| *r.borrow_mut() = Some(window));
        // what was asked for or arrived before
        let _ = PostMessageW(Some(hwnd), WM_WAKE, WPARAM(0), LPARAM(0));

        let maximized = place.is_some_and(|p| p.showCmd == SW_SHOWMAXIMIZED.0 as u32);
        let _ = ShowWindow(hwnd, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });
        let _ = SetForegroundWindow(hwnd);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

/// One line of a right-click menu. Without a name it is a separator.
pub struct Item<T> {
    pub name: String,
    pub enabled: bool,
    pub value: Option<T>,
}

impl<T> Item<T> {
    pub fn new(name: impl Into<String>, value: T) -> Self {
        Item { name: name.into(), enabled: true, value: Some(value) }
    }
    pub fn when(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    pub fn line() -> Self {
        Item { name: String::new(), enabled: false, value: None }
    }
}

/// Shows a menu at the mouse and waits for a choice. Only from `Cx::later`.
pub fn menu<T>(hwnd: HWND, items: Vec<Item<T>>) -> Option<T> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (i, item) in items.iter().enumerate() {
            let _ = if item.name.is_empty() {
                AppendMenuW(menu, MF_SEPARATOR, 0, None)
            } else {
                let grey = if item.enabled { MF_ENABLED } else { MF_GRAYED };
                AppendMenuW(menu, MF_STRING | grey, i + 1, &HSTRING::from(&item.name))
            };
        }
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, None, hwnd, None).0 as usize;
        let _ = DestroyMenu(menu);
        items.into_iter().nth(chosen.checked_sub(1)?)?.value
    }
}
