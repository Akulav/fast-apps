//! The icons that other programs have next to the clock. Only Windows' own taskbar knows them, and only while it is
//! shown. So it is shown behind ours for a moment, made invisible before, and asked the way a screen reader does.

use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use fast_common::registry;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, Result, w};

use crate::{own, watch};

/// Our bar, while Windows' own lies behind it.
static BEFORE: AtomicIsize = AtomicIsize::new(0);
/// More icons than anyone picks from a menu.
const MOST: usize = 40;

/// Windows' own is needed behind ours just now, and must not be hidden.
pub fn is_needed() -> bool {
    BEFORE.load(Relaxed) != 0
}

/// What is to be done with one of the icons: a click, or a click with the right button.
pub type Choice = Option<(usize, bool)>;

#[derive(Clone)]
pub struct Icon {
    pub name: String,
    /// It is Windows' own button that shows the rest of them.
    pub more: bool,
    /// The icon itself, as a PNG.
    pub picture: Option<Vec<u8>>,
    /// What Windows calls it, if that is known: then it can stay on the bar.
    pub id: Option<String>,
}

/// What Windows remembers of an icon: how it looked, and what the program wrote under it at first.
struct Known {
    id: String,
    program: String,
    words: String,
    key: String,
}

pub const KNOWN: &str = "Control Panel\\NotifyIconSettings";

fn known() -> Vec<Known> {
    let read = |name: String| {
        let key = format!("{KNOWN}\\{name}");
        let program = registry::read_text(&key, "ExecutablePath")?;
        let program = program.rsplit('\\').next()?.trim_end_matches(".exe").trim_end_matches(".EXE").to_string();
        let words = registry::read_text(&key, "InitialTooltip").unwrap_or_default();
        Some(Known { id: name, program, words, key })
    };
    registry::names_of(HKEY_CURRENT_USER, KNOWN, true).into_iter().filter_map(read).collect()
}

/// How sure it is that this is the icon with that name. Nothing says so for certain: a program may write something else
/// by now.
fn likeness(name: &str, known: &Known) -> u32 {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let words = known.words.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    let (whole, program) = (plain(name), plain(&known.program));
    let first = |s: &str| plain(s.split_whitespace().next().unwrap_or_default());
    if !words.is_empty() && plain(words) == whole {
        3
    } else if program.len() > 2 && whole.contains(&program) {
        2
    } else if first(name).len() > 2 && first(name) == first(words) {
        1
    } else {
        0
    }
}

/// The one it most likely is, of those that have a picture.
fn recognise(name: &str, known: &[Known]) -> Option<(String, Vec<u8>)> {
    let mut fitting: Vec<_> = known.iter().map(|k| (likeness(name, k), k)).filter(|k| k.0 > 0).collect();
    fitting.sort_by_key(|k| std::cmp::Reverse(k.0));
    let picture = |k: &Known| registry::read_bytes(&k.key, "IconSnapshot").filter(|p| !p.is_empty());
    fitting.iter().find_map(|(_, k)| Some((k.id.clone(), picture(k)?)))
}

type Found = (IUIAutomationElement, String, bool);

/// Has Windows' own taskbar behind ours for as long as `work` takes. If that says so, it is shown for everyone to see then.
fn behind_ours(bar: isize, work: impl FnOnce(HWND) -> bool + Send + 'static) {
    std::thread::spawn(move || {
        // open already, perhaps from another screen's bar: that one is just closing then
        let begin = Instant::now();
        while BEFORE.compare_exchange(0, bar, Relaxed, Relaxed).is_err() {
            if begin.elapsed() > Duration::from_millis(600) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut wanted = false;
        if let Some(own) = own::find().first().map(|o| o.hwnd()) {
            own::veil(own);
            wanted = work(own);
            own::away(own);
        }
        BEFORE.store(0, Relaxed);
        if wanted { watch::peek() } else { watch::look_now() }
    });
}

/// Looks which icons there are, tells them, and waits for what is chosen. Those with an id in `without` are on the bar
/// already.
pub fn open(bar: isize, without: Vec<String>, tell: impl FnOnce(Vec<Icon>, Sender<Choice>) + Send + 'static) {
    behind_ours(bar, move |own| {
        let found = look(own, bar);
        if found.is_empty() {
            return true; // an older Windows: its own taskbar, then
        }
        let known = known();
        let icon = |found: Found| {
            let (id, picture) = if found.2 { None } else { recognise(&found.1, &known) }.unzip();
            let icon = Icon { name: once(&found.1), more: found.2, picture, id };
            (found.0, icon)
        };
        let there = |i: &(_, Icon)| i.1.id.as_ref().is_none_or(|id| !without.contains(id));
        let (elements, icons): (Vec<_>, Vec<_>) = found.into_iter().map(icon).filter(there).unzip();
        let (send, chosen) = channel();
        tell(icons, send);
        if let Some((at, right)) = wait(own, bar, &chosen)
            && let Some(element) = elements.get(at)
        {
            click(element, right, own, bar);
        }
        false
    });
}

/// A click on an icon that stays on the bar. `missing` is called if Windows doesn't have it now.
pub fn click_kept(bar: isize, id: String, right: bool, missing: impl FnOnce() + Send + 'static) {
    behind_ours(bar, move |own| {
        let known = known();
        let is = |f: &&Found| !f.2 && recognise(&f.1, &known).is_some_and(|k| k.0 == id);
        match look(own, bar).iter().find(is) {
            Some((element, ..)) => click(element, right, own, bar),
            None => missing(),
        }
        false
    });
}

fn click(element: &IUIAutomationElement, right: bool, own: HWND, bar: isize) {
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) }; // its menu has to come to the front
    let _ = press(element, right);
    stay(own, bar);
}

