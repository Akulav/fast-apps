//! Windows things several apps need: opening, the recycle bin, the clipboard, icons.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, FILETIME, GlobalFree, HANDLE, HWND, LPARAM};
use windows::Win32::Globalization::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::EnhancedStorage::PKEY_Link_TargetParsingPath;
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, GetProcessTimes, INFINITE, WaitForSingleObject,
};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR, Result, w};

/// Opens a web page, a file or a folder with the app Windows has for it.
pub fn open(address: &str) {
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(address), None, None, SW_SHOWNORMAL) };
}

/// Moves files to the recycle bin; Windows asks first only where there is none. True if they are gone.
pub fn recycle(hwnd: HWND, paths: &[PathBuf]) -> bool {
    let from: Vec<u16> = paths.iter().flat_map(|p| p.as_os_str().encode_wide().chain([0])).chain([0]).collect();
    let mut op = SHFILEOPSTRUCTW {
        hwnd,
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING).0 as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() }
}

/// Something Explorer's menu offers for a file or a drive, by the name Windows has for it, such as "print" or "eject".
/// False if there is no such thing for this one.
pub fn verb(hwnd: HWND, path: &Path, verb: &str) -> bool {
    let (file, verb) = (HSTRING::from(path), HSTRING::from(verb));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_FLAG_NO_UI,
        hwnd,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.is_ok()
}

pub fn show_in_folder(path: &Path) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let item = ILCreateFromPathW(&HSTRING::from(path));
        if !item.is_null() {
            let _ = SHOpenFolderAndSelectItems(item, None, 0);
            ILFree(Some(item));
        }
    }
}

/// Windows' own window about a file, a folder or a drive. Not for apps of the Start menu without a file.
pub fn properties(hwnd: HWND, path: &Path) {
    let _ = unsafe { SHObjectProperties(Some(hwnd), SHOP_FILEPATH, &HSTRING::from(path), None) };
}

/// Takes over a text that Windows made for us, and frees Windows' copy.
///
/// # Safety
/// `text` must come from a call that says to free it with `CoTaskMemFree`, and must not be used afterwards.
pub unsafe fn take_text(text: PWSTR) -> OsString {
    if text.is_null() {
        return OsString::new();
    }
    unsafe {
        let copy = OsString::from_wide(text.as_wide());
        CoTaskMemFree(Some(text.0 as _));
        copy
    }
}

/// Where one of Windows' own folders is, such as `FOLDERID_Downloads`: the user may have moved it.
pub fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok().map(|p| take_text(p).into()) }
}

/// The folders everybody has: name, symbol, and where each is.
pub fn known_folders() -> Vec<(&'static str, &'static str, PathBuf)> {
    let folders: [(&str, &str, &GUID); 6] = [
        ("Desktop", "\u{E8FC}", &FOLDERID_Desktop),
        ("Downloads", "\u{E896}", &FOLDERID_Downloads),
        ("Documents", "\u{E8A5}", &FOLDERID_Documents),
        ("Pictures", "\u{E8B9}", &FOLDERID_Pictures),
        ("Music", "\u{E8D6}", &FOLDERID_Music),
        ("Videos", "\u{E8B2}", &FOLDERID_Videos),
    ];
    folders.into_iter().filter_map(|(name, symbol, id)| Some((name, symbol, known_folder(id)?))).collect()
}

/// The apps as the Start menu has them: what Windows calls each, and its name. `wanted` looks at the first and saves
/// asking for the names of the others. Needs COM, and takes some tens of milliseconds.
pub fn installed_apps(wanted: impl Fn(&str) -> bool) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut read = || unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        let text =
            |item: &IShellItem, kind| item.GetDisplayName(kind).map(|t| take_text(t).to_string_lossy().into_owned());
        loop {
            let (mut some, mut count) = ([const { None }; 32], 0);
            items.Next(&mut some, Some(&mut count))?;
            for item in some.into_iter().flatten() {
                let Some(id) = text(&item, SIGDN_PARENTRELATIVEPARSING).ok().filter(|id| wanted(id)) else { continue };
                let Ok(name) = text(&item, SIGDN_NORMALDISPLAY) else { continue };
                found.push((id, name));
            }
            if count == 0 {
                return Result::Ok(());
            }
        }
    };
    let _ = read(); // what was found until then is worth showing
    found
}

