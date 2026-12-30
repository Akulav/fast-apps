//! What can be done to a process.

use std::path::Path;

use fast_common::{apps, shell};
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

use crate::nt;
use crate::processes::{Id, Process};

struct Open(HANDLE);

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[derive(Debug, PartialEq)]
pub enum Failed {
    /// Not there anymore, which is what was wanted.
    Gone,
    /// Windows stops with a blue screen if it ends.
    Needed,
    NotAllowed,
}

/// Opens the process that is meant, and not one that has its number by now.
fn open(id: Id, access: PROCESS_ACCESS_RIGHTS) -> Result<Open, Failed> {
    unsafe {
        let process = OpenProcess(access | PROCESS_QUERY_LIMITED_INFORMATION, false, id.0).map_err(|e| {
            if e.code() == ERROR_INVALID_PARAMETER.to_hresult() { Failed::Gone } else { Failed::NotAllowed }
        })?;
        let process = Open(process);
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        GetProcessTimes(process.0, created, exited, kernel, user).map_err(|_| Failed::NotAllowed)?;
        let created = (created.dwHighDateTime as i64) << 32 | created.dwLowDateTime as i64;
        if created == id.1 { Ok(process) } else { Err(Failed::Gone) }
    }
}

pub fn end(id: Id) -> Result<(), Failed> {
    let process = open(id, PROCESS_TERMINATE)?;
    let mut needed = BOOL(0);
    unsafe {
        if IsProcessCritical(process.0, &mut needed).is_ok() && needed.as_bool() {
            return Err(Failed::Needed);
        }
        TerminateProcess(process.0, 1).map_err(|_| Failed::NotAllowed)
    }
}

/// The window, if it is still there and still this program's: its number may be another's by now.
fn window_of(handle: isize, title: &str) -> Option<HWND> {
    let window = HWND(handle as _);
    let mut now = [0u16; 256];
    let length = unsafe { InternalGetWindowText(window, &mut now) } as usize;
    // a program may change its title, but hardly its window
    (length > 0 && (String::from_utf16_lossy(&now[..length]) == title || unsafe { IsWindowVisible(window) }.as_bool()))
        .then_some(window)
}

pub fn switch_to(handle: isize, title: &str) {
    if let Some(window) = window_of(handle, title) {
        unsafe {
            if IsIconic(window).as_bool() {
                let _ = ShowWindowAsync(window, SW_RESTORE);
            }
            let _ = SetForegroundWindow(window);
        }
    }
}

/// Asks a program to close, as its X does: it can still save, or ask.
pub fn close(handle: isize, title: &str) -> Result<(), Failed> {
    let window = window_of(handle, title).ok_or(Failed::Gone)?;
    unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.map_err(|_| Failed::NotAllowed)
}

/// Everything that a process started, and what that started, the last ones first.
pub fn below(list: &[Process], top: Id) -> Vec<Id> {
    let mut found = vec![top];
    let mut at = 0;
    while let Some(parent) = found.get(at).copied() {
        let children = list.iter().filter(|p| p.parent == parent.0 && p.id.1 >= parent.1 && !found.contains(&p.id));
        let children: Vec<Id> = children.map(|p| p.id).collect();
        found.extend(children);
        at += 1;
    }
    found.reverse();
    found
}

pub fn suspend(id: Id, on: bool) -> Result<(), Failed> {
    let process = open(id, PROCESS_SUSPEND_RESUME)?;
    if nt::suspend(process.0, on) { Ok(()) } else { Err(Failed::NotAllowed) }
}

pub const PRIORITIES: [(&str, PROCESS_CREATION_FLAGS); 6] = [
    ("Real time", REALTIME_PRIORITY_CLASS),
    ("High", HIGH_PRIORITY_CLASS),
    ("Above normal", ABOVE_NORMAL_PRIORITY_CLASS),
    ("Normal", NORMAL_PRIORITY_CLASS),
    ("Below normal", BELOW_NORMAL_PRIORITY_CLASS),
    ("Low", IDLE_PRIORITY_CLASS),
];

