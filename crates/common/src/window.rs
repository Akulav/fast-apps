//! A window without Windows' title bar, drawn by the app, and the loop that feeds it. The photo viewer has its own.
//!
//! Windows calls back into the window from inside many of its functions (menus, dialogs, moving the window). The app's
//! state is borrowed while it handles an event, so everything of that kind goes through `Cx::later`, which runs it
//! after the event.

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentProcess, GetCurrentThreadId, TerminateProcess};
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCWSTR, Result};

use crate::canvas::{self, Canvas, Rect, inside, rect};
pub use crate::menu::{Item, menu};
use crate::theme::{self, Theme};
use crate::{menu, registry};

const WM_WAKE: u32 = WM_APP;
/// Drawing is over for this window.
const WM_BROKEN: u32 = WM_APP + 0x3FF;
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
    /// The launcher changed one of this app's settings.
    Settings,
    /// The window is in front again, or no longer.
    Active(bool),
    /// Something of Windows' changed: a setting, the screens, or what is plugged in. It can come many times at once.
    Changed,
    /// Files were dropped on a window that asked for them with `Cx::accept_files`.
    Dropped(Vec<PathBuf>),
    /// The same program was started once more, with these files: `hand_over`.
    Handed(Vec<PathBuf>),
    Message(M),
}

