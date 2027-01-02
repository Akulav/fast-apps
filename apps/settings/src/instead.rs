//! Fast Settings in the place of Windows' settings app: Win+I, the two entries of the desktop's menu, and the addresses
//! Windows has for its pages (`ms-settings:display`). Only when the user asks for it, for this user only, and taken back
//! completely. What other programs open stays with Windows, and so does every page that has nothing in it here.
//!
//! A small part of the app stays in the background (`--keys`) and hears Win+I. A thread of its own does nothing else:
//! every key waits for it, so it must answer at once. It keeps no keys.

use std::cell::Cell;
use std::path::Path;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::sync::mpsc;
use std::time::Duration;

use fast_common::registry::{delete_if_empty, delete_key, read_text, write_text};
use fast_common::resident::SETTINGS as RESIDENT;
use fast_common::{apps, settings, update};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result, w};

use crate::look::TOPICS_HERE;

pub const SCHEME: &str = "ms-settings:";

/// What is asked for, the page that has it here, and the heading there. What isn't in this list opens in Windows.
const PAGES: &[(&str, &str, &str)] = &[
    ("", "Screens and sound", ""),
    ("display", "Screens and sound", "Screens"),
    ("sound", "Screens and sound", "Sound"),
    ("apps-volume", "Screens and sound", "Sound"),
    ("personalization", "Look", ""),
    ("personalization-background", "Look", "Desktop"),
    ("personalization-colors", "Look", "Look"),
    ("colors", "Look", "Look"),
    ("taskbar", "Taskbar and Start", "Windows’ taskbar"),
    ("personalization-start", "Taskbar and Start", "Windows’ Start menu"),
    ("multitasking", "Windows", ""),
    ("mousetouchpad", "Mouse and keyboard", "Mouse"),
    ("typing", "Mouse and keyboard", "Keyboard"),
    ("clipboard", "Mouse and keyboard", "Writing and copying"),
    ("network", "Network", ""),
    ("network-status", "Network", ""),
    ("network-ethernet", "Network", "Network"),
    ("network-proxy", "Network", "Proxy"),
    ("startupapps", "Programs", "Programs that start with Windows"),
    ("notifications", "Programs", "Notifications"),
    ("privacy", "Privacy", ""),
    ("privacy-general", "Privacy", "Advertising and tips"),
    ("privacy-webcam", "Privacy", "What apps may do"),
    ("privacy-microphone", "Privacy", "What apps may do"),
    ("privacy-location", "Privacy", "What apps may do"),
    ("dateandtime", "Time and formats", "Date and time"),
    ("regionformatting", "Time and formats", "How dates and numbers look"),
    ("easeofaccess", "Easier to use", ""),
    ("easeofaccess-display", "Easier to use", "Easier to see"),
    ("easeofaccess-visualeffects", "Easier to use", "Easier to see"),
    ("easeofaccess-keyboard", "Easier to use", "Easier to hear and to press"),
    ("powersleep", "Power and games", "Screen and sleep"),
    ("gaming-gamebar", "Power and games", "Games"),
    ("gaming-gamedvr", "Power and games", "Games"),
    ("gaming-gamemode", "Power and games", "Games"),
];

/// The page for an address of Windows' settings: one of `TOPICS_HERE`, and the heading on it.
pub fn page(address: &str) -> Option<(usize, &'static str)> {
    let name = address.to_ascii_lowercase();
    let name = name.strip_prefix(SCHEME)?.split('?').next()?.trim_matches('/');
    let found = PAGES.iter().find(|p| p.0 == name)?;
    Some((TOPICS_HERE.iter().position(|t| t.name == found.1)?, found.2))
}

/// The entries of the desktop's menu, and what each opens.
const DESKTOP: [(&str, &str); 2] = [("Display", "display"), ("Personalize", "personalization")];
const MENU: &str = "Software\\Classes\\DesktopBackground";

fn is_ours(command: &str) -> bool {
    command.to_ascii_lowercase().contains(apps::SETTINGS.exe)
}