pub fn priority(id: Id) -> Option<usize> {
    let class = unsafe { GetPriorityClass(open(id, Default::default()).ok()?.0) };
    PRIORITIES.iter().position(|p| p.1.0 == class)
}

pub fn set_priority(id: Id, which: usize) -> Result<(), Failed> {
    let process = open(id, PROCESS_SET_INFORMATION)?;
    unsafe { SetPriorityClass(process.0, PRIORITIES[which].1) }.map_err(|_| Failed::NotAllowed)
}

/// Runs it on the cores that need least power, behind everything else.
pub fn set_efficient(id: Id, on: bool) -> Result<(), Failed> {
    let process = open(id, PROCESS_SET_INFORMATION)?;
    let speed = PROCESS_POWER_THROTTLING_EXECUTION_SPEED;
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: 1,
        ControlMask: if on { speed } else { 0 },
        StateMask: if on { speed } else { 0 },
    };
    let size = size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32;
    unsafe {
        SetProcessInformation(process.0, ProcessPowerThrottling, (&raw const state).cast(), size)
            .and_then(|_| SetPriorityClass(process.0, if on { IDLE_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS }))
            .map_err(|_| Failed::NotAllowed)
    }
}

pub fn show_file(path: &str) {
    // Fast Files would get our rights
    if shell::elevated() || !apps::FILES.start([path]) {
        shell::show_in_folder(Path::new(path));
    }
}

pub fn open_folder(path: &Path) {
    let text = path.to_string_lossy();
    if shell::elevated() || !apps::FILES.start([&*text]) {
        shell::open_plainly(&text);
    }
}

/// Windows' own Run window. Explorer shows it, so what is started has the user's rights and not ours.
pub fn run_dialog() {
    let _ = std::process::Command::new("explorer.exe").arg("shell:::{2559a1f3-21d7-11d4-bdaf-00c04f60b9f0}").spawn();
}

pub fn start_explorer() {
    let _ = std::process::Command::new("explorer.exe").spawn();
}

/// An administrator may also look at and end what belongs to others, once it says that it wants to.
pub fn use_all_rights() {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_err() {
            return;
        }
        let token = Open(token);
        let mut wanted = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
        wanted.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        if LookupPrivilegeValueW(None, SE_DEBUG_NAME, &mut wanted.Privileges[0].Luid).is_ok() {
            let _ = AdjustTokenPrivileges(token.0, false, Some(&wanted), 0, None, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_one_that_is_meant() {
        use std::process::{Command, Stdio};
        let mut child = Command::new("cmd.exe");
        let mut child = child.args(["/c", "pause"]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        // the right number with another start: someone else's
        assert_eq!(end((child.id(), 1)), Err(Failed::Gone));
        assert!(child.try_wait().unwrap().is_none());
        let mut buffer = nt::Buffer::default();
        let mut id = (0, 0);
        nt::processes(&mut buffer, |p, _, _| {
            if p.id == child.id() as usize {
                id = (p.id as u32, p.created);
            }
        });
        assert_eq!(suspend(id, true), Ok(()));
        assert_eq!(suspend(id, false), Ok(()));
        assert_eq!(set_priority(id, 4), Ok(()));
        assert_eq!(priority(id), Some(4));
        assert_eq!(end(id), Ok(()));
        assert_eq!(child.wait().unwrap().code(), Some(1));
    }

    #[test]
    fn trees() {
        let p = |id: u32, parent: u32, at: i64| Process { id: (id, at), parent, ..Default::default() };
        // 7 has the number of an ended parent, but is younger than its "child" 9
        let list = [p(1, 0, 1), p(2, 1, 2), p(3, 2, 3), p(4, 0, 1), p(7, 1, 9), p(9, 7, 4)];
        assert_eq!(below(&list, (1, 1)), [(3, 3), (7, 9), (2, 2), (1, 1)]);
    }
}
