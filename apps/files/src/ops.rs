//! Doing things with files. Copying, moving and deleting is Windows' own code (`IFileOperation`): its questions about files
//! with the same name, its permission prompt and the recycle bin work as everywhere else. Only how far it is, we show.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use fast_common::shell;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, GetLongPathNameW, MOVE_FILE_FLAGS, MoveFileExW};
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::{GetClipboardSequenceNumber, RegisterClipboardFormatW};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::{MK_CONTROL, MK_LBUTTON, MK_SHIFT, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, GUID, HRESULT, HSTRING, Interface, PCSTR, PCWSTR, Ref, Result, w};
use windows_core::implement;

use crate::archive;
use crate::progress::{Reporter, Transfer};

#[derive(Clone, Debug)]
pub enum Op {
    Copy {
        files: Vec<PathBuf>,
        to: PathBuf,
    },
    Move {
        files: Vec<PathBuf>,
        to: PathBuf,
    },
    /// To the recycle bin, or for ever.
    Delete {
        files: Vec<PathBuf>,
        forever: bool,
    },
    Rename {
        file: PathBuf,
        name: String,
    },
    /// Several files get one name and a number each; everyone keeps its extension.
    RenameAll {
        files: Vec<PathBuf>,
        stem: String,
    },
    NewFolder {
        inside: PathBuf,
        name: String,
    },
    NewFile {
        inside: PathBuf,
        name: String,
    },
}

/// The name of a file when several are renamed.
pub fn numbered(file: &Path, stem: &str, number: usize) -> String {
    // in an archive nobody can ask: what looks like an extension is one
    let extension = file.extension().filter(|_| !file.is_dir());
    let extension = extension.map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    format!("{stem} ({number}){extension}")
}

/// How to take an operation back.
#[derive(Clone, Debug, PartialEq)]
pub enum Undo {
    /// From where, and to where.
    Moved(Vec<(PathBuf, PathBuf)>),
    /// Into the recycle bin, from here.
    Deleted(Vec<PathBuf>),
    /// Out of the recycle bin again.
    Restored(Vec<PathBuf>),
}

impl Undo {
    /// The files as they will be called when it is taken back.
    pub fn files(&self) -> Vec<PathBuf> {
        match self {
            Undo::Moved(pairs) => pairs.iter().map(|p| p.0.clone()).collect(),
            Undo::Deleted(files) | Undo::Restored(files) => files.clone(),
        }
    }

    pub fn doing(&self) -> &'static str {
        match self {
            Undo::Moved(_) => "Moving back",
            Undo::Deleted(_) => "Restoring",
            Undo::Restored(_) => "Deleting",
        }
    }
}

fn item(path: &Path) -> Result<IShellItem> {
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path), None) }
}

/// Carries out an operation and waits for it. Call it on a thread of its own. Returns how to undo it.
pub fn run(owner: HWND, op: &Op, shown: Option<&Arc<Transfer>>) -> std::result::Result<Option<Undo>, String> {
    // Windows calls having nothing to do a catastrophic failure
    if let Op::Copy { files, .. } | Op::Move { files, .. } | Op::Delete { files, .. } | Op::RenameAll { files, .. } = op
        && files.is_empty()
    {
        return Ok(None);
    }
    if let Op::NewFile { inside, name } = op {
        return std::fs::File::create_new(inside.join(name)).map(|_| None).map_err(|e| e.to_string());
    }
    // looked up now: afterwards nobody can tell a folder from a file
    let renamed: Vec<(PathBuf, PathBuf)> = match op {
        Op::RenameAll { files, stem } => {
            let new = |(i, f): (usize, &PathBuf)| (f.clone(), f.with_file_name(numbered(f, stem, i + 1)));
            files.iter().enumerate().map(new).collect()
        }
        _ => Vec::new(),
    };
    let done = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        (|| {
            let work: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            work.SetOwnerWindow(owner)?;
            if let Some(shown) = shown {
                let reporter: IOperationsProgressDialog = Reporter(shown.clone()).into();
                work.SetProgressDialog(&reporter)?;
            }
            let mut flags = FOF_NOCONFIRMMKDIR;
            match op {
                Op::Copy { files, to } => {
                    let target = item(to)?;
                    for file in files {
                        // a copy next to the original gets a new name instead of a question
                        if file.parent() == Some(to) {
                            flags |= FOF_RENAMEONCOLLISION;
                        }
                        work.CopyItem(&item(file)?, &target, None, None)?;
                    }
                }
                Op::Move { files, to } => {
                    let target = item(to)?;
                    for file in files {
                        work.MoveItem(&item(file)?, &target, None, None)?;
                    }
                }
                Op::Delete { files, forever } => {
                    // for ever: Windows asks. To the recycle bin: only if a file is too large for it
                    if !forever {
                        flags |= FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING;
                    }
                    for file in files {
                        work.DeleteItem(&item(file)?, None)?;
                    }
                }
                Op::Rename { file, name } => work.RenameItem(&item(file)?, &HSTRING::from(name.as_str()), None)?,
                Op::RenameAll { files, stem } => {
                    for (i, file) in files.iter().enumerate() {
                        let name = numbered(file, stem, i + 1);
                        if file.file_name().is_none_or(|n| n.to_string_lossy() != name) {
                            work.RenameItem(&item(file)?, &HSTRING::from(name), None)?;
                        }
                    }
                }
                Op::NewFile { .. } => unreachable!(),
                Op::NewFolder { inside, name } => {
                    let name = HSTRING::from(name.as_str());
                    work.NewItem(&item(inside)?, FILE_ATTRIBUTE_DIRECTORY.0, &name, None, None)?;
                }
            }
            work.SetOperationFlags(flags)?;
            work.PerformOperations()
        })()
    };
    // Windows showed its own message for anything that went wrong while working
    const CANCELLED: windows::core::HRESULT = windows::core::HRESULT(0x80270000u32 as i32);
    if let Err(e) = done
        && e.code() != CANCELLED
    {
        return Err(e.message());
    }
    let moved = |files: &[PathBuf], target: &dyn Fn(&Path) -> Option<PathBuf>| {
        let pairs = files.iter().filter_map(|f| Some((f.clone(), target(f)?)));
        let pairs: Vec<_> = pairs.filter(|(from, to)| !from.exists() && to.exists()).collect();
        (!pairs.is_empty()).then_some(Undo::Moved(pairs))
    };
    Ok(match op {
        Op::Move { files, to } => moved(files, &|f| Some(to.join(f.file_name()?))),
        Op::Rename { file, name } => moved(std::slice::from_ref(file), &|f| Some(f.with_file_name(name))),
        Op::RenameAll { .. } => {
            let pairs: Vec<_> = renamed.into_iter().filter(|(from, to)| !from.exists() && to.exists()).collect();
            (!pairs.is_empty()).then_some(Undo::Moved(pairs))
        }
        Op::Delete { files, forever: false } => {
            let gone: Vec<_> = files.iter().filter(|f| !f.exists()).cloned().collect();
            (!gone.is_empty()).then_some(Undo::Deleted(gone))
        }
        _ => None,
    })
}

