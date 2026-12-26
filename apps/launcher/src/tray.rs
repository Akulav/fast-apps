//! The icon next to the clock: how the search service is doing, and the way to stop it. A small program of its own
//! (`fast-apps.exe --tray`) without a window or graphics card, started with Windows while the service is installed.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use fast_common::service::{self, Job, State};
use fast_common::window::{self, Item};
use fast_common::{apps, registry, search, text, update};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::KEY;

const CLASS: PCWSTR = w!("Akulav.FastApps.Tray");
/// What Windows starts when the user signs in.
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const NAME: &str = "Fast Apps";
const MOUSE: u32 = WM_APP + 1;
const LOOK: usize = 1;
/// Milliseconds between two looks: seldom, but often while drives are read.
const SELDOM: u32 = 10_000;
const OFTEN: u32 = 500;

pub fn wanted() -> bool {
    registry::read_flag(KEY, "TrayIcon", true)
}

fn running() -> Option<HWND> {
    unsafe { FindWindowW(CLASS, None) }.ok().filter(|w| !w.is_invalid())
}

/// Starts it if it is wanted, there is a service and it doesn't run yet.
pub fn look_after(state: &State) {
    if wanted() && *state != State::Missing && running().is_none() {
        apps::LAUNCHER.start(["--tray"]);
    }
}

pub fn set_wanted(on: bool) {
    registry::write_number(KEY, "TrayIcon", on as u32);
    if on {
        look_after(&service::state());
    } else {
        quit();
    }
}