/// Shown, but behind our bar, whatever Explorer thinks of it.
fn behind(own: HWND, bar: isize) {
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS;
    let _ = unsafe { SetWindowPos(own, Some(HWND(bar as _)), 0, 0, 0, 0, flags) };
}

fn wait(own: HWND, bar: isize, chosen: &Receiver<Choice>) -> Choice {
    loop {
        match chosen.recv_timeout(Duration::from_millis(100)) {
            Ok(choice) => return choice,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(_) => behind(own, bar),
        }
    }
}

/// What was pressed may open something that belongs to Windows' own taskbar, and goes with it.
fn stay(own: HWND, bar: isize) {
    let begin = Instant::now();
    let opened = || unsafe {
        FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), None).is_ok_and(|w| IsWindowVisible(w).as_bool())
    };
    while begin.elapsed() < Duration::from_secs(2) || (opened() && begin.elapsed() < Duration::from_secs(60)) {
        behind(own, bar);
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn look(own: HWND, bar: isize) -> Vec<Found> {
    let Ok(automation) = (unsafe { CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) })
    else {
        return Vec::new();
    };
    // it needs a moment to know its icons again
    for _ in 0..20 {
        behind(own, bar);
        std::thread::sleep(Duration::from_millis(40));
        let icons = read(&automation, own).unwrap_or_default();
        if !icons.is_empty() {
            return icons;
        }
    }
    Vec::new()
}

fn read(automation: &IUIAutomation, own: HWND) -> Result<Vec<Found>> {
    unsafe {
        let all =
            automation.ElementFromHandle(own)?.FindAll(TreeScope_Descendants, &automation.CreateTrueCondition()?)?;
        let mut icons = Vec::new();
        for at in 0..all.Length()?.min(1000) {
            let element = all.GetElement(at)?;
            // one may go while the others are read
            let Ok(class) = element.CurrentClassName() else { continue };
            if class != "SystemTray.NormalButton" || icons.len() == MOST {
                continue;
            }
            let icon = element.CurrentAutomationId().is_ok_and(|id| id == "NotifyItemIcon");
            let name = String::from_utf16_lossy(&element.CurrentName().unwrap_or_default());
            icons.push((element, first_line(&name), !icon));
        }
        Ok(icons)
    }
}

fn press(element: &IUIAutomationElement, right: bool) -> Result<()> {
    unsafe {
        if right {
            return element.cast::<IUIAutomationElement3>()?.ShowContextMenu();
        }
        element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)?.Invoke()
    }
}

/// Windows puts a program's name before what it wrote, which often begins with the same name.
fn once(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let twice = (1..=words.len() / 2).rev().find(|n| words[..*n] == words[*n..2 * n]);
    words[twice.unwrap_or(0)..].join(" ")
}

/// Programs write whole reports there: the first line says which one it is.
pub fn first_line(name: &str) -> String {
    let line = name.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("An icon without a name");
    let short: String = line.chars().take(60).collect();
    if short.len() < line.len() { short + "…" } else { short }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_icon() {
        let icon = |program: &str, words: &str| Known {
            id: "".into(),
            program: program.into(),
            words: words.into(),
            key: "".into(),
        };
        let all = [
            icon("fast-apps", "Fast Search\nReading C: 0 %"),
            icon("claude", ""),
            icon("MSIAfterburner", "MSI Afterburner v4.6.5"),
            icon("MSIAfterburner", "MSI Afterburner v4.6.6"),
            icon("girlfriendai", "GirlfriendAI 3.6.2"),
            icon("explorer", ""),
        ];
        let best = |name: &str| {
            let (at, sure) = all.iter().map(|k| likeness(name, k)).enumerate().max_by_key(|l| l.1).unwrap();
            (sure > 0).then_some(at)
        };
        assert_eq!(best("Fast Search"), Some(0));
        assert_eq!(best("Claude"), Some(1));
        assert_eq!(best("MSI Afterburner v4.6.6"), Some(3));
        assert_eq!(best("GirlfriendAI 15.9.0 · Running"), Some(4));
        assert_eq!(best("Discord"), None);
        assert_eq!(best(""), None);
    }

    #[test]
    fn a_name_only_once() {
        assert_eq!(once("GirlfriendAI 15.9.0 GirlfriendAI 15.9.0 · Running"), "GirlfriendAI 15.9.0 · Running");
        assert_eq!(once("Fast Search"), "Fast Search");
        assert_eq!(once("Claude Claude"), "Claude");
        assert_eq!(once(""), "");
    }

    #[test]
    fn names() {
        assert_eq!(first_line("\r\n  Discord "), "Discord");
        assert_eq!(first_line("Fast Search\n3 438 336 files"), "Fast Search");
        assert_eq!(first_line(""), "An icon without a name");
        assert_eq!(first_line(&"ą".repeat(70)), "ą".repeat(60) + "…");
    }
}