/// Takes something back, and returns how to do it again. Nothing is ever put over another file. What can't go back
/// doesn't hold up the others: it is returned with the reason, so that it can be tried again.
pub fn undo(owner: HWND, undo: &Undo, shown: &Arc<Transfer>) -> std::result::Result<Option<Undo>, (String, Undo)> {
    match undo {
        Undo::Moved(pairs) => move_back(pairs, shown),
        Undo::Deleted(files) => restore(owner, files),
        Undo::Restored(files) => {
            let op = Op::Delete { files: files.clone(), forever: false };
            run(owner, &op, Some(shown)).map_err(|why| (why, undo.clone()))
        }
    }
}

/// A folder by its long names: `C:\Users\Someone` for `C:\Users\SOMEON~1`.
fn long_name(folder: &Path) -> PathBuf {
    let mut long = vec![0u16; 32768];
    let length = unsafe { GetLongPathNameW(&HSTRING::from(folder), Some(&mut long)) } as usize;
    // 0: it isn't there anymore
    long.get(..length).filter(|l| !l.is_empty()).map_or_else(|| folder.into(), |l| String::from_utf16_lossy(l).into())
}

/// Files from the recycle bin to where they were. The same path may have been deleted more than once: the last one is
/// meant.
fn restore(owner: HWND, files: &[PathBuf]) -> std::result::Result<Option<Undo>, (String, Undo)> {
    let (mut why, mut left, mut back) = (None, Vec::new(), Vec::new());
    let deleted = crate::bin::list();
    for file in files {
        // the bin notes long names, whatever the folder was opened by
        let long = file.parent().zip(file.file_name()).map_or_else(|| file.clone(), |(p, n)| long_name(p).join(n));
        let was =
            |i: &&crate::listing::Item| i.folder_path.join(&i.name).as_os_str().eq_ignore_ascii_case(long.as_os_str());
        match deleted.iter().filter(was).max_by_key(|i| i.modified) {
            _ if file.exists() => {
                why.get_or_insert(format!("{} exists again, so nothing was put over it.", file.display()));
                left.push(file.clone());
            }
            Some(item) => back.push((file.clone(), item.path())),
            None => drop(why.get_or_insert(format!("{} is no longer in the recycle bin.", file.display()))),
        }
    }
    let places: Vec<PathBuf> = back.iter().map(|b| b.1.clone()).collect();
    if !places.is_empty()
        && let Err(e) = crate::bin::run(owner, &places, crate::bin::Verb::Restore)
    {
        why.get_or_insert(e);
    }
    let (here, not): (Vec<_>, Vec<_>) = back.into_iter().map(|b| b.0).partition(|f| f.exists());
    left.extend(not);
    match why {
        Some(why) => Err((why, Undo::Deleted(left))),
        None => Ok((!here.is_empty()).then_some(Undo::Restored(here))),
    }
}