impl<M> Event<M> {
    /// What the mouse and the keyboard did, for a part of the window that has messages of its own. The rest comes back.
    pub fn input<N>(self) -> std::result::Result<Event<N>, Event<M>> {
        Ok(match self {
            Event::Key(key) => Event::Key(key),
            Event::Char(c) => Event::Char(c),
            Event::Move(x, y) => Event::Move(x, y),
            Event::Leave => Event::Leave,
            Event::Down { button, x, y, double } => Event::Down { button, x, y, double },
            Event::Up { button, x, y } => Event::Up { button, x, y },
            Event::Lost => Event::Lost,
            Event::Wheel { by, ctrl } => Event::Wheel { by, ctrl },
            other => return Err(other),
        })
    }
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
    /// The window is about to close, or Windows to shut down. False: it has to ask something first, which it can't once
    /// it `is_broken`.
    fn closing(&mut self, _cx: &Cx<Self::Message>) -> bool {
        true
    }
    /// The window's own buttons, over what the app draws.
    fn buttons(&self) -> Buttons {
        Buttons::Solid
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Buttons {
    Solid,
    /// With nothing behind them.
    Clear,
    Hidden,
}

/// Sends messages to the app from any thread.
pub struct Poster<M> {
    send: Arc<dyn Fn(M) -> bool + Send + Sync>,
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
        let sent = (self.send)(message);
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
    /// For a window with a procedure of its own. It calls `do_later` after each event, with the app's state free.
    pub fn of(hwnd: HWND, send: impl Fn(M) -> bool + Send + Sync + 'static) -> Self {
        let poster = Poster { send: Arc::new(send), hwnd: hwnd.0 as isize };
        Cx { hwnd, poster, later: Default::default() }
    }

    pub fn do_later(self) {
        for work in self.later.into_inner() {
            work(self.hwnd);
        }
    }

    /// The same for a part of the window that has messages of its own. They come to the app in `wrap`.
    pub fn part<N: Send + 'static, R>(&self, wrap: fn(N) -> M, work: impl FnOnce(&Cx<N>) -> R) -> R {
        let send = self.poster.send.clone();
        let poster = Poster { send: Arc::new(move |message| send(wrap(message))), hwnd: self.poster.hwnd };
        let cx = Cx { hwnd: self.hwnd, poster, later: Default::default() };
        let result = work(&cx);
        self.later.borrow_mut().append(&mut cx.later.borrow_mut());
        result
    }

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

    /// Files can be dropped on the window: `Event::Dropped`.
    pub fn accept_files(&self) {
        unsafe { DragAcceptFiles(self.hwnd, true) };
    }

    /// The whole screen, and back.
    pub fn full_screen(&self, on: bool) {
        self.later(move |hwnd| full_screen(hwnd, on));
    }

    pub fn show_cursor(&self, show: bool) {
        if NO_CURSOR.replace(!show) == show {
            unsafe { SetCursor(if show { LoadCursorW(None, IDC_ARROW).ok() } else { None }) };
        }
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
    fn resize(&mut self, width: u32, height: u32);
    fn canvas(&mut self) -> &mut Canvas;
    fn handle(&mut self, event: Event<()>) -> Vec<Later>;
    fn messages(&mut self) -> Vec<Later>;
    fn closing(&mut self) -> (bool, Vec<Later>);
    fn draggable(&self, x: f32, y: f32) -> bool;
    fn cx_redraw(&self);
    /// Asks again for what was missed.
    fn catch_up(&self);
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
    /// How the window was before it filled the screen.
    static BEFORE: Cell<Option<WINDOWPLACEMENT>> = const { Cell::new(None) };
    /// A message came while the app was busy with another one.
    static MISSED: Cell<bool> = const { Cell::new(false) };
    static NO_CURSOR: Cell<bool> = const { Cell::new(false) };
    /// It has no frame, isn't in the taskbar and is only shown when the app says so.
    static POPUP: Cell<bool> = const { Cell::new(false) };
    static SMALLEST: Cell<(i32, i32)> = const { Cell::new((0, 0)) };
    /// The graphics card has forgotten this window, which only waits for its work to be done.
    static BROKEN: Cell<bool> = const { Cell::new(false) };
    /// It must not be opened again.
    static ONCE: Cell<bool> = const { Cell::new(false) };
    /// Open again once this one is gone.
    static AGAIN: Cell<bool> = const { Cell::new(false) };
}

/// Keeps a window above all others, or no longer.
pub fn on_top(hwnd: HWND, on: bool) {
    let place = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
    let _ = unsafe { SetWindowPos(hwnd, Some(place), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
}

/// Does the window fill the whole screen?
pub fn is_full_screen() -> bool {
    BEFORE.get().is_some()
}

/// The whole screen, and back. It resizes the window: not from inside of one of the app's own calls.
pub fn full_screen(hwnd: HWND, on: bool) {
    let size = size_of::<WINDOWPLACEMENT>() as u32;
    let mut place = WINDOWPLACEMENT { length: size, ..Default::default() };
    let normal = (WS_OVERLAPPEDWINDOW.0 | WS_VISIBLE.0) as isize;
    unsafe {
        if on && BEFORE.get().is_none() && GetWindowPlacement(hwnd, &mut place).is_ok() {
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
                return;
            }
            BEFORE.set(Some(place));
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP.0 | WS_VISIBLE.0) as isize);
            let r = info.rcMonitor;
            let flags = SWP_FRAMECHANGED | SWP_NOOWNERZORDER;
            let _ = SetWindowPos(hwnd, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
        } else if !on && let Some(place) = BEFORE.take() {
            SetWindowLongPtrW(hwnd, GWL_STYLE, normal);
            let _ = SetWindowPlacement(hwnd, &place);
            let flags = SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER;
            let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, flags);
        }
    }
}

/// None while the app is busy: some functions of Windows let messages in before they return.
fn with<R>(f: impl FnOnce(&mut dyn Running) -> R) -> Option<R> {
    RUNNING.with(|r| {
        let Ok(mut running) = r.try_borrow_mut() else {
            MISSED.set(true);
            return None;
        };
        let running = running.as_mut()?;
        let result = f(&mut **running);
        if MISSED.take() {
            running.catch_up();
        }
        Some(result)
    })
}

/// The boxes of the window's own buttons.
fn buttons(width: f32, d: f32) -> [(u32, Rect, &'static str); 3] {
    let at = |i: f32| rect(width - BUTTON * d * (i + 1.0), 0.0, width - BUTTON * d * i, (TITLE - 6.0) * d);
    let zoomed = if ZOOMED.get() { "\u{E923}" } else { "\u{E922}" };
    [(HTMINBUTTON, at(2.0), "\u{E921}"), (HTMAXBUTTON, at(1.0), zoomed), (HTCLOSE, at(0.0), "\u{E8BB}")]
}

/// How much of the title strip the window's buttons take, at 96 dpi.
pub const BUTTONS: f32 = BUTTON * 3.0;

/// Where the button for the settings is in every window without a side bar for it: next to the window's own.
pub fn gear(c: &Canvas) -> Rect {
    let (d, right) = (c.dpi, c.width - (BUTTONS + 8.0) * c.dpi);
    rect(right - 34.0 * d, 3.0 * d, right, 37.0 * d)
}

/// The name of an app or a page, in the same place in every window. `left`: after the buttons before it, at 96 dpi.
pub fn name(c: &Canvas, words: &str, left: f32) -> Result<()> {
    let area = rect(left * c.dpi, 0.0, gear(c).left - 8.0 * c.dpi, TITLE * c.dpi);
    c.line_in(words, area, 13.0, true, canvas::Align::Left, c.theme.text)
}

/// Where the name begins if nothing is before it.
pub const NAME: f32 = 20.0;

impl<A: App> Window<A> {
    fn draw(&mut self) -> Result<()> {
        let c = &self.canvas;
        c.begin(c.theme.background);
        c.backdrop();
        self.app.draw(c)?;
        if c.once_more(c.theme.background) {
            c.backdrop();
            self.app.draw(c)?;
        }
        let (t, look) = (c.theme, self.app.buttons());
        for (code, area, symbol) in buttons(c.width, c.dpi) {
            if look == Buttons::Hidden || BEFORE.get().is_some() {
                break;
            }
            // what is dark behind a question is dark there too
            if look == Buttons::Solid && !c.is_covered() {
                match self.app.title_colour(&t) {
                    own if own != t.background => c.fill(area, own, 1.0),
                    _ => c.backdrop_in(area),
                }
            }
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

    /// The graphics driver was updated or crashed: everything on the card is gone, so start over.
    fn broke(&self, e: &windows::core::Error) {
        if self.started.elapsed() < Duration::from_secs(5) {
            fail(e); // it would only happen again
            std::process::exit(1);
        }
        BROKEN.set(true);
        // once the app isn't busy anymore
        let _ = unsafe { PostMessageW(Some(self.cx.hwnd), WM_BROKEN, WPARAM(0), LPARAM(0)) };
    }
}

/// Opens the program anew in the place of a window that can't be drawn anymore. Files that are being copied are still
/// copied to the end.
fn start_over(hwnd: HWND) {
    if !POPUP.get() {
        save_placement(hwnd, KEY.get());
    }
    // there is no window to ask in: it writes down what must not be lost
    may_close(hwnd);
    if Busy::nobody() {
        AGAIN.set(true);
        let _ = unsafe { DestroyWindow(hwnd) };
        return;
    }
    open_again();
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
        SetTimer(Some(hwnd), WAIT, 200, None);
    }
}

/// Did the graphics card forget this window?
pub fn is_broken() -> bool {
    BROKEN.get()
}

/// For a window that is of no use when it is opened again after the graphics card forgot it.
pub fn only_once() {
    ONCE.set(true);
}

fn open_again() {
    if !ONCE.get()
        && let Ok(exe) = std::env::current_exe()
    {
        let _ = std::process::Command::new(exe).args(std::env::args_os().skip(1)).spawn();
    }
}

impl<A: App> Running for Window<A> {
    fn paint(&mut self) {
        if !BROKEN.get()
            && let Err(e) = self.draw()
        {
            self.broke(&e);
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        if !BROKEN.get()
            && let Err(e) = self.canvas.resize(width, height)
        {
            self.broke(&e);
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
            Event::Settings => Event::Settings,
            Event::Changed => Event::Changed,
            Event::Dropped(files) => Event::Dropped(files),
            Event::Handed(files) => Event::Handed(files),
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

    fn closing(&mut self) -> (bool, Vec<Later>) {
        let closes = self.app.closing(&self.cx);
        (closes, self.cx.later.take())
    }

    fn draggable(&self, x: f32, y: f32) -> bool {
        self.app.draggable(x, y)
    }

    fn cx_redraw(&self) {
        self.cx.redraw();
    }

    fn catch_up(&self) {
        self.cx.redraw();
        let _ = unsafe { PostMessageW(Some(self.cx.hwnd), WM_WAKE, WPARAM(0), LPARAM(0)) };
    }
}

fn dispatch(hwnd: HWND, event: Event<()>) {
    for work in with(|r| r.handle(event)).unwrap_or_default() {
        work(hwnd);
    }
}

/// Asks the app if the window may close. Not while it is busy.
fn may_close(hwnd: HWND) -> Option<bool> {
    let (closes, later) = with(|r| r.closing())?;
    later.into_iter().for_each(|work| work(hwnd));
    Some(closes)
}

/// What `hand_over` sends: files with a line for each.
const HANDED: usize = 0xFA57_0001;

/// Gives files to the window of this program that is open already. False if there is none, or it doesn't answer.
pub fn hand_over(name: &str, files: &[PathBuf]) -> bool {
    let class = HSTRING::from(name.replace(' ', ""));
    let mut words: Vec<u16> = Vec::new();
    for file in files {
        words.extend(file.as_os_str().encode_wide().chain([10]));
    }
    let data = COPYDATASTRUCT { dwData: HANDED, cbData: words.len() as u32 * 2, lpData: words.as_ptr() as _ };
    unsafe {
        // one that isn't seen anymore only ends its work
        let mut window = HWND::default();
        loop {
            match FindWindowExW(None, Some(window), &class, None) {
                Ok(next) => window = next,
                Err(_) => return false,
            }
            if IsWindowVisible(window).as_bool() {
                break;
            }
        }
        // only the program in front may put another one there
        let mut id = 0;
        GetWindowThreadProcessId(window, Some(&mut id));
        let _ = AllowSetForegroundWindow(id);
        let (mut answer, data) = (0, LPARAM(&raw const data as isize));
        SendMessageTimeoutW(window, WM_COPYDATA, WPARAM(0), data, SMTO_ABORTIFHUNG, 5000, Some(&mut answer));
        answer == 1
    }
}

fn handed(lparam: LPARAM) -> Option<Vec<PathBuf>> {
    let data = unsafe { (lparam.0 as *const COPYDATASTRUCT).as_ref() }?;
    if data.dwData != HANDED || data.cbData > 1 << 20 || (data.cbData > 0 && data.lpData.is_null()) {
        return None;
    }
    // Windows made this copy and knows how long it is; it may begin anywhere
    let bytes = match data.cbData {
        0 => &[],
        long => unsafe { std::slice::from_raw_parts(data.lpData as *const u8, long as usize) },
    };
    let words: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|b| u16::from_ne_bytes(*b)).collect();
    Some(words.split(|w| *w == 10).filter(|w| !w.is_empty()).map(|w| OsString::from_wide(w).into()).collect())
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
    if BEFORE.get().is_some() || POPUP.get() {
        return HTCLIENT;
    }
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

/// Is the mouse where text can be written?
fn over_text(hwnd: HWND) -> bool {
    let mut at = POINT::default();
    let known = unsafe { GetCursorPos(&mut at).is_ok() && ScreenToClient(hwnd, &mut at).as_bool() };
    known && with(|r| r.canvas().is_writable(at.x as f32, at.y as f32)).unwrap_or(false)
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

/// What a message of Windows says about the keyboard and the mouse.
pub fn input<M>(message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<Event<M>> {
    let (x, y) = (lparam.0 as i16 as f32, (lparam.0 >> 16) as i16 as f32);
    let high = (wparam.0 >> 16) as u16;
    Some(match message {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            // Windows makes Ctrl and Alt out of AltGr, which writes letters: ą is neither Ctrl+A nor Alt+A
            let (ctrl, alt) = (down(VK_CONTROL), down(VK_MENU));
            let code = VIRTUAL_KEY(wparam.0 as u16);
            Event::Key(Key { code, ctrl: ctrl && !alt, shift: down(VK_SHIFT), alt: alt && !ctrl })
        }
        WM_CHAR => {
            // characters beyond the first 65536 come in two halves
            thread_local! { static FIRST: Cell<u16> = const { Cell::new(0) }; }
            let unit = wparam.0 as u16;
            let units = [FIRST.replace(unit), unit];
            let used = if (0xdc00..0xe000).contains(&unit) { &units[..] } else { &units[1..] };
            let c = char::decode_utf16(used.iter().copied()).next()?.ok()?;
            if down(VK_CONTROL) && !down(VK_MENU) {
                return None;
            }
            Event::Char(c)
        }
        WM_MOUSEMOVE => Event::Move(x, y),
        WM_MOUSELEAVE => Event::Leave,
        // every second quick press of any button comes as a double click: going back twice is two presses
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONDBLCLK
        | WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => {
            let button = match message {
                WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => Button::Right,
                WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => Button::Middle,
                WM_XBUTTONDOWN | WM_XBUTTONDBLCLK if high == XBUTTON1 => Button::Back,
                WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => Button::Forward,
                _ => Button::Left,
            };
            Event::Down { button, x, y, double: message == WM_LBUTTONDBLCLK }
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
            let button = match message {
                WM_RBUTTONUP => Button::Right,
                WM_MBUTTONUP => Button::Middle,
                _ => Button::Left,
            };
            Event::Up { button, x, y }
        }
        WM_CAPTURECHANGED => Event::Lost,
        WM_MOUSEWHEEL => Event::Wheel { by: high as i16 as f32 / 120.0, ctrl: wparam.0 & 8 != 0 },
        _ => return None,
    })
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
        // another wallpaper, perhaps
        if message == WM_SETTINGCHANGE && (wparam.0 == SPI_SETDESKWALLPAPER.0 as usize || wparam.0 == 0) {
            crate::frost::look(hwnd);
        }
        dispatch(hwnd, Event::Changed);
        return other();
    }
    if message == crate::settings::changed_message() {
        crate::frost::look(hwnd);
        dispatch(hwnd, Event::Settings);
        return LRESULT(0);
    }
    if let Some(done) = menu::message(message, wparam, lparam) {
        return done;
    }
    match message {
        WM_WAKE => {
            for work in with(|r| r.messages()).unwrap_or_default() {
                work(hwnd);
            }
        }
        WM_BROKEN => start_over(hwnd),
        WM_DISPLAYCHANGE | WM_DEVICECHANGE => {
            dispatch(hwnd, Event::Changed);
            return other();
        }
        WM_NCCALCSIZE if wparam.0 != 0 => unsafe {
            // everything Windows would take at the top belongs to us; the invisible borders at the sides stay
            let area = lparam.0 as *mut RECT;
            let top = (*area).top;
            other(); // writes to `area` too
            (*area).top = top;
            if BEFORE.get().is_some() {
                // no borders at all
            } else if IsZoomed(hwnd).as_bool() {
                let dpi = GetDpiForWindow(hwnd);
                (*area).top +=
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
            // nobody sees a minimized window; WM_SIZE draws it once it is back
            if !unsafe { IsIconic(hwnd) }.as_bool() {
                with(|r| r.paint());
            }
        }
        WM_ERASEBKGND => return LRESULT(1),
        // the colours behind it stay where they are on the screen
        WM_MOVE => {
            if with(|r| r.canvas().placed.get()) == Some(true) {
                redraw();
            }
        }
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
                r.resize(width, height);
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
            if with(|r| r.canvas().scroll_key(VIRTUAL_KEY(wparam.0 as u16))) == Some(true) {
                redraw();
            } else if let Some(key) = input(message, wparam, lparam) {
                dispatch(hwnd, key);
            }
            // Alt+F4 and Alt+Space. A window that waits hidden isn't ended by them.
            if message == WM_SYSKEYDOWN && !POPUP.get() {
                return other();
            }
        }
        // Alt or F10 alone would open the window's menu, unseen, and it would swallow the next key. Alt+Space still does.
        WM_SYSCOMMAND if wparam.0 & 0xfff0 == SC_KEYMENU as usize && lparam.0 == 0 => {}
        // no beep for Alt with a key of ours
        WM_SYSCHAR if wparam.0 != 0x20 => {}
        WM_MOUSEMOVE => {
            over_button(0);
            let size = size_of::<TRACKMOUSEEVENT>() as u32;
            let mut track = TRACKMOUSEEVENT { cbSize: size, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            // in a test the mouse is somewhere else: the window keeps the place it was told
            if aside().is_none() {
                let _ = unsafe { TrackMouseEvent(&mut track) };
            }
            dispatch(hwnd, Event::Move(x, y));
        }
        WM_CHAR | WM_MOUSELEAVE | WM_CAPTURECHANGED | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP
        | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONDBLCLK | WM_MBUTTONUP
        | WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => {
            if let Some(event) = input(message, wparam, lparam) {
                dispatch(hwnd, event);
            }
        }
        WM_MOUSEWHEEL => {
            let by = high as i16 as f32 / 120.0;
            // a page that is too long for the window
            if with(|r| r.canvas().scroll(-by * 60.0)) == Some(true) {
                redraw();
            } else {
                dispatch(hwnd, Event::Wheel { by, ctrl: wparam.0 & 8 != 0 });
            }
        }
        WM_SETCURSOR if NO_CURSOR.get() && lparam.0 as u32 & 0xffff == HTCLIENT => {
            unsafe { SetCursor(None) };
            return LRESULT(1);
        }
        WM_SETCURSOR if lparam.0 as u32 & 0xffff == HTCLIENT && over_text(hwnd) => {
            unsafe { SetCursor(LoadCursorW(None, IDC_IBEAM).ok()) };
            return LRESULT(1);
        }
        // the caret is only there while the window has the keyboard
        WM_SETFOCUS | WM_KILLFOCUS => {
            with(|r| {
                r.canvas().wake_caret();
                r.cx_redraw();
            });
            return other();
        }
        WM_DROPFILES => {
            let drop = HDROP(wparam.0 as _);
            let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
            let files = (0..count).map(|i| unsafe {
                let mut name = vec![0; DragQueryFileW(drop, i, None) as usize + 1];
                let length = DragQueryFileW(drop, i, Some(&mut name)) as usize;
                PathBuf::from(OsString::from_wide(&name[..length]))
            });
            let files = files.collect();
            unsafe { DragFinish(drop) };
            dispatch(hwnd, Event::Dropped(files));
        }
        WM_TIMER if wparam.0 == WAIT => {
            if Busy::nobody() {
                let _ = unsafe { DestroyWindow(hwnd) };
            } else if unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() } {
                // opened again from the taskbar: it stays
                let _ = unsafe { KillTimer(Some(hwnd), WAIT) };
            }
        }
        WM_TIMER if wparam.0 == canvas::BLINK => {
            // drawing starts it again, if the caret is still there
            let _ = unsafe { KillTimer(Some(hwnd), canvas::BLINK) };
            redraw();
        }
        WM_TIMER => dispatch(hwnd, Event::Timer(wparam.0)),
        WM_COPYDATA => {
            let Some(files) = handed(lparam) else { return other() };
            dispatch(hwnd, Event::Handed(files));
            return LRESULT(1);
        }
        // Windows shuts down
        WM_QUERYENDSESSION => return LRESULT(may_close(hwnd).unwrap_or(true) as isize),
        WM_CLOSE => {
            match may_close(hwnd) {
                Some(true) => {}
                Some(false) => return LRESULT(0),
                None => {
                    // it is in the middle of something: once more when it is done
                    let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
                    return LRESULT(0);
                }
            }
            if !POPUP.get() {
                save_placement(hwnd, KEY.get());
            }
            if Busy::nobody() {
                let _ = unsafe { DestroyWindow(hwnd) };
            } else {
                // out of the way, but not gone before the work is done; in the taskbar if there it shows how far it is
                unsafe {
                    let _ = ShowWindow(hwnd, if Busy::shows() { SW_MINIMIZE } else { SW_HIDE });
                    SetTimer(Some(hwnd), WAIT, 200, None);
                }
            }
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return other(),
    }
    LRESULT(0)
}

thread_local!(static LAST: Cell<fn()> = const { Cell::new(|| ()) });

/// Something still to do after the window is gone.
pub fn at_the_end(what: fn()) {
    LAST.set(what);
}

/// The timer of a closed window that waits for its work.
const WAIT: usize = 0xFA57;
static WORK: AtomicUsize = AtomicUsize::new(0);
static SHOWS: AtomicBool = AtomicBool::new(false);

/// Work that must not end half-way, such as copying files. A window that is closed meanwhile only hides until it is done.
pub struct Busy(());

impl Busy {
    pub fn start() -> Busy {
        WORK.fetch_add(1, Relaxed);
        Busy(())
    }

    /// Does the taskbar show how far the work is?
    pub fn show(on: bool) {
        SHOWS.store(on, Relaxed);
    }

    fn shows() -> bool {
        SHOWS.load(Relaxed)
    }

    fn nobody() -> bool {
        WORK.load(Relaxed) == 0
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        WORK.fetch_sub(1, Relaxed);
    }
}

pub fn save_placement(hwnd: HWND, key: &str) {
    let size = size_of::<WINDOWPLACEMENT>();
    let mut place = WINDOWPLACEMENT { length: size as u32, ..Default::default() };
    if unsafe { GetWindowPlacement(hwnd, &mut place) }.is_ok() {
        let place = BEFORE.get().unwrap_or(place); // not the full screen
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

/// Was the window maximized? Also if it was closed while it was minimized.
pub fn was_maximized(place: &WINDOWPLACEMENT) -> bool {
    place.showCmd == SW_SHOWMAXIMIZED.0 as u32
        || place.showCmd == SW_SHOWMINIMIZED.0 as u32 && place.flags.contains(WPF_RESTORETOMAXIMIZED)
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
    /// It plays films.
    pub video: bool,
}

/// Ends the program at once: Windows tidies up faster than we do.
/// `std::process::exit` isn't that. It has every DLL say goodbye first, and DirectX, asked to give its surfaces back
/// that late, crashes: nobody sees it, but Windows writes a report of some megabytes each time a window is closed.
/// Everything worth keeping must be written by now.
pub fn leave() -> ! {
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    std::process::exit(0)
}

/// Like `run`, for a window without a frame that stays hidden until `show_popup`. What isn't drawn is see-through.
pub fn run_popup<A: App>(options: Options, new: impl FnOnce(&Cx<A::Message>, &Canvas) -> A) -> ! {
    POPUP.set(true);
    run(options, new)
}

/// Where a window opens that is only looked at in a test: there it stays, and never takes the keyboard from the program
/// in front. `FAST_APPS_ASIDE` is its left and top on the screen, as in `-2500,60`.
pub fn aside() -> Option<(i32, i32)> {
    let place = std::env::var("FAST_APPS_ASIDE").ok()?;
    let (x, y) = place.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// Shows a window for the first time.
pub fn show_first(hwnd: HWND, how: SHOW_WINDOW_CMD) {
    unsafe {
        let how = match aside() {
            Some((x, y)) => {
                let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(hwnd, None, x, y, 0, 0, flags);
                SW_SHOWNOACTIVATE
            }
            None => how,
        };
        let _ = ShowWindow(hwnd, how);
    }
}

/// Gives a window of ours the keyboard, as Windows allows it to a program that was just started.
pub fn activate(hwnd: HWND) {
    if aside().is_none() {
        let _ = unsafe { SetForegroundWindow(hwnd) };
    }
}

/// Brings a window of ours to the front, also when another program is there and Windows would only blink in the taskbar.
pub fn to_front(hwnd: HWND) {
    if aside().is_some() {
        return;
    }
    unsafe {
        let _ = SetForegroundWindow(hwnd);
        if GetForegroundWindow() != hwnd {
            // Windows lets only the program in front give the keyboard away: ask as if from there
            let front = GetWindowThreadProcessId(GetForegroundWindow(), None);
            let own = GetCurrentThreadId();
            if front != 0 && front != own && AttachThreadInput(own, front, true).as_bool() {
                let _ = SetForegroundWindow(hwnd);
                let _ = AttachThreadInput(own, front, false);
            }
        }
    }
}

/// Lets go of what a hidden window doesn't need. Windows has nothing drawn in it, so this can't wait for that. Only from
/// `Cx::later`.
pub fn rest() {
    with(|r| r.canvas().rest());
}

/// Shows such a window at a place on the screen, already drawn, and gives it the keyboard. Only from `Cx::later`.
pub fn show_popup(hwnd: HWND, area: RECT) {
    if let Some((x, y)) = aside() {
        let (right, bottom) = (x + area.right - area.left, y + area.bottom - area.top);
        return place_popup(hwnd, RECT { left: x, top: y, right, bottom });
    }
    unsafe {
        let (w, h) = (area.right - area.left, area.bottom - area.top);
        // twice: on a screen with another scale, Windows changes the size once it is there
        for _ in 0..2 {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), area.left, area.top, w, h, SWP_NOACTIVATE);
        }
        with(|r| {
            r.canvas().dpi = GetDpiForWindow(hwnd) as f32 / 96.0;
            r.paint();
            // from where the taskbar is
            let screen =
                crate::frost::screen(POINT { x: (area.left + area.right) / 2, y: (area.top + area.bottom) / 2 });
            let _ = r.canvas().rise(if area.top + area.bottom > screen.top + screen.bottom { 22.0 } else { -22.0 });
        });
        let _ = ShowWindow(hwnd, SW_SHOW);
        to_front(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
}

/// Shows such a window without giving it the keyboard: a bar at the edge of the screen. Only from `Cx::later`.
pub fn place_popup(hwnd: HWND, area: RECT) {
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_NOACTIVATE.0 as isize);
        let (w, h) = (area.right - area.left, area.bottom - area.top);
        for _ in 0..2 {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), area.left, area.top, w, h, SWP_NOACTIVATE);
        }
        with(|r| {
            r.canvas().dpi = GetDpiForWindow(hwnd) as f32 / 96.0;
            r.paint();
        });
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

/// Opens the window and runs until it is closed.
pub fn run<A: App>(options: Options, new: impl FnOnce(&Cx<A::Message>, &Canvas) -> A) -> ! {
    match open(options, new) {
        Ok(()) => {
            LAST.get()();
            if AGAIN.get() {
                open_again();
            }
            leave()
        }
        Err(e) => {
            fail(&e);
            std::process::exit(1)
        }
    }
}

/// A window that is there, but can't be seen.
fn cloak(hwnd: HWND, on: bool) {
    let on = BOOL::from(on);
    let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, (&raw const on).cast(), size_of::<BOOL>() as u32) };
}

fn open<A: App>(options: Options, new: impl FnOnce(&Cx<A::Message>, &Canvas) -> A) -> Result<()> {
    KEY.set(options.key);
    SMALLEST.set(options.smallest);
    let small = POPUP.get();
    let graphics = std::thread::spawn(move || crate::canvas::device(options.video, small));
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
        let popup = POPUP.get();
        let (style, extended) = if popup {
            (WS_POPUP, WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP)
        } else {
            (WS_OVERLAPPEDWINDOW, WINDOW_EX_STYLE(0))
        };
        let class = class.lpszClassName;
        let hwnd = CreateWindowExW(extended, class, &name, style, d, d, d, d, None, None, Some(instance), None)?;
        theme.apply(hwnd);
        if !popup {
            // keeps the shadow and the round corners
            let frame = MARGINS { cyTopHeight: 1, ..Default::default() };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &frame);
        }

        let dpi = GetDpiForWindow(hwnd);
        let place = if popup { None } else { load_placement(options.key) };
        if let Some(mut place) = place {
            place.showCmd = SW_HIDE.0 as u32;
            let _ = SetWindowPlacement(hwnd, &place);
        }
        let (w, h) = if place.is_some() { (0, 0) } else { options.size };
        let keep = if place.is_some() { SWP_NOSIZE } else { Default::default() };
        let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | keep;
        let (w, h) = (w * dpi as i32 / 96, h * dpi as i32 / 96);
        SetWindowPos(hwnd, None, 0, 0, w, h, flags)?;
        if !popup {
            // The graphics card takes longest. Meanwhile Windows opens the window, which nobody sees before it is drawn.
            cloak(hwnd, true);
            let maximized = place.as_ref().is_some_and(was_maximized);
            show_first(hwnd, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });
        }
        let _fonts = crate::canvas::load_fonts();

        let mut client = RECT::default();
        GetClientRect(hwnd, &mut client)?;
        let device = graphics.join().unwrap()?;
        let dpi = GetDpiForWindow(hwnd) as f32 / 96.0;
        let (w, h) = (client.right as u32, client.bottom as u32);
        let canvas = if popup {
            Canvas::see_through(&device, hwnd, (w, h), dpi, theme)?
        } else {
            Canvas::new(&device, hwnd, w, h, dpi, theme)?
        };
        let (send, messages) = channel();
        let poster = Poster { send: Arc::new(move |m| send.send(m).is_ok()), hwnd: hwnd.0 as isize };
        let cx = Cx { hwnd, poster, later: Default::default() };
        let app = new(&cx, &canvas);
        let started = Instant::now();
        let window: Box<dyn Running> = Box::new(Window { app, canvas, cx, messages, started });
        RUNNING.with(|r| *r.borrow_mut() = Some(window));
        // what was asked for or arrived before
        let _ = PostMessageW(Some(hwnd), WM_WAKE, WPARAM(0), LPARAM(0));

        if !popup {
            // Windows said this before there was an app to hear it
            if GetForegroundWindow() == hwnd {
                dispatch(hwnd, Event::Active(true));
            }
            with(|r| r.paint());
            cloak(hwnd, false);
            activate(hwnd);
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}
