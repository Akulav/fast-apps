//! The recycle bin. It is listed from its folders on the drives, which is much faster than asking Windows about each
//! file. Restoring and deleting are done by Windows, with its own questions.
//!
//! Each user has a folder in `$Recycle.Bin` on every drive. A deleted file is in there as `$R` and some letters, and a
//! small file with `$I` and the same letters says what it was called, where it was and when it was deleted.

use std::collections::HashSet;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, HWND, LocalFree};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{CreatePopupMenu, DestroyMenu, SW_SHOWNORMAL};
use windows::core::{HRESULT, HSTRING, PCSTR, PWSTR, Result, s};

use crate::listing::Item;

pub const NAME: &str = "Recycle bin";

/// Is this another way to say "recycle bin"?
pub fn is_meant(text: &str) -> bool {
    let text = text.trim_start_matches("shell:").trim_start_matches("::");
    [NAME, "RecycleBinFolder", "{645FF040-5081-101B-9F08-00AA002F954E}"].iter().any(|n| text.eq_ignore_ascii_case(n))
}

/// The user's number, as in "S-1-5-21-…".
pub fn user() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut data = [0u64; 32]; // aligned; the longest number there can be is 68 bytes
        let (into, mut size) = (Some(data.as_mut_ptr().cast()), 0);
        let read = GetTokenInformation(token, TokenUser, into, size_of_val(&data) as u32, &mut size);
        let _ = CloseHandle(token);
        read.ok()?;
        let mut text = PWSTR::null();
        ConvertSidToStringSidW((*data.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut text).ok()?;
        let user = text.to_string().ok();
        LocalFree(Some(HLOCAL(text.0.cast())));
        user
    }
}

/// The bin's folders on the drives that have one.
pub fn folders() -> Vec<PathBuf> {
    const REMOVABLE: u32 = 2;
    const FIXED: u32 = 3;
    let Some(user) = user() else { return Vec::new() };
    let mask = unsafe { GetLogicalDrives() };
    let letters = (0..26u8).filter(|i| mask >> i & 1 == 1).map(|i| format!("{}:\\", (b'A' + i) as char));
    let own = letters.filter(|l| matches!(unsafe { GetDriveTypeW(&HSTRING::from(l)) }, REMOVABLE | FIXED));
    own.map(|l| Path::new(&l).join("$Recycle.Bin").join(&user)).filter(|f| f.is_dir()).collect()
}

/// What an `$I` file says: the size, when it was deleted, and the path it had.
fn parse(data: &[u8]) -> Option<(u64, u64, PathBuf)> {
    let number = |at: usize| Some(u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?));
    // since Windows 10 the length of the path comes first; before, there were always 260 letters
    let path = match number(0)? {
        1 => data.get(24..)?,
        2 => data.get(28..)?,
        _ => return None,
    };
    let letters = path.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).take_while(|c| *c != 0);
    let path = String::from_utf16_lossy(&letters.collect::<Vec<_>>());
    (!path.is_empty()).then(|| Some((number(8)?, number(16)?, path.into())))?
}

/// Everything in one of the bin's folders.
fn list_in(folder: &Path) -> Vec<Item> {
    let entries: Vec<_> = std::fs::read_dir(folder).into_iter().flatten().flatten().collect();
    let item = |entry: &std::fs::DirEntry| {
        let name = entry.file_name().into_string().ok()?;
        let letters = name.strip_prefix("$R")?;
        let (size, deleted, was) = parse(&std::fs::read(folder.join(format!("$I{letters}"))).ok()?)?;
        let meta = entry.metadata().ok()?;
        Some(Item {
            name: crate::tab::name_of(&was),
            folder_path: was.parent().unwrap_or(&was).into(),
            folder: meta.is_dir(),
            size: Some(size),
            modified: deleted,
            // a hidden file is not pale here
            attributes: meta.file_attributes() & !crate::listing::HIDDEN,
            deleted: Some(entry.path().into()),
        })
    };
    entries.par_iter().filter_map(item).collect()
}

pub fn list() -> Vec<Item> {
    folders().iter().flat_map(|f| list_in(f)).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verb {
    Restore,
    /// Windows asks first.
    Delete,
}

/// The same as choosing this in Explorer's menu for these files, which are named by where they are in the bin.
pub fn run(hwnd: HWND, files: &[PathBuf], verb: Verb) -> std::result::Result<(), String> {
    let wanted: HashSet<String> = files.iter().map(|f| f.to_string_lossy().to_lowercase()).collect();
    let mut found: Vec<*mut ITEMIDLIST> = Vec::new();
    let done = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let done = invoke(hwnd, &wanted, verb, &mut found);
        found.iter().for_each(|id| CoTaskMemFree(Some(*id as _)));
        done
    };
    const CANCELLED: [HRESULT; 2] = [HRESULT(0x80270000u32 as i32), HRESULT(0x800704C7u32 as i32)];
    match done {
        Err(e) if !CANCELLED.contains(&e.code()) => Err(e.message()),
        _ if found.is_empty() => Err("This is no longer in the recycle bin.".into()),
        _ => Ok(()),
    }
}