fn move_back(pairs: &[(PathBuf, PathBuf)], shown: &Arc<Transfer>) -> std::result::Result<Option<Undo>, (String, Undo)> {
    let back = |from: &Path, to: &Path| {
        if from.exists() {
            return Err(format!("{} exists again, so nothing was moved over it.", from.display()));
        }
        if from.components().next() == to.components().next() {
            return rename(to, from);
        }
        // from another drive it is a copy, which can take a while
        let home = from.parent().unwrap_or(from);
        run(HWND::default(), &Op::Move { files: vec![to.into()], to: home.into() }, Some(shown)).map(drop)
    };
    let (mut why, mut left) = (None, Vec::new());
    for (from, to) in pairs {
        if let Err(e) = back(from, to) {
            why.get_or_insert(e);
            left.push((from.clone(), to.clone()));
        }
    }
    let again = || Undo::Moved(pairs.iter().map(|(from, to)| (to.clone(), from.clone())).collect());
    why.map_or_else(|| Ok(Some(again())), |why| Err((why, Undo::Moved(left))))
}

/// Unlike `std::fs::rename` never over a file that is there.
fn rename(from: &Path, to: &Path) -> std::result::Result<(), String> {
    let name = |path: &Path| {
        let text = path.to_string_lossy();
        // so that long ones work
        let drive = text.as_bytes().get(1..3) == Some(b":\\") && !text.contains('/');
        if drive { HSTRING::from(format!(r"\\?\{text}")) } else { HSTRING::from(path) }
    };
    unsafe { MoveFileExW(&name(from), &name(to), MOVE_FILE_FLAGS(0)) }.map_err(|e| e.message())
}

/// Letters Windows does not allow in names, and names it does not allow at all.
pub fn bad_name(name: &str) -> Option<&'static str> {
    let stem = name.split('.').next().unwrap_or_default().to_ascii_uppercase();
    let numbered = |start: &str| stem.strip_prefix(start).is_some_and(|n| n.len() == 1 && "123456789".contains(n));
    if name.trim().is_empty() {
        Some("A name can’t be empty.")
    } else if name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
        Some("A name can’t have any of \\ / : * ? \" < > |")
    } else if ["CON", "PRN", "AUX", "NUL"].contains(&&*stem) || numbered("COM") || numbered("LPT") {
        Some("Windows keeps this name for itself.")
    } else if name.ends_with(['.', ' ']) {
        Some("A name can’t end with a dot or a space.")
    } else {
        None
    }
}

/// A name and its extension: "photo" and ".jpg". A name that only has a dot in front has none.
pub fn halves(name: &str) -> (&str, &str) {
    name.rfind('.').filter(|at| *at > 0).map_or((name, ""), |at| name.split_at(at))
}

/// "New folder", or "New folder (2)" if there is one. `end` is the extension.
pub fn free_name(inside: &Path, stem: &str, end: &str) -> String {
    let name = |n: u32| if n == 1 { format!("{stem}{end}") } else { format!("{stem} ({n}){end}") };
    (1..).map(name).find(|n: &String| !inside.join(n).exists()).unwrap()
}

// ---- opening ----

/// Opens a file as a double click in Explorer does. On its own thread: starting a program can take a while.
pub fn open(path: PathBuf, verb: Option<&'static str>) {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let verb = verb.map(HSTRING::from);
        let verb = verb.as_ref().map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr()));
        let folder = HSTRING::from(path.parent().unwrap_or(&path));
        ShellExecuteW(None, verb, &HSTRING::from(path.as_path()), None, &folder, SW_SHOWNORMAL);
    });
}

pub fn terminal(folder: &Path) {
    let start = |program: &str, arguments: &[&std::ffi::OsStr]| {
        std::process::Command::new(program).args(arguments).current_dir(folder).spawn().is_ok()
    };
    // for the terminal a ";" begins another command
    let escaped = folder.to_string_lossy().replace(';', "\\;");
    let _ = start("wt.exe", &["-d".as_ref(), escaped.as_ref()]) || {
        // a new window: this program has no terminal of its own
        let _ =
            std::process::Command::new("cmd.exe").args(["/c", "start", "powershell.exe"]).current_dir(folder).spawn();
        true
    };
}

pub fn open_with(hwnd: HWND, path: &Path) {
    let file = HSTRING::from(path);
    let info = OPENASINFO { pcszFile: PCWSTR(file.as_ptr()), oaifInFlags: OAIF_EXEC, ..Default::default() };
    let _ = unsafe { SHOpenWithDialog(Some(hwnd), &info) };
}

/// Where a shortcut leads, if that is a folder.
pub fn linked_folder(path: &Path) -> Option<PathBuf> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(path), STGM_READ).ok()?;
        let mut target = [0u16; 1024];
        link.GetPath(&mut target, std::ptr::null_mut(), 0).ok()?;
        let end = target.iter().position(|c| *c == 0)?;
        let target = PathBuf::from(String::from_utf16_lossy(&target[..end]));
        target.is_dir().then_some(target)
    }
}

