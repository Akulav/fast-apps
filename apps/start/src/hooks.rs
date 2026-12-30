//! Hears the Windows key and clicks on the Start button before Windows does. A thread of its own does nothing else:
//! every key and every movement of the mouse waits for it, so it must answer at once.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::old::{self, REPLACED};

/// Marks what we send ourselves.
const OURS: usize = 0xFA57_57A7;
/// A key that no keyboard has. Pressed together with the Windows key, it makes Windows think of a shortcut.
const NOTHING: u16 = 0xE8;
/// A key that is held repeats itself faster than this.
const REPEATS: Duration = Duration::from_millis(1300);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Heard {
    /// The Windows key, alone, or Ctrl+Esc.
    Key,
    /// A click on a Start button, which is there.
    Button(RECT),
    /// Ctrl+Shift+Esc.
    Tasks,
    /// A click next to the menu while it is open.
    Outside,
    /// Another program came to the front while it is open.
    Other,
}

/// Is the menu open? Windows doesn't always tell it that the user is somewhere else by now.
pub static OPEN: AtomicBool = AtomicBool::new(false);

/// Should Ctrl+Shift+Esc come to us?
pub static TASKS: AtomicBool = AtomicBool::new(false);

/// Follows the Windows key.
#[derive(Default)]
struct Keys {
    /// Since when it is held, which one, and if nothing else was pressed meanwhile.
    held: Option<(u32, Instant, bool)>,
}

#[derive(Debug, PartialEq)]
enum Next {
    Pass,
    /// The key was pressed and let go, alone.
    Open,
}

impl Keys {
    /// `other`: Ctrl, Alt or Shift is held as well, which makes it another shortcut.
    fn key(&mut self, code: u32, down: bool, other: bool, now: Instant) -> Next {
        let windows = code == VK_LWIN.0 as u32 || code == VK_RWIN.0 as u32;
        match (windows, down) {
            (true, true) => {
                match &mut self.held {
                    // held: it repeats itself. A longer pause means that its end was never heard, as with Win+L.
                    Some((which, last, _)) if *which == code && now.duration_since(*last) < REPEATS => *last = now,
                    _ => self.held = Some((code, now, !other)),
                }
                Next::Pass
            }
            (true, false) => match self.held.take() {
                Some((which, _, true)) if which == code && !other => Next::Open,
                _ => Next::Pass,
            },
            (false, _) => {
                self.disturb();
                Next::Pass
            }
        }
    }

    fn disturb(&mut self) {
        if let Some(held) = &mut self.held {
            held.2 = false;
        }
    }
}

type Tell = Box<dyn Fn(Heard)>;

thread_local! {
    static KEYS: RefCell<Keys> = RefCell::default();
    static TELL: RefCell<Option<Tell>> = const { RefCell::new(None) };
    /// The button that was pressed on Start went to us, so letting it go does too.
    static TAKEN: Cell<bool> = const { Cell::new(false) };
    /// Esc is held since it opened Fast Task Manager or the menu.
    static ESCAPE: Cell<bool> = const { Cell::new(false) };
    static KEYBOARD: Cell<(HHOOK, Option<Instant>)> = const { Cell::new((HHOOK(std::ptr::null_mut()), None)) };
    static MOUSE: Cell<Option<HHOOK>> = const { Cell::new(None) };
}

fn tell(what: Heard) {
    TELL.with_borrow(|t| {
        if let Some(t) = t {
            t(what);
        }
    });
}

fn held(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(key.0 as i32) < 0 }
}

/// Do these keys make something else of the Windows key? Windows opens its own menu with one or two of them just the
/// same, so if ours stands in for it, only all three count: that is the Office key of some keyboards.
fn another_shortcut(replaced: bool, held: [bool; 3]) -> bool {
    if replaced { held.iter().all(|h| *h) } else { held.contains(&true) }
}

fn is_modifier(code: u32) -> bool {
    let keys = [VK_SHIFT, VK_LSHIFT, VK_RSHIFT, VK_CONTROL, VK_LCONTROL, VK_RCONTROL, VK_MENU, VK_LMENU, VK_RMENU];
    keys.iter().any(|k| k.0 as u32 == code)
}

