//! Windows things several apps need: opening, the recycle bin, the clipboard, icons.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, FILETIME, GlobalFree, HANDLE, HWND};
use windows::Win32::Graphics::Gdi::*;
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
use windows::core::{HSTRING, PCWSTR, Result, w};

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

/// Runs `fill` with an empty, open clipboard.
pub fn set_clipboard(owner: Option<HWND>, fill: impl FnOnce() -> Result<()>) -> Result<()> {
    unsafe {
        OpenClipboard(owner)?;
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

/// The bytes of one format on the clipboard.
pub fn clipboard(format: u32) -> Option<Vec<u8>> {
    unsafe {
        OpenClipboard(None).ok()?;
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
}

/// The drives there are now. Asking a sleeping network drive can take seconds: not for a window's thread.
pub fn drives() -> Vec<Drive> {
    let mask = unsafe { GetLogicalDrives() };
    let letters = (0..26u8).filter(|i| mask >> i & 1 == 1).map(|i| format!("{}:\\", (b'A' + i) as char));
    letters.filter_map(|l| drive(Path::new(&l))).collect()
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
        Some(Drive { path: path.into(), label, total, free, removable })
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