/// Ends it, and it doesn't start with Windows anymore. The uninstaller calls this too.
pub fn quit() {
    registry::delete_value(RUN, NAME);
    if let Some(window) = running() {
        unsafe {
            let mut id = 0;
            GetWindowThreadProcessId(window, Some(&mut id));
            let process = OpenProcess(PROCESS_SYNCHRONIZE, false, id);
            let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
            // until the program has ended: only then can its file be deleted
            if let Ok(process) = process {
                WaitForSingleObject(process, 3000);
                let _ = CloseHandle(process);
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Choice {
    Search,
    Open,
    Start,
    Stop,
    Hide,
}

struct Tray {
    icon: HICON,
    state: State,
    looked: Instant,
    /// How often in a row there was no service.
    missing: u32,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

fn percent(p: u8) -> String {
    if p == search::UNKNOWN { String::new() } else { format!(" {p} %") }
}

/// What the service does, in short lines.
fn words(state: &State) -> Vec<String> {
    match state {
        State::Running(s) => {
            let mut lines = Vec::new();
            if s.files > 0 {
                lines.push(format!("{} files", text::count(s.files)));
            }
            if !s.reading.is_empty() {
                let progress = s.progress.iter().copied().chain(std::iter::repeat(search::UNKNOWN));
                let drives: Vec<_> =
                    s.reading.iter().zip(progress).map(|(d, p)| format!("{d}{}", percent(p))).collect();
                lines.push(format!("Reading {}", drives.join(", ")));
            }
            lines.push(format!("Memory {}", text::size(s.memory)));
            if let Some(load) = s.load {
                lines.push(format!("Processor {load:.1} %"));
            }
            lines
        }
        State::Stopped => vec!["Stopped".into()],
        State::Working => vec!["Starting or stopping…".into()],
        State::Missing => vec!["Not installed".into()],
    }
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

fn show(hwnd: HWND, tray: &Tray, what: NOTIFY_ICON_MESSAGE) {
    let mut d = data(hwnd);
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
    d.uCallbackMessage = MOUSE;
    d.hIcon = tray.icon;
    let tip = format!("Fast Search\n{}", words(&tray.state).join("\n"));
    let room = d.szTip.len() - 1;
    for (to, from) in d.szTip[..room].iter_mut().zip(tip.encode_utf16()) {
        *to = from;
    }
    let _ = unsafe { Shell_NotifyIconW(what, &d) };
}

/// Asks the service and shows what it says.
fn look(hwnd: HWND) {
    let state = service::state();
    let gone = TRAY.with_borrow_mut(|tray| {
        let Some(tray) = tray else { return false };
        tray.missing = if state == State::Missing { tray.missing + 1 } else { 0 };
        tray.looked = Instant::now();
        let busy = match &state {
            State::Running(s) => !s.reading.is_empty(),
            State::Working | State::Missing => true,
            State::Stopped => false,
        };
        unsafe { SetTimer(Some(hwnd), LOOK, if busy { OFTEN } else { SELDOM }, None) };
        if words(&state) != words(&tray.state) {
            tray.state = state;
            show(hwnd, tray, NIM_MODIFY);
        } else {
            tray.state = state;
        }
        tray.missing > 5
    });
    if gone {
        registry::delete_value(RUN, NAME);
        let _ = unsafe { DestroyWindow(hwnd) };
    }
}

fn menu(hwnd: HWND) {
    look(hwnd);
    let Some(state) = TRAY.with_borrow(|t| t.as_ref().map(|t| t.state.clone())) else { return };
    let mut items: Vec<Item<Choice>> = words(&state).into_iter().map(Item::info).collect();
    items.push(Item::line());
    if apps::FILES.path().is_some() {
        items.push(Item::new("Search", Choice::Search).symbol("\u{E721}"));
    }
    items.push(Item::new("Open Fast Apps", Choice::Open).symbol("\u{E8A7}"));
    items.push(Item::line());
    items.push(if state == State::Stopped {
        Item::new("Start the service", Choice::Start).symbol("\u{E768}")
    } else {
        Item::new("Stop the service", Choice::Stop).symbol("\u{E71A}")
    });
    items.push(Item::new("Hide this icon", Choice::Hide).symbol("\u{ED1A}"));
    // or the menu stays when one clicks somewhere else
    let _ = unsafe { SetForegroundWindow(hwnd) };
    let run = |job| {
        if service::run(job).is_err() {
            apps::LAUNCHER.start(["--search"]); // which shows how things are
        }
        look(hwnd);
    };
    match window::menu(hwnd, items) {
        Some(Choice::Search) => drop(apps::FILES.start(["--search"])),
        Some(Choice::Open) => drop(apps::LAUNCHER.start(["--search"])),
        Some(Choice::Start) => run(Job::Start),
        Some(Choice::Stop) => run(Job::Stop),
        Some(Choice::Hide) => {
            registry::write_number(KEY, "TrayIcon", 0);
            registry::delete_value(RUN, NAME);
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        None => {}
    }
}

/// Explorer says this when it starts again and has forgotten all icons.
fn taskbar_created() -> u32 {
    static MESSAGE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if let Some(done) = fast_common::menu::message(message, w, l) {
        return done;
    }
    match message {
        MOUSE => match l.0 as u32 {
            WM_LBUTTONUP => drop(apps::LAUNCHER.start(["--search"])),
            WM_RBUTTONUP => menu(hwnd),
            // someone is about to read it
            WM_MOUSEMOVE => {
                let old = |t: &Option<Tray>| t.as_ref().is_some_and(|t| t.looked.elapsed() > Duration::from_secs(1));
                if TRAY.with_borrow(old) {
                    look(hwnd);
                }
            }
            _ => {}
        },
        WM_TIMER => look(hwnd),
        WM_DESTROY => {
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data(hwnd)) };
            unsafe { PostQuitMessage(0) };
        }
        m if m == taskbar_created() => TRAY.with_borrow(|t| {
            if let Some(tray) = t {
                show(hwnd, tray, NIM_ADD);
            }
        }),
        _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
    LRESULT(0)
}

/// The program behind the icon. Ends when the service is removed or the user hides the icon.
pub fn run() -> windows::core::Result<()> {
    let state = service::state();
    if !wanted() || state == State::Missing || running().is_some() {
        return Ok(());
    }
    // only an installed copy starts with Windows
    if let (Some(_), Ok(program)) = (update::installed_in(), std::env::current_exe()) {
        registry::write_text(RUN, NAME, &format!("\"{}\" --tray", program.display()));
    }
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        let (style, none) = (WINDOW_STYLE::default(), Default::default());
        let hwnd = CreateWindowExW(
            none,
            CLASS,
            w!("Fast Search"),
            style,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let program = apps::SEARCH.path().or(apps::LAUNCHER.path()).unwrap_or_default();
        let mut icon = HICON::default();
        ExtractIconExW(&HSTRING::from(program.as_path()), 0, None, Some(&mut icon), 1);
        let tray = Tray { icon, state, looked: Instant::now(), missing: 0 };
        // right after signing in the taskbar may not be there yet: it says so when it is
        show(hwnd, &tray, NIM_ADD);
        TRAY.set(Some(tray));
        SetTimer(Some(hwnd), LOOK, OFTEN, None);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
    }
    Ok(())
}