/// Windows lets the program with the last key or click come to the front, and what we keep for us goes nowhere.
fn press_nothing() {
    let inputs = [press(NOTHING, false), press(NOTHING, true)];
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

fn press(key: u16, up: bool) -> INPUT {
    let flags = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
    // both Windows keys are "extended" ones
    let flags = if key == NOTHING { flags } else { flags | KEYEVENTF_EXTENDEDKEY };
    let ki = KEYBDINPUT { wVk: VIRTUAL_KEY(key), dwFlags: flags, dwExtraInfo: OURS, ..Default::default() };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
}

unsafe extern "system" fn keyboard(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let pass = || unsafe { CallNextHookEx(None, code, w, l) };
    if code != HC_ACTION as i32 {
        return pass();
    }
    let key = unsafe { *(l.0 as *const KBDLLHOOKSTRUCT) };
    if key.dwExtraInfo == OURS {
        return pass();
    }
    let down = matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
    let replaced = REPLACED.load(Relaxed);
    if key.vkCode == VK_ESCAPE.0 as u32 {
        if !down {
            ESCAPE.set(false);
        } else if ESCAPE.get() {
            return LRESULT(1); // still held: once is enough
        } else if TASKS.load(Relaxed) && held(VK_CONTROL) && held(VK_SHIFT) && !held(VK_MENU) {
            ESCAPE.set(true);
            tell(Heard::Tasks);
            return LRESULT(1);
        } else if replaced && held(VK_CONTROL) && !held(VK_SHIFT) && !held(VK_MENU) {
            ESCAPE.set(true);
            press_nothing();
            tell(Heard::Key);
            return LRESULT(1);
        }
    }
    if replaced && is_modifier(key.vkCode) {
        return pass(); // Windows doesn't mind them either
    }
    let windows = key.vkCode == VK_LWIN.0 as u32 || key.vkCode == VK_RWIN.0 as u32;
    let other = windows && another_shortcut(replaced, [VK_SHIFT, VK_CONTROL, VK_MENU].map(held));
    if KEYS.with_borrow_mut(|k| k.key(key.vkCode, down, other, Instant::now())) == Next::Open {
        let which = key.vkCode as u16;
        let inputs = [press(NOTHING, false), press(NOTHING, true), press(which, true)];
        // only if ours takes its place: a Windows key that is never let go would be bad
        if unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) } == inputs.len() as u32 {
            tell(Heard::Key);
            return LRESULT(1);
        }
    }
    pass()
}

/// The Start button of a taskbar, if there is one. Every taskbar has a window for it, also a centred one.
pub fn start_button(taskbar: HWND) -> Option<RECT> {
    unsafe {
        let button = FindWindowExW(Some(taskbar), None, w!("Start"), None).ok()?;
        let mut area = RECT::default();
        GetWindowRect(button, &mut area).ok()?;
        (area.right > area.left).then_some(area)
    }
}

/// The one of Fast Taskbar, which says how far its edges are from the bar's left one.
fn our_button(bar: HWND) -> Option<RECT> {
    let button = unsafe { GetPropW(bar, w!("FastStartButton")) }.0 as usize;
    let mut area = RECT::default();
    unsafe { GetWindowRect(bar, &mut area) }.ok()?;
    let (left, right) = (area.left + (button & 0xffff) as i32, area.left + (button >> 16 & 0xffff) as i32);
    (right > left).then_some(RECT { left, right, ..area })
}

/// The taskbar of the screen the mouse is on, and its Start button: that is where the key opens the menu.
pub fn at_the_mouse() -> (Option<RECT>, Option<RECT>) {
    let mut at = POINT::default();
    let _ = unsafe { GetCursorPos(&mut at) };
    let screen = unsafe { MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST) };
    let find = |class: PCWSTR| {
        let mut last = None;
        while let Ok(window) = unsafe { FindWindowExW(None, last, class, None) } {
            if unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) } == screen {
                return Some(window);
            }
            last = Some(window);
        }
        None
    };
    let Some(own) = find(w!("Shell_TrayWnd")).or_else(|| find(w!("Shell_SecondaryTrayWnd"))) else {
        return (None, None);
    };
    let ours = find(w!("FastTaskbarBar"));
    let ours = ours.filter(|o| unsafe { IsWindowVisible(*o) }.as_bool()).and_then(our_button);
    let mut area = RECT::default();
    let known = unsafe { GetWindowRect(own, &mut area) }.is_ok();
    (known.then_some(area), ours.or_else(|| start_button(own)))
}

