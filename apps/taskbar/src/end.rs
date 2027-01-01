//! Ending a program that no longer answers, without asking it. What isn't saved is lost, as in any task manager.

use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PWSTR};

/// Shows the windows of apps from the store, all of them at once.
const FRAME: &str = "applicationframehost.exe";

fn file_name(path: &str) -> String {
    path.rsplit('\\').next().unwrap_or(path).to_lowercase()
}

/// Folders belong to the program that also is the desktop: that one is not ended.
pub fn can(path: &str) -> bool {
    !path.is_empty() && file_name(path) != "explorer.exe"
}

fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

/// The app inside a frame of Windows'.
fn inside(frame: HWND) -> Option<u32> {
    unsafe extern "system" fn each(window: HWND, l: LPARAM) -> BOOL {
        let found = unsafe { &mut *(l.0 as *mut (u32, u32)) };
        let process = process_of(window);
        if process != 0 && process != found.0 {
            found.1 = process;
        }
        (found.1 == 0).into()
    }
    let mut found = (process_of(frame), 0u32);
    let _ = unsafe { EnumChildWindows(Some(frame), Some(each), LPARAM(&raw mut found as isize)) };
    (found.1 != 0).then_some(found.1)
}

/// Ends the programs these windows belong to, if they are still those of `path`. False if Windows didn't let one go.
pub fn end(windows: &[isize], path: &str) -> bool {
    let mut done: Vec<u32> = Vec::new();
    let mut all = true;
    for window in windows.iter().map(|w| HWND(*w as _)) {
        let mut process = process_of(window);
        if process == 0 {
            continue; // closed meanwhile
        }
        let framed = file_name(path) == FRAME;
        if framed {
            match inside(window) {
                Some(app) => process = app,
                None => {
                    all = false;
                    continue;
                }
            }
        }
        if !done.contains(&process) {
            done.push(process);
            all &= end_one(process, (!framed).then_some(path));
        }
    }
    all
}

fn end_one(process: u32, path: Option<&str>) -> bool {
    unsafe {
        let access = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION;
        let process = match OpenProcess(access, false, process) {
            Ok(process) => process,
            Err(e) => return e.code() == ERROR_INVALID_PARAMETER.to_hresult(), // gone already
        };
        let (mut text, mut length) = ([0u16; 1024], 1024);
        let name = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(text.as_mut_ptr()), &mut length);
        let name = String::from_utf16_lossy(&text[..if name.is_ok() { length as usize } else { 0 }]);
        let mut needed = BOOL(0);
        // the window's number may be another program's by now, and without some programs Windows stops
        let right = path.is_none_or(|p| p.eq_ignore_ascii_case(&name)) && can(&name);
        let critical = IsProcessCritical(process, &mut needed).is_err() || needed.as_bool();
        let ended = right && !critical && TerminateProcess(process, 1).is_ok();
        let _ = CloseHandle(process);
        ended
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_is_not_ended() {
        assert!(!can(r"C:\Windows\Explorer.EXE"));
        assert!(!can(""));
        assert!(can(r"C:\Program Files\App\app.exe"));
    }

    #[test]
    fn only_the_program_that_is_meant() {
        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert!(!end_one(child.id(), Some(r"C:\somewhere\else.exe")));
        assert!(child.try_wait().unwrap().is_none());
        assert!(end_one(child.id(), None));
        assert_eq!(child.wait().unwrap().code(), Some(1));
        assert!(end(&[0], "x.exe")); // a window that is gone
    }
}
