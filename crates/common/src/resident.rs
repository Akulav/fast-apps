//! Programs that stay: they start with Windows, have a hidden window that others find them by, and must be easy to end.

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE};
use windows::core::HSTRING;

use crate::apps::{self, App};
use crate::{registry, update};

/// What Windows starts when the user signs in.
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

/// Where Windows notes that the user turned one of them off in its own list.
const APPROVED: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";

/// Puts Fast Files in the place of other programs' Open and Save windows.
pub const DIALOGS: Resident =
    Resident { app: apps::FILES, argument: "--dialogs", class: "FastFilesDialogs", name: "Fast Files Dialogs" };
/// Fast Start's menu.
pub const MENU: Resident =
    Resident { app: apps::START, argument: "--menu", class: "FastStartMenu", name: "Fast Start" };
/// Hears Win+I for Fast Settings.
pub const SETTINGS: Resident =
    Resident { app: apps::SETTINGS, argument: "--keys", class: "FastSettingsKeys", name: "Fast Settings" };
/// Fast Taskbar's bar.
pub const TASKBAR: Resident =
    Resident { app: apps::TASKBAR, argument: "--bar", class: "FastTaskbarBar", name: "Fast Taskbar" };

pub struct Resident {
    pub app: App,
    pub argument: &'static str,
    /// The class of its window.
    pub class: &'static str,
    /// What it is called in the list of apps that start with Windows.
    pub name: &'static str,
}

impl Resident {
    pub fn window(&self) -> Option<HWND> {
        unsafe { FindWindowW(&HSTRING::from(self.class), None) }.ok().filter(|w| !w.is_invalid())
    }

    /// Starts it now, unless it runs already.
    pub fn start(&self) -> bool {
        self.window().is_some() || self.app.start([self.argument])
    }

    /// From now on it starts with Windows. Only an installed copy does.
    pub fn start_with_windows(&self) {
        if update::installed_in().is_some()
            && let Some(program) = self.app.path()
        {
            let command = format!("\"{}\" {}", program.display(), self.argument);
            if registry::read_text(RUN, self.name).as_deref() != Some(&command) {
                registry::write_text(RUN, self.name, &command);
            }
        }
    }

    pub fn forget(&self) {
        registry::delete_value(RUN, self.name);
        registry::delete_value(APPROVED, self.name);
    }

    /// Ends it, and it doesn't start with Windows anymore.
    pub fn quit(&self) {
        self.forget();
        let Some(window) = self.window() else { return };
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