fn class_of(window: HWND) -> String {
    let mut name = [0u16; 32];
    let length = unsafe { GetClassNameW(window, &mut name) } as usize;
    String::from_utf16_lossy(&name[..length])
}

/// Windows of this program, which includes the menus it opens.
pub fn is_ours(window: HWND) -> bool {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process == std::process::id()
}

fn is_taskbar(window: HWND) -> bool {
    matches!(class_of(window).as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
}

fn over_start(at: POINT) -> Option<RECT> {
    let taskbar = unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) };
    if class_of(taskbar) == fast_common::resident::TASKBAR.class {
        return our_button(taskbar).filter(|b| (b.left..b.right).contains(&at.x));
    }
    if !is_taskbar(taskbar) {
        // StartAllBack and others lay a button of their own over the taskbar, which owns it
        let mut area = RECT::default();
        let owner = unsafe { GetWindow(taskbar, GW_OWNER) }.unwrap_or_default();
        let button = class_of(taskbar) == "Button" && is_taskbar(owner);
        return (button && unsafe { GetWindowRect(taskbar, &mut area) }.is_ok()).then_some(area);
    }
    let area = start_button(taskbar)?;
    // the button's window may end before the screen does, and people throw the mouse into the corner
    let mut bar = RECT::default();
    unsafe { GetWindowRect(taskbar, &mut bar) }.ok()?;
    let along = if bar.right - bar.left > bar.bottom - bar.top {
        (area.left..area.right).contains(&at.x)
    } else {
        (area.top..area.bottom).contains(&at.y)
    };
    along.then_some(area)
}

fn outside(at: POINT) {
    if OPEN.load(Relaxed) && !is_ours(unsafe { WindowFromPoint(at) }) {
        tell(Heard::Outside);
    }
}

unsafe extern "system" fn mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && w.0 as u32 != WM_MOUSEMOVE {
        match w.0 as u32 {
            WM_LBUTTONDOWN => {
                KEYS.with_borrow_mut(Keys::disturb);
                let at = unsafe { (*(l.0 as *const MSLLHOOKSTRUCT)).pt };
                // with a key it opens Windows' own menu, unless there is only ours
                if (REPLACED.load(Relaxed) || !held(VK_SHIFT) && !held(VK_CONTROL))
                    && let Some(area) = over_start(at)
                {
                    TAKEN.set(true);
                    press_nothing();
                    tell(Heard::Button(area));
                    return LRESULT(1);
                }
                outside(at);
            }
            WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
                KEYS.with_borrow_mut(Keys::disturb);
                outside(unsafe { (*(l.0 as *const MSLLHOOKSTRUCT)).pt });
            }
            WM_LBUTTONUP if TAKEN.take() => return LRESULT(1),
            _ => KEYS.with_borrow_mut(Keys::disturb),
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

/// Does a game or a film fill the screen? Then nobody clicks on Start, and the mouse is left alone.
fn screen_is_filled() -> bool {
    unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() || matches!(class_of(window).as_str(), "Progman" | "WorkerW") {
            return false; // the desktop
        }
        let mut area = RECT::default();
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let screen = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        GetWindowRect(window, &mut area).is_ok()
            && GetMonitorInfoW(screen, &mut info).as_bool()
            && area == info.rcMonitor
    }
}

fn hook(kind: WINDOWS_HOOK_ID, procedure: HOOKPROC) -> Option<HHOOK> {
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        SetWindowsHookExW(kind, procedure, Some(module.into()), 0).ok()
    }
}