/// The file or folder that a shortcut or an app of the Start menu opens. Needs COM.
pub fn link_target(place: &OsStr) -> Option<PathBuf> {
    unsafe {
        let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(place), None).ok()?;
        let path = PathBuf::from(take_text(item.GetString(&PKEY_Link_TargetParsingPath).ok()?));
        path.is_absolute().then_some(path)
    }
}

/// Does this program have an administrator's rights?
pub fn elevated() -> bool {
    unsafe { IsUserAnAdmin() }.as_bool()
}

/// Opens something with the user's own rights, also from a program that has an administrator's: through Explorer.
pub fn open_plainly(address: &str) {
    if elevated() {
        let _ = std::process::Command::new("explorer.exe").arg(address).spawn();
    } else {
        open(address);
    }
}

/// Starts this program again as administrator, after Windows asked the user. False if they said no.
pub fn restart_elevated(hwnd: HWND, arguments: &str) -> bool {
    let Ok(program) = std::env::current_exe() else { return false };
    let (program, arguments) = (HSTRING::from(program.as_path()), HSTRING::from(arguments));
    let started = unsafe { ShellExecuteW(Some(hwnd), w!("runas"), &program, &arguments, None, SW_SHOWNORMAL) };
    started.0 as usize > 32
}

/// Runs a program as administrator, after Windows asked the user, and waits for it. None if they said no.
pub fn run_elevated(program: &Path, arguments: &str) -> Option<u32> {
    let (file, arguments) = (HSTRING::from(program), HSTRING::from(arguments));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut info).ok()?;
        let mut code = 1;
        WaitForSingleObject(info.hProcess, INFINITE);
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        Some(code)
    }
}

/// Opens the clipboard. Only one program can have it at a time, and those that keep a history look into it after every
/// change: they are done within moments.
fn open_clipboard(owner: Option<HWND>) -> Result<()> {
    for _ in 0..10 {
        if unsafe { OpenClipboard(owner) }.is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    unsafe { OpenClipboard(owner) }
}

/// Runs `fill` with an empty, open clipboard.
pub fn set_clipboard(owner: Option<HWND>, fill: impl FnOnce() -> Result<()>) -> Result<()> {
    unsafe {
        open_clipboard(owner)?;
        let done = EmptyClipboard().and_then(|_| fill());
        let _ = CloseClipboard();
        done
    }
}

/// Puts data on the clipboard opened by `set_clipboard`.
pub fn put(format: u32, data: &[u8]) -> Result<()> {
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, data.len())?;
        let target = GlobalLock(memory);
        if target.is_null() {
            let error = windows::core::Error::from_thread();
            let _ = GlobalFree(Some(memory));
            return Err(error);
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), target.cast(), data.len());
        let _ = GlobalUnlock(memory);
        match SetClipboardData(format, Some(HANDLE(memory.0))) {
            Ok(_) => Ok(()), // the clipboard owns it now
            Err(e) => {
                let _ = GlobalFree(Some(memory));
                Err(e)
            }
        }
    }
}

pub fn copy_text(text: &str) {
    let data: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    let _ = set_clipboard(None, || put(CF_UNICODETEXT.0 as u32, &data));
}

/// Is there something of this format on the clipboard? Doesn't open it.
pub fn on_clipboard(format: u32) -> bool {
    unsafe { IsClipboardFormatAvailable(format) }.is_ok()
}

pub fn has_clipboard_text() -> bool {
    on_clipboard(CF_UNICODETEXT.0 as u32)
}

/// The bytes of one format on the clipboard.
pub fn clipboard(format: u32) -> Option<Vec<u8>> {
    if !on_clipboard(format) {
        return None;
    }
    unsafe {
        open_clipboard(None).ok()?;
        let data = GetClipboardData(format).ok().and_then(|handle| {
            let memory = windows::Win32::Foundation::HGLOBAL(handle.0);
            let source = GlobalLock(memory);
            if source.is_null() {
                return None;
            }
            let data = std::slice::from_raw_parts(source.cast::<u8>(), GlobalSize(memory)).to_vec();
            let _ = GlobalUnlock(memory);
            Some(data)
        });
        let _ = CloseClipboard();
        data
    }
}

