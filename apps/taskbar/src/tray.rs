//! The icons that other programs have next to the clock. Only Windows' own taskbar knows them, and only while it is
//! shown. So it is shown for a moment right behind ours, where nobody sees it, and asked the way a screen reader does.

use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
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

/// An icon's name, and if it is Windows' own button that shows the rest of them.
pub type Icon = (String, bool);

/// Looks which icons there are, tells them, and waits for what is chosen. Nothing is told if there are none to be had.
pub fn open(bar: isize, tell: impl FnOnce(Vec<Icon>, Sender<Choice>) + Send + 'static) {
    if BEFORE.compare_exchange(0, bar, Relaxed, Relaxed).is_err() {
        return; // it is open already
    }
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if let Some(own) = own::find().first().map(|o| o.hwnd()) {
            let icons = look(own, bar);
            if icons.is_empty() {
                BEFORE.store(0, Relaxed);
                return watch::peek(); // an older Windows: its own taskbar, then
            }
            let (send, chosen) = channel();
            tell(icons.iter().map(|i| (i.1.clone(), i.2)).collect(), send);
            if let Some((at, right)) = wait(own, bar, &chosen)
                && let Some((element, ..)) = icons.get(at)
            {
                let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) }; // its menu has to come to the front
                let _ = press(element, right);
                stay(own, bar);
            }
        }
        BEFORE.store(0, Relaxed);
        watch::look_now();
    });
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

fn look(own: HWND, bar: isize) -> Vec<(IUIAutomationElement, String, bool)> {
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

fn read(automation: &IUIAutomation, own: HWND) -> Result<Vec<(IUIAutomationElement, String, bool)>> {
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

/// Programs write whole reports there: the first line says which one it is.
fn first_line(name: &str) -> String {
    let line = name.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("An icon without a name");
    let short: String = line.chars().take(60).collect();
    if short.len() < line.len() { short + "…" } else { short }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(first_line("\r\n  Discord "), "Discord");
        assert_eq!(first_line("Fast Search\n3 438 336 files"), "Fast Search");
        assert_eq!(first_line(""), "An icon without a name");
        assert_eq!(first_line(&"ą".repeat(70)), "ą".repeat(60) + "…");
    }
}