/// Windows quietly drops a hook that once answered late, for example after the PC slept. So it is renewed now and then.
fn renew() {
    let (old, since) = KEYBOARD.get();
    if since.is_none_or(|s| s.elapsed() > Duration::from_secs(120))
        && let Some(new) = hook(WH_KEYBOARD_LL, Some(keyboard))
    {
        KEYBOARD.set((new, Some(Instant::now())));
        if !old.is_invalid() {
            let _ = unsafe { UnhookWindowsHookEx(old) };
        }
    }
    let wanted = !screen_is_filled();
    if let Some(old) = MOUSE.take() {
        let _ = unsafe { UnhookWindowsHookEx(old) };
    }
    if wanted {
        MOUSE.set(hook(WH_MOUSE_LL, Some(mouse)));
    }
}

unsafe extern "system" fn other_window(_: HWINEVENTHOOK, _: u32, window: HWND, _: i32, _: i32, _: u32, _: u32) {
    if OPEN.load(Relaxed) && !is_ours(window) {
        tell(Heard::Other);
    }
    renew();
    old::look_again();
    // some programs fill the screen only a moment after they came to the front
    unsafe { SetTimer(None, 0, 1500, Some(look_again)) };
}

unsafe extern "system" fn look_again(_: HWND, _: u32, id: usize, _: u32) {
    let _ = unsafe { KillTimer(None, id) };
    if screen_is_filled() == MOUSE.get().is_some() {
        renew();
    }
}

/// Listens for as long as the program runs.
pub fn listen(told: impl Fn(Heard) + Send + 'static) {
    std::thread::spawn(move || {
        TELL.set(Some(Box::new(told)));
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            renew();
            let front = EVENT_SYSTEM_FOREGROUND;
            SetWinEventHook(front, front, None, Some(other_window), 0, 0, WINEVENT_OUTOFCONTEXT);
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).as_bool() {
                DispatchMessageW(&message);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_the_screen_of_the_mouse() {
        use windows::Win32::Graphics::Gdi::MonitorFromRect;
        let (bar, button) = at_the_mouse();
        let mut at = POINT::default();
        let _ = unsafe { GetCursorPos(&mut at) };
        println!("mouse {at:?}, taskbar {bar:?}, button {button:?}");
        for area in bar.iter().chain(&button) {
            let screens = unsafe {
                [MonitorFromRect(area, MONITOR_DEFAULTTONEAREST), MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST)]
            };
            assert_eq!(screens[0], screens[1]);
        }
    }

    #[test]
    fn with_other_keys() {
        let (none, ctrl, all) = ([false; 3], [false, true, false], [true; 3]);
        assert_eq!([none, ctrl, all].map(|h| another_shortcut(false, h)), [false, true, true]);
        assert_eq!([none, ctrl, all].map(|h| another_shortcut(true, h)), [false, false, true]);
        assert!(is_modifier(VK_LCONTROL.0 as u32) && !is_modifier(VK_ESCAPE.0 as u32));
    }

    #[test]
    fn only_alone() {
        let (win, right, e) = (VK_LWIN.0 as u32, VK_RWIN.0 as u32, 0x45);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut keys = Keys::default();
        assert_eq!(keys.key(win, true, false, at(0)), Next::Pass);
        assert_eq!(keys.key(win, true, false, at(500)), Next::Pass); // repeats
        assert_eq!(keys.key(win, false, false, at(600)), Next::Open);
        assert_eq!(keys.key(win, false, false, at(700)), Next::Pass); // let go without being pressed
        // Win+E
        keys.key(win, true, false, at(1000));
        keys.key(e, true, false, at(1100));
        keys.key(e, false, false, at(1200));
        keys.key(win, true, false, at(1250));
        assert_eq!(keys.key(win, false, false, at(1300)), Next::Pass);
        // Shift+Win, and a click meanwhile
        keys.key(win, true, true, at(2000));
        assert_eq!(keys.key(win, false, false, at(2100)), Next::Pass);
        keys.key(win, true, false, at(3000));
        keys.disturb();
        assert_eq!(keys.key(win, false, false, at(3100)), Next::Pass);
        // the end of Win+L is heard by the lock screen only: the next time counts again
        keys.key(win, true, false, at(4000));
        keys.key(e, true, false, at(4100));
        keys.key(win, true, false, at(60_000));
        assert_eq!(keys.key(win, false, false, at(60_100)), Next::Open);
        // one down, the other up
        keys.key(win, true, false, at(70_000));
        assert_eq!(keys.key(right, false, false, at(70_100)), Next::Pass);
    }
}