/// The user's own folders: a name, a symbol, the path.
pub fn known_folders() -> Vec<(&'static str, &'static str, PathBuf)> {
    let folders: [(&str, &str, &GUID); 6] = [
        ("Desktop", "\u{E8FC}", &FOLDERID_Desktop),
        ("Downloads", "\u{E896}", &FOLDERID_Downloads),
        ("Documents", "\u{E8A5}", &FOLDERID_Documents),
        ("Pictures", "\u{E8B9}", &FOLDERID_Pictures),
        ("Music", "\u{E8D6}", &FOLDERID_Music),
        ("Videos", "\u{E8B2}", &FOLDERID_Videos),
    ];
    folders.into_iter().filter_map(|(name, symbol, id)| Some((name, symbol, shell::known_folder(id)?))).collect()
}

// ---- clipboard and dragging ----

fn effect_format() -> u32 {
    unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) }
}

/// Copies or cuts files, for Explorer too.
pub fn to_clipboard(hwnd: HWND, files: &[PathBuf], cut: bool) -> Result<()> {
    let effect = if cut { DROPEFFECT_MOVE } else { DROPEFFECT_COPY | DROPEFFECT_LINK };
    shell::set_clipboard(Some(hwnd), || {
        shell::put(CF_HDROP.0 as u32, &shell::file_list(files))?;
        shell::put(effect_format(), &effect.0.to_le_bytes())
    })
}

/// Paths in archives, for Fast Files itself: it takes them out right where they should go.
fn inside_format() -> u32 {
    unsafe { RegisterClipboardFormatW(w!("Fast Files: in an archive")) }
}

/// The files on the clipboard, and whether they were cut.
pub fn from_clipboard() -> Option<(Vec<PathBuf>, bool)> {
    if let Some(files) = shell::clipboard(inside_format()).map(|d| names(&d)).filter(|f| !f.is_empty()) {
        return Some((files, false));
    }
    let files = names(&shell::clipboard(CF_HDROP.0 as u32)?);
    let cut = shell::clipboard(effect_format()).is_some_and(|e| e.first().is_some_and(|b| b & 2 != 0));
    (!files.is_empty()).then_some((files, cut))
}

/// The paths in a CF_HDROP.
fn names(data: &[u8]) -> Vec<PathBuf> {
    let Some(offset) = data.first_chunk::<4>().map(|b| u32::from_le_bytes(*b) as usize) else { return Vec::new() };
    let wide = data.get(16).is_some_and(|w| *w != 0);
    let Some(text) = data.get(offset..).filter(|_| wide) else { return Vec::new() };
    let units: Vec<u16> = text.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
    units.split(|u| *u == 0).take_while(|n| !n.is_empty()).map(|n| PathBuf::from(String::from_utf16_lossy(n))).collect()
}

/// Item lists as Windows' shell functions want them, freed when dropped.
struct Ids(Vec<*mut ITEMIDLIST>);

impl Ids {
    fn new(files: &[PathBuf]) -> Result<Self> {
        let mut ids = Ids(Vec::new());
        for file in files {
            let mut id = std::ptr::null_mut();
            unsafe { SHParseDisplayName(&HSTRING::from(file.as_path()), None, &mut id, 0, None)? };
            ids.0.push(id);
        }
        Ok(ids)
    }
}

impl Drop for Ids {
    fn drop(&mut self) {
        self.0.iter().for_each(|id| unsafe { CoTaskMemFree(Some(*id as _)) });
    }
}

/// Lets the user drag files out of the window. Returns when they let go.
pub fn drag(hwnd: HWND, files: &[PathBuf]) -> Result<()> {
    let data = to_drag(files)?;
    unsafe { SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK)? };
    Ok(())
}

/// Files as Windows drags them. They can be in different folders: `SHCreateDataObject` would leave out their paths then.
fn to_drag(files: &[PathBuf]) -> Result<IDataObject> {
    let ids = Ids::new(files)?;
    let list: Vec<_> = ids.0.iter().map(|i| i.cast_const()).collect();
    unsafe { SHCreateShellItemArrayFromIDLists(&list)?.BindToHandler(None, &BHID_DataObject) }
}

/// Files in an archive on their way to another program. That one gets copies on the disk, made when it asks for them.
#[implement(IDataObject, Agile = false)]
struct Borrowed {
    files: Vec<PathBuf>,
    /// While they are only held over something, nothing is taken out yet.
    wanted: Arc<AtomicBool>,
    copies: Mutex<Option<Vec<PathBuf>>>,
    tell: Tell,
}

/// Gets how far taking files out is, in percent.
pub type Tell = Arc<dyn Fn(u32) + Send + Sync>;

/// Waits for a thread while the window keeps drawing. Esc stops the work.
fn wait_for<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    use std::os::windows::io::AsRawHandle;
    let thread = std::thread::spawn(work);
    let handle = windows::Win32::Foundation::HANDLE(thread.as_raw_handle());
    unsafe {
        while MsgWaitForMultipleObjects(Some(&[handle]), false, u32::MAX, QS_ALLINPUT).0 == 1 {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let keys = (WM_KEYFIRST..=WM_KEYLAST).contains(&message.message);
                if keys && message.wParam.0 == 0x1b {
                    archive::stop_all();
                }
                // no clicks and no typing in the meantime
                if !keys && !(WM_MOUSEFIRST..=WM_MOUSELAST).contains(&message.message) {
                    DispatchMessageW(&message);
                }
            }
        }
    }
    thread.join().ok()
}