fn take(menu: &str, program: &Path) -> bool {
    let mut changed = false;
    for (entry, page) in DESKTOP {
        let key = format!("{menu}\\Shell\\{entry}\\command");
        let (now, wanted) = (read_text(&key, ""), format!("\"{}\" {SCHEME}{page}", program.display()));
        // what the user or another program put there stays
        if now.as_ref().is_none_or(|n| is_ours(n)) && now.as_ref() != Some(&wanted) {
            write_text(&key, "", &wanted);
            // an empty one hides Windows' own, which would be asked first
            write_text(&key, "DelegateExecute", "");
            changed = true;
        }
    }
    changed
}

fn give(menu: &str) -> bool {
    let mut changed = false;
    for (entry, _) in DESKTOP {
        let keys = [format!("{menu}\\Shell\\{entry}\\command"), format!("{menu}\\Shell\\{entry}")];
        if read_text(&keys[0], "").is_some_and(|c| is_ours(&c)) {
            delete_key(&keys[0]);
            delete_if_empty(&keys[1]);
            changed = true;
        }
    }
    if changed {
        delete_if_empty(&format!("{menu}\\Shell"));
        delete_if_empty(menu);
    }
    changed
}

fn announce(changed: bool) {
    if changed {
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    }
}

pub fn is_on() -> bool {
    settings::SETTINGS_INSTEAD.on()
}

/// Takes the place or gives it back, whichever the user wants by now. One after the other: two quick clicks must not
/// overtake each other.
pub fn follow() {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock();
    if is_on() {
        if let Some(program) = apps::SETTINGS.path() {
            announce(take(MENU, &program));
        }
        RESIDENT.start_with_windows();
        RESIDENT.start();
    } else {
        give_back();
    }
}

/// Everything as it was. Also for the setup, and for the launcher when it removes the app.
pub fn give_back() {
    RESIDENT.quit();
    announce(give(MENU));
}

/// Marks what we send ourselves. Not the mark of Fast Start: it has to hear that the Windows key wasn't pressed alone.
const OURS: usize = 0xFA57_5E77;
/// A key that no keyboard has. Pressed together with the Windows key, it makes Windows think of a shortcut.
const NOTHING: u16 = 0xE8;
/// What the thread with the keys tells the window.
const PRESSED: u32 = WM_APP + 1;
/// Windows quietly drops a hook that once answered late, so it is renewed now and then.
const RENEW: u32 = 120_000;

static WINDOW: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    /// I is held since it was taken: its repeats and its end are ours, too.
    static TAKEN: Cell<bool> = const { Cell::new(false) };
    static HOOK: Cell<HHOOK> = const { Cell::new(HHOOK(std::ptr::null_mut())) };
}

#[derive(Debug, PartialEq)]
enum Next {
    Pass,
    /// It goes nowhere else.
    Keep,
    Open,
}

/// `windows`: is that key held, and no other of its kind?
fn next(taken: &Cell<bool>, down: bool, windows: impl Fn() -> bool) -> Next {
    match (down, taken.get()) {
        (true, true) => Next::Keep,
        (true, false) if windows() => {
            taken.set(true);
            Next::Open
        }
        (false, true) => {
            taken.set(false);
            Next::Keep
        }
        _ => Next::Pass,
    }
}

fn press_nothing() -> bool {
    let press = |flags| {
        let ki = KEYBDINPUT { wVk: VIRTUAL_KEY(NOTHING), dwFlags: flags, dwExtraInfo: OURS, ..Default::default() };
        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
    };
    let inputs = [press(KEYBD_EVENT_FLAGS(0)), press(KEYEVENTF_KEYUP)];
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) == inputs.len() as u32 }
}

unsafe extern "system" fn keyboard(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let pass = || unsafe { CallNextHookEx(None, code, w, l) };
    if code != HC_ACTION as i32 {
        return pass();
    }
    let key = unsafe { *(l.0 as *const KBDLLHOOKSTRUCT) };
    if key.vkCode != VK_I.0 as u32 || key.dwExtraInfo == OURS {
        return pass();
    }
    let down = matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
    let held = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0 as i32) } < 0;
    let windows = || (held(VK_LWIN) || held(VK_RWIN)) && !held(VK_SHIFT) && !held(VK_CONTROL) && !held(VK_MENU);
    match TAKEN.with(|taken| next(taken, down, windows)) {
        Next::Pass => pass(),
        Next::Keep => LRESULT(1),
        Next::Open => {
            // without it, letting go of the Windows key would open a Start menu
            let window = HWND(WINDOW.load(Relaxed) as _);
            if press_nothing() && unsafe { PostMessageW(Some(window), PRESSED, WPARAM(0), LPARAM(0)) }.is_ok() {
                return LRESULT(1);
            }
            TAKEN.set(false); // Windows opens its own, then
            pass()
        }
    }
}