pub fn clipboard_text() -> Option<String> {
    let data = clipboard(CF_UNICODETEXT.0 as u32)?;
    let text: Vec<u16> =
        data.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).take_while(|c| *c != 0).collect();
    Some(String::from_utf16_lossy(&text))
}

/// The data of a CF_HDROP: files on their way through the clipboard.
pub fn file_list(paths: &[PathBuf]) -> Vec<u8> {
    // DROPFILES: offset of the names, a point and a flag we leave at 0, "the names are UTF-16"
    let mut data: Vec<u8> = [20u32, 0, 0, 0, 1].iter().flat_map(|v| v.to_le_bytes()).collect();
    for path in paths {
        data.extend(path.as_os_str().encode_wide().chain([0]).flat_map(u16::to_le_bytes));
    }
    data.extend([0, 0]);
    data
}

/// Width, height and BGRA pixels multiplied by their alpha.
pub type Pixels = (u32, u32, Vec<u8>);

/// An icon that is kept as a PNG.
pub fn png_icon(data: &[u8]) -> Option<Pixels> {
    if !data.starts_with(b"\x89PNG") {
        return None;
    }
    unsafe {
        let icon = CreateIconFromResourceEx(data, true, 0x30000, 0, 0, LR_DEFAULTCOLOR).ok()?;
        let pixels = icon_pixels(icon);
        let _ = DestroyIcon(icon);
        pixels
    }
}

fn multiply(data: &mut [u8]) {
    for p in data.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        (0..3).for_each(|i| p[i] = (p[i] as u32 * a / 255) as u8);
    }
}

/// The pixels of a bitmap. One without any transparency information becomes opaque.
pub fn bitmap_pixels(bitmap: HBITMAP) -> Option<Pixels> {
    let mut pixels = read_bitmap(bitmap)?;
    // Windows gives both kinds and doesn't say which: a colour above its alpha can't have been multiplied
    if pixels.2.as_chunks::<4>().0.iter().any(|p| p[..3].iter().any(|v| *v > p[3])) {
        multiply(&mut pixels.2);
    }
    Some(pixels)
}

fn read_bitmap(bitmap: HBITMAP) -> Option<Pixels> {
    unsafe {
        let mut info = BITMAP::default();
        let size = size_of::<BITMAP>() as i32;
        (GetObjectW(HGDIOBJ(bitmap.0), size, Some((&raw mut info).cast())) != 0).then_some(())?;
        let (width, height) = (info.bmWidth, info.bmHeight.checked_abs()?);
        // GetDIBits writes as much as the size says: counted without overflowing
        let bytes = usize::try_from(width).ok()?.checked_mul(height as usize)?.checked_mul(4)?;
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // from the top
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; bytes];
        let screen = GetDC(None);
        let target = Some(pixels.as_mut_ptr().cast());
        let lines = GetDIBits(screen, bitmap, 0, height as u32, target, &mut header, DIB_RGB_COLORS);
        ReleaseDC(None, screen);
        (lines == height).then_some(())?;
        let pixel = pixels.as_chunks_mut::<4>().0;
        if pixel.iter().all(|p| p[3] == 0) {
            pixel.iter_mut().for_each(|p| p[3] = 255);
        }
        Some((width as u32, height as u32, pixels))
    }
}

/// The pixels of an icon.
pub fn icon_pixels(icon: HICON) -> Option<Pixels> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(icon, &mut info).ok()?;
        let pixels = read_bitmap(info.hbmColor);
        let _ = DeleteObject(HGDIOBJ(info.hbmColor.0));
        let _ = DeleteObject(HGDIOBJ(info.hbmMask.0));
        let (w, h, mut data) = pixels?;
        multiply(&mut data);
        Some((w, h, data))
    }
}

