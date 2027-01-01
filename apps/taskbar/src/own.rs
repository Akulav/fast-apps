//! Windows' own taskbars. They are only hidden, never changed: each keeps its place, so that other windows stay above
//! it, and ours lies where it was. A second process does nothing but wait for ours to end, however that happens, and
//! shows them again.

use std::sync::atomic::AtomicBool;

use fast_common::resident::TASKBAR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

/// Windows' own is wanted for a moment, for the icons that other programs have there.
pub static PEEK: AtomicBool = AtomicBool::new(false);

/// A taskbar of Windows', the screen it is on, and its place there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Own {
    pub window: isize,
    pub screen: isize,
    pub area: RECT,
}

impl Own {
    pub fn hwnd(&self) -> HWND {
        HWND(self.window as _)
    }
}

/// The one on the main screen first. None at all while Explorer starts.
pub fn find() -> Vec<Own> {
    let mut found = Vec::new();
    let mut look = |class: PCWSTR| {
        let mut last = None;
        while let Ok(window) = unsafe { FindWindowExW(None, last, class, None) } {
            let mut area = RECT::default();
            if unsafe { GetWindowRect(window, &mut area) }.is_ok() && area.right > area.left {
                let screen = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) }.0 as isize;
                found.push(Own { window: window.0 as isize, screen, area });
            }
            last = Some(window);
        }
    };
    look(w!("Shell_TrayWnd"));
    look(w!("Shell_SecondaryTrayWnd"));
    found
}

/// Those that hide by themselves, or stand upright, are not for us.
pub fn fits() -> bool {
    let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
    let hides = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) } as u32 & ABS_AUTOHIDE != 0;
    !hides && find().iter().all(|o| o.area.right - o.area.left > o.area.bottom - o.area.top)
}

/// Makes one that is hidden see-through to the last, so that it can be shown without being seen. `show` and `away` end
/// that, and so does the guard.
pub fn veil(own: HWND) {
    unsafe {
        let style = GetWindowLongPtrW(own, GWL_EXSTYLE);
        SetWindowLongPtrW(own, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as isize);
        let _ = SetLayeredWindowAttributes(own, COLORREF(0), 0, LWA_ALPHA);
    }
}

/// Only what `veil` did is undone.
fn unveil(own: HWND) {
    unsafe {
        let style = GetWindowLongPtrW(own, GWL_EXSTYLE);
        let (mut alpha, mut how) = (255, LWA_ALPHA);
        if style & WS_EX_LAYERED.0 as isize != 0
            && GetLayeredWindowAttributes(own, None, Some(&mut alpha), Some(&mut how)).is_ok()
            && how == LWA_ALPHA
            && alpha == 0
        {
            let _ = SetLayeredWindowAttributes(own, COLORREF(0), 255, LWA_ALPHA);
            SetWindowLongPtrW(own, GWL_EXSTYLE, style & !(WS_EX_LAYERED.0 as isize));
        }
    }
}

/// Hides one that was shown behind a veil, which is lifted only once it is really gone.
pub fn away(own: HWND) {
    unsafe {
        let _ = ShowWindowAsync(own, SW_HIDE);
        for _ in 0..50 {
            if !IsWindowVisible(own).as_bool() {
                return unveil(own);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

pub fn show(own: &[Own], on: bool) {
    for own in own {
        unsafe {
            if on {
                unveil(own.hwnd());
            }
            if IsWindowVisible(own.hwnd()).as_bool() != on {
                // never waits for Explorer
                let _ = ShowWindowAsync(own.hwnd(), if on { SW_SHOWNA } else { SW_HIDE });
            }
        }
    }
}

/// Starts the process that looks after ours. Without it nothing is hidden.
pub fn guarded() -> bool {
    let Ok(program) = std::env::current_exe() else { return false };
    std::process::Command::new(program).args(["--guard", &std::process::id().to_string()]).spawn().is_ok()
}

/// Waits for the bar to end, and shows Windows' own again, unless another bar of ours is there by then.
pub fn guard(process: u32) {
    unsafe {
        if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, process) {
            WaitForSingleObject(process, INFINITE);
            let _ = CloseHandle(process);
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(400));
    if TASKBAR.window().is_none() {
        show(&find(), true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a window of the test's own, which nobody sees.
    #[test]
    fn a_veil_is_lifted_again() {
        unsafe {
            let style = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let (x, y) = (-30000, -30000);
            let window =
                CreateWindowExW(style, w!("Static"), None, WS_POPUP, x, y, 10, 10, None, None, None, None).unwrap();
            let look = || GetWindowLongPtrW(window, GWL_EXSTYLE);
            let before = look();
            let alpha = || {
                let mut alpha = 77;
                GetLayeredWindowAttributes(window, None, Some(&mut alpha), None).is_ok().then_some(alpha)
            };
            veil(window);
            assert_eq!(alpha(), Some(0));
            // whoever shows it, the guard included, shows it so that it can be seen
            let own = Own { window: window.0 as isize, screen: 0, area: RECT::default() };
            show(&[own], true);
            assert_eq!((look() & WS_EX_LAYERED.0 as isize, alpha()), (0, None));
            veil(window);
            away(window);
            assert_eq!(look(), before);
            // one that is see-through for another reason is left alone
            SetWindowLongPtrW(window, GWL_EXSTYLE, before | WS_EX_LAYERED.0 as isize);
            SetLayeredWindowAttributes(window, COLORREF(0), 200, LWA_ALPHA).unwrap();
            unveil(window);
            assert_eq!(alpha(), Some(200));
            let _ = DestroyWindow(window);
        }
    }
}