impl Borrowed_Impl {
    fn data(&self, format: u32) -> Result<Vec<u8>> {
        if format == inside_format() {
            return Ok(shell::file_list(&self.files));
        }
        if format == effect_format() {
            return Ok(DROPEFFECT_COPY.0.to_le_bytes().to_vec());
        }
        if format != CF_HDROP.0 as u32 {
            return Err(DV_E_FORMATETC.into());
        }
        if !self.wanted.load(Relaxed) {
            // the names are enough to say whether they would be taken
            let names = self.files.iter().filter_map(|f| f.file_name());
            return Ok(shell::file_list(&names.map(|n| shell::copies_folder().join(n)).collect::<Vec<_>>()));
        }
        let made = self.copies.lock().unwrap().clone();
        let copies = match made {
            Some(copies) => copies,
            None => {
                let (files, tell) = (self.files.clone(), self.tell.clone());
                let job = archive::Job::new(move |percent| tell(percent));
                let copies = wait_for(move || archive::copies(&files, &job).ok()).flatten().ok_or(E_FAIL)?;
                *self.copies.lock().unwrap() = Some(copies.clone());
                copies
            }
        };
        Ok(shell::file_list(&copies))
    }
}

impl IDataObject_Impl for Borrowed_Impl {
    fn GetData(&self, format: *const FORMATETC) -> Result<STGMEDIUM> {
        self.QueryGetData(format).ok()?;
        let data = self.data(unsafe { (*format).cfFormat } as u32)?;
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
            let mut medium = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, ..Default::default() };
            medium.u.hGlobal = memory;
            Ok(medium)
        }
    }
    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn QueryGetData(&self, format: *const FORMATETC) -> HRESULT {
        let known = [CF_HDROP.0 as u32, inside_format(), effect_format()];
        let ours = |f: &FORMATETC| f.tymed & TYMED_HGLOBAL.0 as u32 != 0 && known.contains(&(f.cfFormat as u32));
        if unsafe { format.as_ref() }.is_some_and(ours) { S_OK } else { DV_E_FORMATETC }
    }
    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, out: *mut FORMATETC) -> HRESULT {
        if let Some(out) = unsafe { out.as_mut() } {
            out.ptd = std::ptr::null_mut();
        }
        E_NOTIMPL
    }
    fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn EnumFormatEtc(&self, direction: u32) -> Result<IEnumFORMATETC> {
        if direction != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        let format = |id: u32| FORMATETC {
            cfFormat: id as u16,
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
            ..Default::default()
        };
        unsafe { SHCreateStdEnumFmtEtc(&[inside_format(), CF_HDROP.0 as u32, effect_format()].map(format)) }
    }
    fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<IAdviseSink>) -> Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
    fn DUnadvise(&self, _: u32) -> Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
    fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

/// Copies files in an archive to the clipboard.
pub fn lend_to_clipboard(files: &[PathBuf], tell: Tell) -> Result<()> {
    let wanted = Arc::new(AtomicBool::new(true));
    let data: IDataObject = Borrowed { files: files.to_vec(), wanted, copies: Default::default(), tell }.into();
    unsafe {
        OleSetClipboard(&data)?;
        LENT.set((GetClipboardSequenceNumber(), files.to_vec()));
    }
    Ok(())
}

// what was lent last, and the number the clipboard had then
thread_local!(static LENT: std::cell::Cell<(u32, Vec<PathBuf>)> = const { std::cell::Cell::new((0, Vec::new())) });

/// When this window goes, nobody is there to take files out of an archive. Other windows of Fast Files still can.
pub fn leave_on_clipboard() {
    let (number, files) = LENT.take();
    if !files.is_empty() && unsafe { GetClipboardSequenceNumber() } == number {
        let _ = shell::set_clipboard(None, || shell::put(inside_format(), &shell::file_list(&files)));
    }
}

#[implement(IDropSource, Agile = false)]
struct Dragging(Arc<AtomicBool>);

impl IDropSource_Impl for Dragging_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            return DRAGDROP_S_CANCEL;
        }
        if keys.contains(MK_LBUTTON) {
            return S_OK;
        }
        self.0.store(true, Relaxed); // let go: now they are needed
        DRAGDROP_S_DROP
    }
    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Drags files out of an archive.
pub fn drag_lent(files: &[PathBuf], tell: Tell) {
    let wanted = Arc::new(AtomicBool::new(false));
    let source: IDropSource = Dragging(wanted.clone()).into();
    let data: IDataObject = Borrowed { files: files.to_vec(), wanted, copies: Default::default(), tell }.into();
    let mut effect = DROPEFFECT_NONE;
    let _ = unsafe { DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect) };
}

/// Into which folder files would go at a point of the screen, if that folder may have them.
type Over = dyn Fn(i32, i32, &dyn Fn(&Path) -> bool) -> Option<PathBuf> + Send + Sync;

