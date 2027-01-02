//! Turning the PC off and all that, and who is signed in.

use std::path::Path;
use std::process::Command;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::Storage::FileSystem::SearchPathW;
use windows::Win32::System::Power::{GetPwrCapabilities, SYSTEM_POWER_CAPABILITIES, SetSuspendState};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HSTRING, PWSTR, w};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Power {
    Lock,
    SignOut,
    Sleep,
    Hibernate,
    Restart,
    ShutDown,
}

/// Programs with unsaved work are asked, as with Windows' own menu: nothing is forced.
pub fn run(power: Power) {
    let shutdown = |arguments: &[&str]| {
        let _ = Command::new("shutdown.exe").args(arguments).spawn();
    };
    match power {
        Power::Lock => drop(unsafe { LockWorkStation() }),
        Power::SignOut => shutdown(&["/l"]),
        Power::Sleep => drop(unsafe { SetSuspendState(0, 0, 0) }),
        Power::Hibernate => drop(unsafe { SetSuspendState(1, 0, 0) }),
        Power::Restart => shutdown(&["/r", "/t", "0"]),
        // as Windows does it: quick to start again
        Power::ShutDown => shutdown(&["/s", "/hybrid", "/t", "0"]),
    }
}

pub fn can_hibernate() -> bool {
    let mut able = SYSTEM_POWER_CAPABILITIES::default();
    unsafe { GetPwrCapabilities(&mut able) != 0 && able.SystemS4 != 0 && able.HiberFilePresent != 0 }
}

/// The number Windows gave the user, as text.
pub fn user() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        // room for the structure and the number behind it, at an address that fits both
        let (mut data, mut length) = ([0u64; 32], 0);
        let size = size_of_val(&data) as u32;
        let read = GetTokenInformation(token, TokenUser, Some(data.as_mut_ptr().cast()), size, &mut length);
        let _ = CloseHandle(token);
        read.ok()?;
        let mut text = PWSTR::null();
        ConvertSidToStringSidW((*data.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut text).ok()?;
        let copy = String::from_utf16_lossy(text.as_wide());
        LocalFree(Some(HLOCAL(text.0 as _)));
        Some(copy)
    }
}

/// Is it written as a place on a disk? Looking there can take seconds, if the disk sleeps or is in the network.
pub fn is_path(command: &str) -> bool {
    command.contains(['\\', '/']) || command.ends_with(':')
}

/// Can this be started, as in Windows' Run window: a program Windows finds by its name, or something that exists?
pub fn runs(command: &str) -> bool {
    if command.len() < 2 {
        return false;
    }
    if is_path(command) {
        return Path::new(command).is_absolute() && Path::new(command).exists();
    }
    let mut path = [0u16; 1024];
    unsafe { SearchPathW(None, &HSTRING::from(command), w!(".exe"), Some(&mut path), None) > 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        assert!(runs("cmd") && runs("explorer.exe") && runs("C:\\Windows"));
        assert!(!runs("no such program") && !runs("C:\\no such folder") && !runs("a"));
    }

    #[test]
    fn who() {
        assert!(user().unwrap().starts_with("S-1-5-"));
    }
}
