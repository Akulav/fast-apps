//! Windows' own dialogs for choosing a file or a folder. They show a window: call them through `Cx::later`.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::core::{GUID, HSTRING, Interface, PCWSTR, Result};

/// What a dialog lists: a name, and the patterns as in "*.img;*.iso".
pub type Kinds<'a> = &'a [(&'a str, &'a str)];

fn new<T: Interface>(which: &GUID) -> Option<T> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        CoCreateInstance(which, None, CLSCTX_ALL).ok()
    }
}

/// Asks for a folder. None if the user changed their mind.
pub fn folder(hwnd: HWND, title: &str, start: Option<&Path>) -> Option<PathBuf> {
    let dialog: IFileOpenDialog = new(&FileOpenDialog)?;
    ask(hwnd, &dialog, title, start, &[], FOS_PICKFOLDERS)
}

/// Asks for a file that is there.
pub fn file(hwnd: HWND, title: &str, start: Option<&Path>, kinds: Kinds) -> Option<PathBuf> {
    let dialog: IFileOpenDialog = new(&FileOpenDialog)?;
    ask(hwnd, &dialog, title, start, kinds, FOS_FILEMUSTEXIST)
}

/// Asks where to save. Windows asks before another file is replaced.
pub fn save(hwnd: HWND, title: &str, name: &str, kinds: Kinds) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileSaveDialog = new(&FileSaveDialog)?;
        dialog.SetFileName(&HSTRING::from(name)).ok()?;
        if let Some((_, extension)) = name.rsplit_once('.') {
            dialog.SetDefaultExtension(&HSTRING::from(extension)).ok()?;
        }
        ask(hwnd, &dialog, title, None, kinds, FOS_OVERWRITEPROMPT)
    }
}

fn ask(
    hwnd: HWND,
    dialog: &impl Interface,
    title: &str,
    start: Option<&Path>,
    kinds: Kinds,
    options: FILEOPENDIALOGOPTIONS,
) -> Option<PathBuf> {
    // the lists only have to live until the dialog has read them
    let names: Vec<_> = kinds.iter().map(|(name, what)| (HSTRING::from(*name), HSTRING::from(*what))).collect();
    let list = |(name, what): &(HSTRING, HSTRING)| COMDLG_FILTERSPEC {
        pszName: PCWSTR(name.as_ptr()),
        pszSpec: PCWSTR(what.as_ptr()),
    };
    let list: Vec<_> = names.iter().map(list).collect();
    unsafe {
        let dialog: IFileDialog = dialog.cast().ok()?;
        dialog.SetOptions(dialog.GetOptions().ok()? | options | FOS_FORCEFILESYSTEM).ok()?;
        dialog.SetTitle(&HSTRING::from(title)).ok()?;
        if !list.is_empty() {
            dialog.SetFileTypes(&list).ok()?;
        }
        let place = |path: &Path| -> Result<IShellItem> { SHCreateItemFromParsingName(&HSTRING::from(path), None) };
        if let Some(Ok(start)) = start.map(place) {
            let _ = dialog.SetFolder(&start);
        }
        dialog.Show(Some(hwnd)).ok()?;
        let path = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let chosen = path.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(path.0 as _));
        chosen
    }
}
