//! What there is to know about a drive.

use std::fs::OpenOptions;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeInformationW};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::*;
use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows::Win32::System::SystemServices::FILE_READ_ONLY_VOLUME;
use windows::core::HSTRING;

use crate::erase::plain;

/// "C:" of a path on a drive.
pub fn letter(path: &Path) -> Option<String> {
    let path = plain(path);
    (path.as_bytes().get(1) == Some(&b':')).then(|| path[..2].to_uppercase())
}

/// Is it somewhere on a network?
pub fn remote(letter: &str) -> bool {
    const REMOTE: u32 = 4;
    unsafe { GetDriveTypeW(&HSTRING::from(format!("{letter}\\"))) == REMOTE }
}

/// Is it a disk or a stick of this PC that isn't write-protected?
pub fn writable(root: &Path) -> bool {
    const REMOVABLE: u32 = 2;
    const FIXED: u32 = 3;
    let (name, mut flags) = (HSTRING::from(root), 0);
    unsafe {
        matches!(GetDriveTypeW(&name), REMOVABLE | FIXED)
            && GetVolumeInformationW(&name, None, None, None, Some(&mut flags), None).is_ok()
            && flags & FILE_READ_ONLY_VOLUME == 0
    }
}

/// Does it have a disk that turns? If nobody knows: no.
pub fn turns(path: &Path) -> bool {
    let ask = || {
        let letter = letter(path)?;
        // no rights are needed to ask, and none are taken
        let drive = OpenOptions::new().access_mode(0).open(format!(r"\\.\{letter}")).ok()?;
        let question = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceSeekPenaltyProperty,
            QueryType: PropertyStandardQuery,
            ..Default::default()
        };
        let mut answer = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
        let mut got = 0;
        unsafe {
            DeviceIoControl(
                HANDLE(drive.as_raw_handle()),
                IOCTL_STORAGE_QUERY_PROPERTY,
                Some((&raw const question).cast()),
                size_of_val(&question) as u32,
                Some((&raw mut answer).cast()),
                size_of_val(&answer) as u32,
                Some(&mut got),
                None,
            )
        }
        .ok()?;
        Some(got as usize >= size_of_val(&answer) && answer.IncursSeekPenalty != 0)
    };
    ask().unwrap_or(false)
}

/// Does Windows run from this drive?
pub fn has_windows(path: &Path) -> bool {
    let mut windows = [0; 260];
    let length = unsafe { GetWindowsDirectoryW(Some(&mut windows)) } as usize;
    let windows = String::from_utf16_lossy(windows.get(..length).unwrap_or_default());
    // if that can't be told, it is treated as if it did
    letter(Path::new(&windows)).is_none_or(|w| letter(path) == Some(w))
}

/// "NTFS", "exFAT" and so on.
pub fn system(root: &Path) -> String {
    let mut name = [0; 32];
    let _ = unsafe { GetVolumeInformationW(&HSTRING::from(root), None, None, None, None, Some(&mut name)) };
    String::from_utf16_lossy(&name).trim_end_matches('\0').to_string()
}
