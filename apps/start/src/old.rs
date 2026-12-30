//! Windows' own Start menu and search window. Both wait in memory even when nobody opens them. While ours takes their
//! place they are ended.
//!
//! Nothing in Windows is changed for that. Explorer starts each again a few times, two seconds apart, and then lets it be
//! for a while; it can still come back hours later. So they are ended until they stay away, and looked for again when
//! another window comes to the front, once a minute at most: while nobody uses the PC that costs nothing.

use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use fast_common::shell;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::FOLDERID_Windows;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::PWSTR;

/// Does ours stand in for them completely, however Start is opened?
pub static REPLACED: AtomicBool = AtomicBool::new(false);

/// The programs, and the folders of Windows' own apps they are in.
const PROGRAMS: [(&str, &str); 3] = [
    ("StartMenuExperienceHost.exe", "Microsoft.Windows.StartMenuExperienceHost_cw5n1h2txyewy"),
    ("SearchHost.exe", "MicrosoftWindows.Client.CBS_cw5n1h2txyewy"),
    // Windows 10
    ("SearchApp.exe", "Microsoft.Windows.Search_cw5n1h2txyewy"),
];
/// Each stays away once none came back for so long.
const GONE: Duration = Duration::from_secs(6);
/// A Windows that never gives up must not be fought.
const MOST: usize = 10;
/// Milliseconds between two looks.
const PAUSE: u64 = 60_000;

struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn session(process: u32) -> Option<u32> {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(process, &mut session) }.ok().map(|_| session)
}

/// The processes with these names that belong to the user's session, and which of the names it is.
fn running(names: &[&str]) -> Vec<(usize, u32)> {
    let own = session(std::process::id());
    let mut found = Vec::new();
    unsafe {
        let Ok(all) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map(Owned) else { return found };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(all.0, &mut entry);
        while more.is_ok() {
            let length = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            let id = entry.th32ProcessID;
            let program = String::from_utf16_lossy(&entry.szExeFile[..length]);
            if let Some(which) = names.iter().position(|n| program.eq_ignore_ascii_case(n))
                && session(id) == own
            {
                found.push((which, id));
            }
            more = Process32NextW(all.0, &mut entry);
        }
    }
    found
}

fn program_of(process: &Owned) -> Option<PathBuf> {
    let (mut path, mut length) = ([0u16; 1024], 1024);
    unsafe { QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length) }.ok()?;
    Some(std::ffi::OsString::from_wide(&path[..length as usize]).into())
}

/// Is this Windows' own, and not another program with its name?
fn is_windows_own(program: &Path, windows: &Path, which: usize) -> bool {
    let (name, folder) = PROGRAMS[which];
    program.as_os_str().eq_ignore_ascii_case(windows.join("SystemApps").join(folder).join(name).as_os_str())
}

/// Another window came to the front: a good moment to look if one of them is back. Returns at once.
pub fn look_again() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = unsafe { GetTickCount64() };
    if REPLACED.load(Relaxed) && now.saturating_sub(LAST.load(Relaxed)) > PAUSE {
        LAST.store(now, Relaxed);
        std::thread::spawn(end);
    }
}

/// Ends them until they stay away. Takes some seconds: not on a window's thread.
pub fn end() {
    static ONE: Mutex<()> = Mutex::new(());
    let Ok(_one) = ONE.try_lock() else { return };
    let names = PROGRAMS.map(|p| p.0);
    // mostly there are none, and one look is all
    if running(&names).is_empty() {
        return;
    }
    let Some(windows) = shell::known_folder(&FOLDERID_Windows) else { return };
    let (mut seen, mut ended) = (Instant::now(), [0; PROGRAMS.len()]);
    while REPLACED.load(Relaxed) && seen.elapsed() < GONE {
        for (which, id) in running(&names) {
            let mut front = 0;
            unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut front)) };
            // somebody is using it: over the window of an administrator only Windows' own opens
            if front != id && ended[which] < MOST && end_process(id, &windows, which) {
                ended[which] += 1;
                seen = Instant::now();
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn end_process(id: u32, windows: &Path, which: usize) -> bool {
    let rights = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION;
    let Ok(process) = unsafe { OpenProcess(rights, false, id) }.map(Owned) else { return false };
    let own = program_of(&process).is_some_and(|p| is_windows_own(&p, windows, which));
    own && unsafe { TerminateProcess(process.0, 0) }.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_windows_own() {
        let windows = Path::new("C:\\Windows");
        for (which, (name, folder)) in PROGRAMS.into_iter().enumerate() {
            let own = |path: String| is_windows_own(Path::new(&path), windows, which);
            assert!(own(format!("c:\\windows\\systemapps\\{folder}\\{name}")));
            assert!(!own(format!("C:\\Users\\Me\\{name}")));
            assert!(!own(format!("D:\\Windows\\SystemApps\\{folder}\\{name}")));
        }
    }

    #[test]
    fn finds_processes() {
        let own = std::env::current_exe().unwrap();
        let name = own.file_name().unwrap().to_str().unwrap();
        assert!(running(&["no such program.exe", name]).contains(&(1, std::process::id())));
        assert!(running(&["no such program.exe"]).is_empty());
    }
}
