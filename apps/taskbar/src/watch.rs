//! A thread of its own that knows which windows there are, which is in front, and where Windows' own taskbars are. It
//! tells the bars whenever something changed. Windows calls it when a window comes or goes; once a second it looks by
//! itself, for what Windows doesn't tell.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PWSTR, w};

use crate::own::{self, Own, PEEK};
use crate::status::{self, Status};

/// The program a window belongs to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    /// What Windows calls the app, if it has such a name. One program can have more than one, as browsers do.
    pub id: Option<String>,
    pub path: String,
}

impl Program {
    /// Windows with the same one stand together.
    pub fn key(&self) -> String {
        self.id.clone().unwrap_or_else(|| self.path.to_lowercase())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Win {
    pub window: isize,
    pub title: String,
    pub program: Arc<Program>,
    pub screen: isize,
}

impl Win {
    pub fn hwnd(&self) -> HWND {
        HWND(self.window as _)
    }
}

/// Everything a bar shows, apart from the time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub windows: Vec<Win>,
    pub front: isize,
    /// Screens that a game or a film fills.
    pub filled: Vec<isize>,
    /// Windows that want to be looked at.
    pub calling: HashSet<isize>,
    pub own: Vec<Own>,
    pub peek: bool,
    pub status: Status,
}

struct Watch {
    tell: Box<dyn Fn(&State)>,
    last: State,
    programs: HashMap<isize, Arc<Program>>,
    shell: u32,
    created: u32,
    /// Hide Windows' own.
    hide: bool,
    seconds: u32,
    /// Until when Windows' own stays, if the mouse isn't there.
    until: Instant,
}

thread_local!(static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) });

/// Something changed: look soon. Many changes come together.
const SOON: usize = 1;
const SECOND: usize = 2;
const PEEKING: usize = 3;

pub fn class_of(window: HWND) -> String {
    let mut name = [0u16; 64];
    let length = unsafe { GetClassNameW(window, &mut name) } as usize;
    String::from_utf16_lossy(&name[..length])
}

fn screen_of(window: HWND) -> isize {
    unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) }.0 as isize
}

/// Does Windows' own taskbar show this window? The same rules.
fn is_shown(window: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(window).as_bool() {
            return false;
        }
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        let has = |bit: WINDOW_EX_STYLE| style & bit.0 != 0;
        let owned = GetWindow(window, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        if !has(WS_EX_APPWINDOW) && (owned || has(WS_EX_TOOLWINDOW) || has(WS_EX_NOACTIVATE)) {
            return false;
        }
        // on another desktop, or an app from the store that sleeps
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        cloaked == 0
    }
}

fn program_of(window: HWND) -> Program {
    let own_name = || unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(window).ok()?;
        let value = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let text = fast_common::shell::take_text(PropVariantToStringAlloc(&value).ok()?);
        Some(text.to_string_lossy().into_owned()).filter(|t| !t.is_empty())
    };
    let mut id = own_name();
    let mut path = String::new();
    unsafe {
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        if let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) {
            let (mut text, mut length) = ([0u16; 1024], 1024);
            if QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(text.as_mut_ptr()), &mut length).is_ok() {
                path = String::from_utf16_lossy(&text[..length as usize]);
            }
            let mut length = 512;
            if id.is_none()
                && GetApplicationUserModelId(process, &mut length, Some(PWSTR(text.as_mut_ptr()))) == ERROR_SUCCESS
            {
                id = Some(String::from_utf16_lossy(&text[..(length as usize).saturating_sub(1)]));
            }
            let _ = CloseHandle(process);
        }
    }
    Program { id, path }
}

impl Watch {
    fn look(&mut self) {
        let mut handles: Vec<HWND> = Vec::new();
        unsafe extern "system" fn each(window: HWND, l: LPARAM) -> BOOL {
            if is_shown(window) {
                unsafe { &mut *(l.0 as *mut Vec<HWND>) }.push(window);
            }
            true.into()
        }
        // from the one in front to the one at the back
        let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut handles as isize)) };
        let mut state = State { peek: PEEK.load(Relaxed), ..Default::default() };
        let mut seen = HashSet::new();
        for window in &handles {
            let mut title = [0u16; 256];
            // never waits for the program, not even for one that hangs
            let length = unsafe { InternalGetWindowText(*window, &mut title) } as usize;
            if length == 0 {
                continue;
            }
            let screen = screen_of(*window);
            // the first one on a screen that isn't minimized covers the others
            if !unsafe { IsIconic(*window) }.as_bool() && seen.insert(screen) && fills(*window, screen) {
                state.filled.push(screen);
            }
            let handle = window.0 as isize;
            let program = self.programs.entry(handle).or_insert_with(|| Arc::new(program_of(*window))).clone();
            let title = String::from_utf16_lossy(&title[..length]);
            state.windows.push(Win { window: handle, title, program, screen });
        }
        let there: HashSet<isize> = state.windows.iter().map(|w| w.window).collect();
        self.programs.retain(|w, _| there.contains(w));
        // the order in which they came, not the one they lie in
        let place = |w: &Win| self.last.windows.iter().position(|l| l.window == w.window).unwrap_or(usize::MAX);
        state.windows.reverse();
        state.windows.sort_by_key(place);
        let front = unsafe { GetForegroundWindow() };
        // a menu of ours does not count: the window before it is still the one the user is in
        state.front = if crate::is_ours(front) { self.last.front } else { root(front) };
        state.calling = self.last.calling.iter().copied().filter(|w| *w != state.front && there.contains(w)).collect();
        state.own = own::find();
        if state.own.is_empty() {
            state.own = self.last.own.clone(); // Explorer is starting
        } else if self.hide {
            let peeked = if state.peek { 1 } else { 0 };
            let (first, others) = state.own.split_at(peeked);
            own::show(first, true);
            // or it lies behind ours just now, for its icons
            own::show(if peeked == 0 && crate::tray::is_needed() { &others[1..] } else { others }, false);
        }
        state.status = self.last.status.clone();
        self.tell(state);
    }

    fn tell(&mut self, state: State) {
        if state != self.last {
            (self.tell)(&state);
            self.last = state;
        }
    }

    /// Windows' own goes again once the mouse has left it, and what it opened.
    fn peeking(&mut self, hwnd: HWND) {
        let mut at = POINT::default();
        let _ = unsafe { GetCursorPos(&mut at) };
        let under = class_of(unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) });
        let own = ["Shell_TrayWnd", "NotifyIconOverflowWindow", "TopLevelWindowForOverflowXamlIsland", "#32768"];
        let now = Instant::now();
        if own.contains(&under.as_str()) || under.starts_with("Xaml") {
            self.until = self.until.max(now + Duration::from_millis(1500));
        }
        if now > self.until || !PEEK.load(Relaxed) {
            PEEK.store(false, Relaxed);
            let _ = unsafe { KillTimer(Some(hwnd), PEEKING) };
            self.look();
        }
    }
}