/// Files dragged over the window. `dropped` gets the files, the folder, and whether to copy.
#[implement(IDropTarget, Agile = false)]
pub struct DropTarget {
    over: Box<Over>,
    dropped: Box<dyn Fn(Vec<PathBuf>, PathBuf, bool) + Send + Sync>,
    files: std::sync::Mutex<Vec<PathBuf>>,
}

/// Where dragged files would go, for the window to ask while they are over it.
pub fn accept_drops(
    hwnd: HWND,
    over: impl Fn(i32, i32, &dyn Fn(&Path) -> bool) -> Option<PathBuf> + Send + Sync + 'static,
    dropped: impl Fn(Vec<PathBuf>, PathBuf, bool) + Send + Sync + 'static,
) {
    let target: IDropTarget =
        DropTarget { over: Box::new(over), dropped: Box::new(dropped), files: Default::default() }.into();
    let _ = unsafe { RegisterDragDrop(hwnd, &target) };
}

fn dragged(data: Option<&IDataObject>) -> Vec<PathBuf> {
    let Some(data) = data else { return Vec::new() };
    let inside = dragged_as(data, inside_format() as u16);
    if inside.is_empty() { dragged_as(data, CF_HDROP.0) } else { inside }
}

fn dragged_as(data: &IDataObject, format: u16) -> Vec<PathBuf> {
    let format = FORMATETC {
        cfFormat: format,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    };
    unsafe {
        let Ok(mut medium) = data.GetData(&format) else { return Vec::new() };
        let drop = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        let name = |i| {
            let mut text = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
            let length = DragQueryFileW(drop, i, Some(&mut text)) as usize;
            PathBuf::from(String::from_utf16_lossy(&text[..length]))
        };
        let files = (0..count).map(name).collect();
        ReleaseStgMedium(&mut medium);
        files
    }
}

/// As in Explorer: on the same drive files are moved, to another one copied; Ctrl copies, Shift moves.
fn copies(files: &[PathBuf], to: &Path, keys: MODIFIERKEYS_FLAGS) -> bool {
    // nothing leaves an archive, or the disk for an archive, by being dragged
    if archive::is_inside(to) || files.first().is_some_and(|f| archive::is_inside(f)) {
        return true;
    }
    if keys.contains(MK_CONTROL) || keys.contains(MK_SHIFT) {
        return keys.contains(MK_CONTROL);
    }
    files.first().is_none_or(|f| f.components().next() != to.components().next())
}

/// Files can't go into themselves, and moving them where they are does nothing.
fn sensible(files: &[PathBuf], to: &Path, copy: bool) -> bool {
    !files.is_empty() && files.iter().all(|f| !to.starts_with(f) && (copy || f.parent() != Some(to)))
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        at: &windows::Win32::Foundation::POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        *self.files.lock().unwrap() = dragged(data.as_ref());
        self.DragOver(keys, at, effect)
    }

    fn DragOver(
        &self,
        keys: MODIFIERKEYS_FLAGS,
        at: &windows::Win32::Foundation::POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let files = self.files.lock().unwrap();
        let to = (self.over)(at.x, at.y, &|to| sensible(&files, to, copies(&files, to, keys)));
        let wanted = to.map(|to| if copies(&files, &to, keys) { DROPEFFECT_COPY } else { DROPEFFECT_MOVE });
        unsafe { *effect &= wanted.unwrap_or(DROPEFFECT_NONE) };
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.files.lock().unwrap().clear();
        (self.over)(i32::MIN, i32::MIN, &|_| false);
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        at: &windows::Win32::Foundation::POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let files = dragged(data.as_ref());
        let to = (self.over)(at.x, at.y, &|to| sensible(&files, to, copies(&files, to, keys)));
        (self.over)(i32::MIN, i32::MIN, &|_| false);
        // we move the files ourselves: the program they come from must not delete them
        unsafe { *effect = DROPEFFECT_NONE };
        if let Some(to) = to {
            let copy = copies(&files, &to, keys);
            (self.dropped)(files, to, copy);
        }
        Ok(())
    }
}

// ---- Explorer's menu ----