fn renew() -> bool {
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return false };
        let Ok(new) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), Some(module.into()), 0) else { return false };
        let old = HOOK.replace(new);
        if !old.is_invalid() {
            let _ = UnhookWindowsHookEx(old);
        }
    }
    true
}

/// Listens for as long as the program runs. False if Windows doesn't allow it.
fn listen() -> bool {
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        let _ = tell.send(renew());
        SetTimer(None, 0, RENEW, None);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            if message.message == WM_TIMER {
                renew();
            }
            DispatchMessageW(&message);
        }
    });
    told.recv_timeout(Duration::from_secs(5)).unwrap_or(false)
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        PRESSED => {
            // a window that is open comes to the front (`window::hand_over`)
            if !apps::SETTINGS.start([SCHEME]) {
                fast_common::shell::open(SCHEME);
            }
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
    LRESULT(0)
}

/// The part that stays.
pub fn stay() -> Result<()> {
    // the setup starts it too, and doesn't know what the user chose
    if RESIDENT.window().is_some() || (!is_on() && update::installed_in().is_some()) {
        return Ok(());
    }
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = HSTRING::from(RESIDENT.class);
        let window = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            lpszClassName: windows::core::PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&window);
        let (name, style, own) = (w!("Fast Settings Keys"), WINDOW_STYLE::default(), Some(instance.into()));
        let hwnd = CreateWindowExW(Default::default(), &class, name, style, 0, 0, 0, 0, None, None, own, None)?;
        WINDOW.store(hwnd.0 as isize, Relaxed);
        if !listen() {
            return Ok(());
        }
        RESIDENT.start_with_windows();
        if update::installed_in().is_some()
            && let Some(program) = apps::SETTINGS.path()
        {
            announce(take(MENU, &program)); // the app may have moved
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_is_there() {
        for (name, topic, head) in PAGES {
            let (at, found) = page(&format!("{SCHEME}{name}")).unwrap();
            assert_eq!((TOPICS_HERE[at].name, found), (*topic, *head));
            assert!(head.is_empty() || TOPICS_HERE[at].groups.contains(head), "{head} is not on {topic}");
        }
        assert_eq!(page("MS-Settings:Display?x=1").map(|p| p.1), Some("Screens"));
        for other in ["ms-settings:windowsupdate", "ms-settings:nightlight", "display", "https://display"] {
            assert_eq!(page(other), None);
        }
    }

    #[test]
    fn only_with_the_windows_key() {
        let taken = Cell::new(false);
        assert_eq!(next(&taken, true, || false), Next::Pass);
        assert_eq!(next(&taken, false, || false), Next::Pass);
        assert_eq!(next(&taken, true, || true), Next::Open);
        // held, and let go after the Windows key
        assert_eq!(next(&taken, true, || true), Next::Keep);
        assert_eq!(next(&taken, false, || false), Next::Keep);
        assert_eq!(next(&taken, true, || false), Next::Pass);
    }

    /// In a key of the test's own.
    #[test]
    fn there_and_back() {
        let menu = "Software\\Akulav\\Fast Apps Test Desktop";
        delete_key(menu);
        let command = |entry: &str| read_text(&format!("{menu}\\Shell\\{entry}\\command"), "");
        write_text(&format!("{menu}\\Shell\\Display\\command"), "", "other.exe");
        let program = Path::new("C:\\My Apps\\fast-settings.exe");
        assert!(take(menu, program) && !take(menu, program));
        assert_eq!(command("Display").as_deref(), Some("other.exe"));
        let wanted = "\"C:\\My Apps\\fast-settings.exe\" ms-settings:personalization";
        assert_eq!(command("Personalize").as_deref(), Some(wanted));
        assert!(give(menu) && !give(menu));
        assert_eq!((command("Display").as_deref(), command("Personalize")), (Some("other.exe"), None));
        delete_key(menu);
        assert!(take(menu, program) && give(menu));
        assert!(!fast_common::hive::exists(&fast_common::hive::Place::new(fast_common::hive::USER, menu)));
    }
}