unsafe fn invoke(hwnd: HWND, wanted: &HashSet<String>, verb: Verb, found: &mut Vec<*mut ITEMIDLIST>) -> Result<()> {
    unsafe {
        let id = SHGetKnownFolderIDList(&FOLDERID_RecycleBinFolder, 0, None)?;
        let bin: Result<IShellFolder> = SHBindToObject(None, id, None);
        CoTaskMemFree(Some(id as _));
        let bin = bin?;
        let mut all = None;
        let kinds = [SHCONTF_FOLDERS, SHCONTF_NONFOLDERS, SHCONTF_INCLUDEHIDDEN, SHCONTF_INCLUDESUPERHIDDEN];
        bin.EnumObjects(hwnd, kinds.iter().fold(0, |all, k| all | k.0 as u32), &mut all).ok()?;
        let Some(all) = all else { return Ok(()) };
        let mut next = [std::ptr::null_mut()];
        while found.len() < wanted.len() && all.Next(&mut next, None).is_ok() && !next[0].is_null() {
            let mut name = Default::default();
            let mut path = PWSTR::null();
            let named = bin
                .GetDisplayNameOf(next[0], SHGDN_FORPARSING, &mut name)
                .and_then(|_| StrRetToStrW(&mut name, Some(next[0]), &mut path));
            let is_wanted = named.is_ok() && wanted.contains(&path.to_string().unwrap_or_default().to_lowercase());
            CoTaskMemFree(Some(path.0 as _));
            if is_wanted {
                found.push(next[0])
            } else {
                CoTaskMemFree(Some(next[0] as _))
            }
            next[0] = std::ptr::null_mut();
        }
        if found.is_empty() {
            return Ok(());
        }
        let ids: Vec<_> = found.iter().map(|id| id.cast_const()).collect();
        let offered: IContextMenu = bin.GetUIObjectOf(hwnd, &ids, None)?;
        // some handlers only know their words once the menu was made
        let menu = CreatePopupMenu()?;
        let made = offered.QueryContextMenu(menu, 0, 1, 0x7fff, CMF_NORMAL).ok();
        let command = CMINVOKECOMMANDINFO {
            cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
            fMask: SEE_MASK_NOASYNC, // done when it returns
            hwnd,
            lpVerb: PCSTR(if verb == Verb::Restore { s!("undelete") } else { s!("delete") }.0),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let done = made.and_then(|_| offered.InvokeCommand(&command));
        let _ = DestroyMenu(menu);
        done
    }
}

/// Deletes everything in it for ever. Windows asks first.
pub fn empty(hwnd: HWND) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = SHEmptyRecycleBinW(Some(hwnd), None, 0); // an error is a "No", or an empty bin
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(version: u64, path: &str) -> Vec<u8> {
        let mut data: Vec<u8> = [version, 5000, 77].iter().flat_map(|n| n.to_le_bytes()).collect();
        let letters: Vec<u16> = path.encode_utf16().chain([0]).collect();
        if version == 2 {
            data.extend((letters.len() as u32).to_le_bytes());
        }
        data.extend(letters.iter().flat_map(|l| l.to_le_bytes()));
        data.resize(if version == 1 { 544 } else { data.len() }, 0);
        data
    }

    #[test]
    fn notes() {
        for version in [1, 2] {
            assert_eq!(parse(&note(version, "C:\\Ü\\a.txt")), Some((5000, 77, "C:\\Ü\\a.txt".into())));
        }
        assert!(parse(&note(3, "C:\\a")).is_none() && parse(&note(2, "")).is_none() && parse(&[2, 0, 0]).is_none());
        for name in ["shell:RecycleBinFolder", "::{645ff040-5081-101b-9f08-00aa002f954e}", "recycle bin"] {
            assert!(is_meant(name));
        }
        assert!(!is_meant("C:\\") && is_meant(fast_common::explorer::BIN_ADDRESS));
    }

    /// With a file of its own: into the bin, seen there, and back.
    #[test]
    fn there_and_back() {
        let top = std::env::temp_dir().join(format!("fast-files-bin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top); // of a run that was cut off
        std::fs::create_dir_all(&top).unwrap();
        let top = std::fs::canonicalize(&top).unwrap();
        let top = PathBuf::from(top.to_string_lossy().trim_start_matches(r"\\?\"));
        let file = top.join("back again.txt");
        std::fs::write(&file, "hello").unwrap();
        assert!(fast_common::shell::recycle(HWND::default(), std::slice::from_ref(&file)) && !file.exists());
        let ours = || list().into_iter().find(|i| i.folder_path == top);
        let item = ours().expect("in the bin");
        assert_eq!((item.name.as_str(), item.size, item.folder), ("back again.txt", Some(5), false));
        // its path is the one in the bin, never the one it had: another file may be there by now
        assert!(item.path() != file && item.path().exists());
        run(HWND::default(), &[item.path()], Verb::Restore).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "hello");
        assert!(ours().is_none() && run(HWND::default(), &[item.path()], Verb::Restore).is_err());
        std::fs::remove_dir_all(&top).unwrap();
    }
}
