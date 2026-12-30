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

pub fn show(own: &[Own], on: bool) {
    for own in own {
        unsafe {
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