/// Where Fast Files puts copies of what is opened inside an archive.
pub fn copies_folder() -> PathBuf {
    std::env::temp_dir().join("Fast Files")
}

fn files_below(folder: &Path, each: &mut dyn FnMut(&Path, &std::fs::Metadata)) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            files_below(&entry.path(), each);
        }
        each(&entry.path(), &meta);
    }
}

fn protect(file: &Path, meta: &std::fs::Metadata, on: bool) {
    let mut permissions = meta.permissions();
    permissions.set_readonly(on);
    let _ = std::fs::set_permissions(file, permissions);
}

/// Makes every file in a folder read-only.
pub fn write_protect(folder: &Path) {
    files_below(folder, &mut |path, meta| {
        if meta.is_file() {
            protect(path, meta, true);
        }
    });
}

/// Deletes the copies made longer than `age` ago. What someone changed or added there stays: it is no longer read-only,
/// or never was.
pub fn clean_copies(age: std::time::Duration) {
    let top = copies_folder();
    for entry in std::fs::read_dir(&top).into_iter().flatten().flatten() {
        let old = |m: std::fs::Metadata| m.modified().ok()?.elapsed().ok().filter(|e| *e >= age);
        if entry.metadata().ok().and_then(old).is_none() {
            continue;
        }
        if entry.file_name().to_string_lossy().starts_with("work-") {
            let _ = std::fs::remove_dir_all(entry.path()); // left by a program that was ended half-way
            continue;
        }
        files_below(&entry.path(), &mut |path, meta| {
            if meta.is_dir() {
                let _ = std::fs::remove_dir(path); // only when it is empty
            } else if meta.permissions().readonly() {
                protect(path, meta, false);
                if std::fs::remove_file(path).is_err() {
                    protect(path, meta, true); // still open somewhere
                }
            }
        });
        let _ = std::fs::remove_dir(entry.path());
    }
    let _ = std::fs::remove_dir(&top);
}

/// The room left on the drive a folder is on.
pub fn free_space(folder: &Path) -> Option<u64> {
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(folder), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

/// A drive, for lists of drives.
#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    /// "C:\\"
    pub path: PathBuf,
    pub label: String,
    pub total: u64,
    pub free: u64,
    pub removable: bool,
    /// A folder of another PC.
    pub network: bool,
}

/// The drives there are now. Asking a sleeping network drive can take seconds: not for a window's thread.
pub fn drives() -> Vec<Drive> {
    letters().iter().filter_map(|l| drive(l)).collect()
}

/// Those of this PC itself, which answer at once.
pub fn own_drives() -> Vec<Drive> {
    letters().iter().filter(|l| !is_remote(l)).filter_map(|l| drive(l)).collect()
}

fn letters() -> Vec<PathBuf> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask >> i & 1 == 1).map(|i| format!("{}:\\", (b'A' + i) as char).into()).collect()
}

fn is_remote(path: &Path) -> bool {
    const REMOTE: u32 = 4;
    unsafe { GetDriveTypeW(&HSTRING::from(path)) == REMOTE }
}

/// One drive, as in "C:\\".
pub fn drive(path: &Path) -> Option<Drive> {
    const REMOVABLE: u32 = 2;
    let (name, mut label) = (HSTRING::from(path), [0u16; 64]);
    let (mut total, mut free) = (0, 0);
    unsafe {
        // an empty card reader has no size
        GetDiskFreeSpaceExW(&name, Some(&mut free), Some(&mut total), None).ok()?;
        let _ = GetVolumeInformationW(&name, Some(&mut label), None, None, None, None);
        let label = String::from_utf16_lossy(&label).trim_end_matches('\0').to_string();
        let removable = GetDriveTypeW(&name) == REMOVABLE;
        let label = if label.is_empty() { "Drive".into() } else { label };
        Some(Drive { path: path.into(), label, total, free, removable, network: is_remote(path) })
    }
}

/// The bar on a window's button in the taskbar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Taskbar {
    Nothing,
    /// Something is going on, but nobody knows how long.
    Busy,
    /// A part between 0 and 1.
    Part(f32),
    Paused(f32),
}