/// Shows the right-click menu Explorer has for these files, with everything other programs added to it.
pub fn full_menu(hwnd: HWND, files: &[PathBuf]) -> Result<()> {
    let ids = Ids::new(files)?;
    let Some(first) = ids.0.first() else { return Ok(()) };
    unsafe {
        let mut last = std::ptr::null_mut();
        let folder: IShellFolder = SHBindToParent(*first, Some(&mut last))?;
        let children: Vec<_> = ids.0.iter().map(|id| ILFindLastID(*id).cast_const()).collect();
        let offered: IContextMenu = folder.GetUIObjectOf(hwnd, &children, None)?;
        let mut at = Default::default();
        GetCursorPos(&mut at)?;
        let menu = CreatePopupMenu()?;
        if let Err(e) = offered.QueryContextMenu(menu, 0, 1, 0x7fff, CMF_NORMAL | CMF_EXTENDEDVERBS).ok() {
            let _ = DestroyMenu(menu);
            return Err(e);
        }
        let (newer, new): (Option<IContextMenu3>, Option<IContextMenu2>) = (offered.cast().ok(), offered.cast().ok());
        let hook = move |message: u32, wparam: WPARAM, lparam: LPARAM| {
            if message == WM_ENTERIDLE {
                return None; // not for other programs
            }
            let mut result = Default::default();
            if let Some(menu) = &newer {
                menu.HandleMenuMsg2(message, wparam, lparam, Some(&mut result)).ok()?;
            } else {
                new.as_ref()?.HandleMenuMsg(message, wparam, lparam).ok()?;
            }
            Some(result)
        };
        let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON;
        let show = || TrackPopupMenu(menu, flags, at.x, at.y, None, hwnd, None).0;
        let chosen = fast_common::menu::with_hook(Box::new(hook), show);
        if chosen > 0 {
            let command = CMINVOKECOMMANDINFO {
                cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
                hwnd,
                lpVerb: PCSTR((chosen - 1) as usize as *const u8), // a number instead of a name
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            let done = offered.InvokeCommand(&command);
            let _ = DestroyMenu(menu);
            return done;
        }
        DestroyMenu(menu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;

    #[test]
    fn lending_from_an_archive() {
        let top = std::env::temp_dir().join(format!("fast-files-lend-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top); // of a run that was cut off
        std::fs::create_dir_all(top.join("a")).unwrap();
        std::fs::write(top.join("a/x.txt"), "hello").unwrap();
        let job = archive::Job::new(|_| ());
        let name = crate::pack::pack(&[top.join("a")], &top, crate::pack::Format::TarGz, &job).unwrap();
        let file = top.join(name).join("a").join("x.txt");
        let wanted = Arc::new(AtomicBool::new(false));
        let lent = Borrowed {
            files: vec![file.clone()],
            wanted: wanted.clone(),
            copies: Default::default(),
            tell: Arc::new(|_| ()),
        };
        let data: IDataObject = lent.into();
        // Fast Files itself gets the place in the archive
        assert_eq!(dragged_as(&data, inside_format() as u16), std::slice::from_ref(&file));
        // others get a copy, and only once it was let go
        assert!(!dragged_as(&data, CF_HDROP.0)[0].exists());
        wanted.store(true, Relaxed);
        let copy = dragged_as(&data, CF_HDROP.0).remove(0);
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "hello");
        assert_eq!((copy.file_name(), dragged_as(&data, CF_HDROP.0).remove(0)), (file.file_name(), copy.clone()));
        #[allow(clippy::permissions_set_readonly_false)] // Windows knows no other way
        let unlock = |file: &Path| {
            let mut allowed = std::fs::metadata(file).unwrap().permissions();
            allowed.set_readonly(false);
            std::fs::set_permissions(file, allowed).unwrap();
        };
        unlock(&copy);
        std::fs::remove_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::remove_dir_all(&top).unwrap();
    }

    /// What is dragged out of the window must be understood when it is dropped on it.
    #[test]
    fn dragging_into_a_folder() {
        let _ = unsafe { OleInitialize(None) };
        let top = std::env::temp_dir().join(format!("fast-files-drag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top); // of a run that was cut off
        std::fs::create_dir_all(top.join("one")).unwrap();
        std::fs::create_dir_all(top.join("two")).unwrap();
        std::fs::write(top.join("a.txt"), "hello").unwrap();
        std::fs::write(top.join("one/b.txt"), "hello").unwrap();
        // a file, a folder, both, and files of different folders as in a search
        for names in [&["a.txt"][..], &["one"], &["a.txt", "one"], &["a.txt", "one/b.txt"]] {
            let files: Vec<PathBuf> = names.iter().map(|n| top.join(n).components().collect()).collect();
            let data = to_drag(&files).unwrap();
            let got = dragged(Some(&data));
            // Windows writes short names such as RUNNER~1 out
            let real = |files: &[PathBuf]| files.iter().map(|f| f.canonicalize().unwrap()).collect::<Vec<_>>();
            assert_eq!(real(&got), real(&files));
            assert!(sensible(&got, &top.join("two"), copies(&got, &top.join("two"), MODIFIERKEYS_FLAGS(0))));
        }
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn dropped_names() {
        let files = [PathBuf::from("C:\\ä b.txt"), PathBuf::from("D:\\c")];
        assert_eq!(names(&shell::file_list(&files)), files);
        assert!(names(&[1, 2]).is_empty() && names(&[255; 40]).is_empty());
    }

    #[test]
    fn dropping() {
        let files = [PathBuf::from("C:\\a\\b")];
        let none = MODIFIERKEYS_FLAGS(0);
        assert!(!copies(&files, Path::new("C:\\x"), none) && copies(&files, Path::new("D:\\x"), none));
        assert!(copies(&files, Path::new("C:\\x"), MK_CONTROL) && !copies(&files, Path::new("D:\\x"), MK_SHIFT));
        assert!(!sensible(&files, Path::new("C:\\a\\b\\c"), true) && !sensible(&files, Path::new("C:\\a"), false));
        assert!(sensible(&files, Path::new("C:\\a"), true) && sensible(&files, Path::new("C:\\a\\bc"), false));
    }

    #[test]
    fn allowed_names() {
        assert!(["a.txt", ".gitignore", "COM10", "nul-x"].iter().all(|n| bad_name(n).is_none()));
        assert!(["", " ", "a/b", "a:b", "nul", "Com1.txt", "x."].iter().all(|n| bad_name(n).is_some()));
    }

    /// The real thing, with files of its own: new folder, rename, copy, move, undo.
    #[test]
    fn working_with_files() {
        let top = std::env::temp_dir().join(format!("fast-files-ops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top); // of a run that was cut off
        std::fs::create_dir_all(&top).unwrap();
        std::fs::write(top.join("a.txt"), "hello").unwrap();
        let go = |op| {
            let shown = Transfer::of(&op, || ());
            run(HWND::default(), &op, shown.as_ref()).unwrap()
        };
        let undo = |u: &Undo| undo(HWND::default(), u, &Transfer::back("", &[], || ()));
        assert_eq!(free_name(&top, "New folder", ""), "New folder");
        go(Op::NewFolder { inside: top.clone(), name: "New folder".into() });
        assert_eq!(free_name(&top, "New folder", ""), "New folder (2)");
        let folder = top.join("New folder");
        go(Op::Copy { files: vec![top.join("a.txt")], to: folder.clone() });
        assert_eq!(std::fs::read_to_string(folder.join("a.txt")).unwrap(), "hello");
        let renamed = go(Op::Rename { file: top.join("a.txt"), name: "b.txt".into() }).unwrap();
        assert!(top.join("b.txt").exists());
        let moved = go(Op::Move { files: vec![top.join("b.txt")], to: folder.clone() }).unwrap();
        assert!(folder.join("b.txt").exists());
        undo(&moved).unwrap();
        undo(&renamed).unwrap();
        assert!(top.join("a.txt").exists() && undo(&renamed).is_err());
        std::fs::write(folder.join("c.md"), "c").unwrap();
        let both = go(Op::RenameAll { files: vec![folder.join("a.txt"), folder.join("c.md")], stem: "Trip".into() });
        assert!(folder.join("Trip (1).txt").exists() && folder.join("Trip (2).md").exists());
        undo(&both.unwrap()).unwrap();
        assert!(folder.join("a.txt").exists() && folder.join("c.md").exists());
        // one that can't go back holds up only itself, and nothing is overwritten
        std::fs::write(folder.join("d.md"), "d").unwrap();
        let both = Op::Move { files: vec![folder.join("c.md"), folder.join("d.md")], to: top.clone() };
        let both = go(both).unwrap();
        std::fs::write(folder.join("c.md"), "new").unwrap();
        let left = undo(&both).unwrap_err().1;
        assert_eq!(left, Undo::Moved(vec![(folder.join("c.md"), top.join("c.md"))]));
        assert_eq!(std::fs::read_to_string(folder.join("c.md")).unwrap(), "new");
        assert!(folder.join("d.md").exists() && rename(&top.join("c.md"), &folder.join("c.md")).is_err());
        std::fs::remove_file(folder.join("c.md")).unwrap();
        // back, and once more there and back
        let again = undo(&left).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(folder.join("c.md")).unwrap(), "c");
        let back = undo(&again).unwrap().unwrap();
        assert!(top.join("c.md").exists() && back == left);
        undo(&back).unwrap();
        // out of the recycle bin, but not over what is there by now
        let gone = go(Op::Delete { files: vec![folder.join("c.md")], forever: false }).unwrap();
        assert_eq!(gone, Undo::Deleted(vec![folder.join("c.md")]));
        std::fs::write(folder.join("c.md"), "new").unwrap();
        assert_eq!(undo(&gone).unwrap_err().1, gone);
        std::fs::remove_file(folder.join("c.md")).unwrap();
        assert_eq!(undo(&gone).unwrap(), Some(Undo::Restored(vec![folder.join("c.md")])));
        assert_eq!(std::fs::read_to_string(folder.join("c.md")).unwrap(), "c");
        // the same in a folder that was opened by its short name, if this drive has those
        let mut short = vec![0u16; 1024];
        let length = unsafe { GetShortPathNameW(&HSTRING::from(folder.as_path()), Some(&mut short)) } as usize;
        let short = PathBuf::from(String::from_utf16_lossy(&short[..length]));
        assert!(long_name(&short).ends_with("New folder"));
        let gone = go(Op::Delete { files: vec![short.join("c.md")], forever: false }).unwrap();
        undo(&gone).unwrap();
        assert!(folder.join("c.md").exists());
        go(Op::NewFile { inside: top.clone(), name: "n.txt".into() });
        assert!(run(HWND::default(), &Op::NewFile { inside: top.clone(), name: "n.txt".into() }, None).is_err());
        go(Op::Delete { files: vec![], forever: false });
        std::fs::remove_dir_all(&top).unwrap();
    }
}