/// The window that stands in the taskbar for this one: a dialog belongs to its window.
fn root(window: HWND) -> isize {
    unsafe {
        let top = GetAncestor(window, GA_ROOTOWNER);
        (if top.is_invalid() { window } else { top }).0 as isize
    }
}

fn fills(window: HWND, screen: isize) -> bool {
    let mut area = RECT::default();
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        GetWindowRect(window, &mut area).is_ok()
            && GetMonitorInfoW(HMONITOR(screen as _), &mut info).as_bool()
            && {
                let s = info.rcMonitor;
                area.left <= s.left && area.top <= s.top && area.right >= s.right && area.bottom >= s.bottom
            }
            && !matches!(class_of(window).as_str(), "Progman" | "WorkerW")
    }
}

extern "system" fn procedure(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let with = |f: &mut dyn FnMut(&mut Watch)| {
        WATCH.with(|watch| {
            if let Ok(mut watch) = watch.try_borrow_mut()
                && let Some(watch) = watch.as_mut()
            {
                f(watch);
            }
        });
    };
    let soon = |ms| unsafe { SetTimer(Some(hwnd), SOON, ms, None) };
    match message {
        WM_TIMER if w.0 == SOON => {
            let _ = unsafe { KillTimer(Some(hwnd), SOON) };
            with(&mut |watch| watch.look());
        }
        WM_TIMER if w.0 == SECOND => with(&mut |watch| {
            watch.seconds += 1;
            watch.look();
            if watch.seconds % 2 == 0 {
                let state = State { status: status::read(), ..watch.last.clone() };
                watch.tell(state);
            }
        }),
        WM_TIMER if w.0 == PEEKING => with(&mut |watch| watch.peeking(hwnd)),
        WM_PEEK => with(&mut |watch| {
            PEEK.store(true, Relaxed);
            watch.until = Instant::now() + Duration::from_secs(4);
            unsafe { SetTimer(Some(hwnd), PEEKING, 150, None) };
            watch.look();
        }),
        // the volume was changed, or a window
        WM_LOOK => with(&mut |watch| {
            let state = State { status: status::read(), ..watch.last.clone() };
            watch.tell(state);
            watch.look();
        }),
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => drop(soon(300)),
        _ => with(&mut |watch| {
            const FLASH: usize = 0x8006;
            if message == watch.shell {
                if w.0 == FLASH {
                    watch.last.calling.insert(l.0);
                    (watch.tell)(&watch.last);
                }
                soon(20);
            } else if message == watch.created {
                soon(10);
            }
        }),
    }
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

const WM_PEEK: u32 = WM_APP + 1;
const WM_LOOK: u32 = WM_APP + 2;
static WINDOW: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

fn post(message: u32) {
    let _ = unsafe { PostMessageW(Some(HWND(WINDOW.load(Relaxed) as _)), message, WPARAM(0), LPARAM(0)) };
}

/// Shows Windows' own taskbar for a moment.
pub fn peek() {
    post(WM_PEEK);
}

/// Something was changed that should be seen at once.
pub fn look_now() {
    post(WM_LOOK);
}

/// Watches for as long as the program runs. `tell` is called on the thread that watches.
pub fn start(hide: bool, tell: impl Fn(&State) + Send + 'static) {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            lpszClassName: w!("FastTaskbarWatch"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let (name, style) = (class.lpszClassName, WS_POPUP);
        let made =
            CreateWindowExW(WS_EX_TOOLWINDOW, name, name, style, 0, 0, 0, 0, None, None, Some(instance.into()), None);
        let Ok(hwnd) = made else { return };
        WINDOW.store(hwnd.0 as isize, Relaxed);
        let named = |name: &str| RegisterWindowMessageW(&HSTRING::from(name));
        WATCH.set(Some(Watch {
            tell: Box::new(tell),
            last: State { status: status::read(), ..Default::default() },
            programs: HashMap::new(),
            shell: named("SHELLHOOK"),
            created: named("TaskbarCreated"),
            hide,
            seconds: 0,
            until: Instant::now(),
        }));
        let _ = RegisterShellHookWindow(hwnd);
        status::listen();
        SetTimer(Some(hwnd), SECOND, 1000, None);
        SetTimer(Some(hwnd), SOON, 10, None);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
    });
}