/// Shows how far something is on the window's button in the taskbar. For the window's own thread.
pub fn on_taskbar(hwnd: HWND, bar: Taskbar) {
    thread_local!(static LIST: Option<ITaskbarList3> = unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok() });
    LIST.with(|list| {
        let Some(list) = list else { return };
        let (state, part) = match bar {
            Taskbar::Nothing => (TBPF_NOPROGRESS, None),
            Taskbar::Busy => (TBPF_INDETERMINATE, None),
            Taskbar::Part(part) => (TBPF_NORMAL, Some(part)),
            Taskbar::Paused(part) => (TBPF_PAUSED, Some(part)),
        };
        unsafe {
            let _ = list.SetProgressState(hwnd, state);
            if let Some(part) = part {
                let _ = list.SetProgressValue(hwnd, (part * 1000.0) as u64, 1000);
            }
        }
    });
}

/// Sorts by name the way Explorer does: "a2" before "a10", and as the user's language wants it.
///
/// Explorer's own comparison (`StrCmpLogicalW`) skips over some signs, so three names can each come before the next in a
/// circle. Rust's sorting may panic on that. A key for each name has a clear order, and is only made once.
pub fn sort_by_name<T>(items: &mut [T], name: impl Fn(&T) -> &OsStr) {
    items.sort_by_cached_key(|item| {
        let name: Vec<u16> = name(item).encode_wide().collect();
        (name_key(&name), name)
    });
}

fn name_key(name: &[u16]) -> Vec<u8> {
    const FLAGS: u32 =
        LCMAP_SORTKEY | SORT_DIGITSASNUMBERS.0 | NORM_IGNORECASE.0 | NORM_IGNOREKANATYPE.0 | NORM_IGNOREWIDTH.0;
    // null: the user's language
    let map = |to| unsafe { LCMapStringEx(PCWSTR::null(), FLAGS, name, to, None, None, LPARAM(0)) }.max(0) as usize;
    // for a key Windows counts bytes, also those of the room for it: there are two for each it asks for
    let mut key = vec![0u16; map(None)];
    let length = map(Some(&mut key));
    key.iter().flat_map(|unit| unit.to_ne_bytes()).take(length).collect()
}

/// Now, in 100 ns since 1601, like the times of files.
pub fn now() -> u64 {
    const FROM_1601: u64 = 11_644_473_600;
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    FROM_1601 * 10_000_000 + since.as_nanos() as u64 / 100
}

/// Milliseconds since Windows started this program, for measuring.
pub fn since_launch() -> f64 {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    let _ = unsafe { GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) };
    let now = unsafe { GetSystemTimePreciseAsFileTime() };
    let ticks = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    ticks(now).saturating_sub(ticks(*created)) as f64 / 10_000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keys put names in the order Explorer has them.
    #[test]
    fn names_like_explorer() {
        let names = [
            "a1.jpg",
            "a2.jpg",
            "a10.jpg",
            "A11.jpg",
            "a 3.jpg",
            "a_3.jpg",
            "a-3.jpg",
            "IMG_0002.JPG",
            "IMG_0010 (2).JPG",
            "IMG_0010.JPG",
            "img_0100.jpg",
            "ä.png",
            "z.png",
            "Zug.png",
            "b.png",
            "1.png",
            "02.png",
            "10.png",
            "(1).png",
            "[x].png",
            "Привет.png",
            "日本.png",
            "2024-05-31 18.20.00.jpg",
            "2024-05-31 18.3.00.jpg",
            "co-op.png",
            "coop.png",
            "it's.png",
            "its.png",
            "~x.png",
            "#1.png",
            "a.b.png",
            "a.png",
        ];
        let key = |name: &str| name_key(&name.encode_utf16().collect::<Vec<_>>());
        for (a, b) in names.iter().flat_map(|a| names.iter().map(move |b| (a, b))) {
            let theirs = unsafe { StrCmpLogicalW(&HSTRING::from(*a), &HSTRING::from(*b)) }.cmp(&0);
            assert_eq!(key(a).cmp(&key(b)), theirs, "{a} {b}");
        }
    }
}
