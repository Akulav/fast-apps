//! Erasing files and folders: every byte is overwritten where it lies, the file is made empty, gets another name, and is
//! deleted. What can't be done that way is refused or reported, never called done.

use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Result};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::FSCTL_GET_EXTERNAL_BACKING;
use windows::Win32::UI::Shell::*;
use windows::core::{GUID, HSTRING};

use crate::disk;
use crate::write::{Passes, Progress, Random, SECTOR, check, open, overwrite, seed};

/// A file from this size on is written past Windows' memory.
const DIRECT: u64 = 64 << 10;

/// Everything under the chosen files and folders. Only what is in here is erased.
#[derive(Debug, Default)]
pub struct Found {
    pub files: Vec<(PathBuf, u64)>,
    /// The innermost first, so that each is empty when its turn comes.
    pub folders: Vec<PathBuf>,
    /// Links to other places. They are deleted, what they point to is not touched.
    pub links: Vec<PathBuf>,
    pub bytes: u64,
    pub failures: Vec<Failure>,
}

#[derive(Clone, Debug)]
pub struct Failure {
    pub path: PathBuf,
    pub why: String,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    /// Files that Windows had compressed: it writes those to a new place, and the old one is only free.
    pub compressed: u64,
    pub failures: Vec<Failure>,
    pub stopped: bool,
}

/// Without the "\\?\" that makes long and odd names work.
pub fn plain(path: &Path) -> String {
    let path = path.to_string_lossy();
    path.strip_prefix(r"\\?\").unwrap_or(&path).to_string()
}

fn why(error: &Error) -> String {
    match error.raw_os_error() {
        Some(32 | 33) => "It is open in another program.".into(),
        Some(5) => "Windows does not allow it.".into(),
        Some(145) => "Something new is in it.".into(),
        _ => error.to_string(),
    }
}

impl Found {
    fn fail(&mut self, path: &Path, error: &Error) {
        self.failures.push(Failure { path: path.into(), why: why(error) });
    }

    fn look(&mut self, path: PathBuf, progress: &Progress) {
        if progress.stopped() {
            return;
        }
        let about = match std::fs::symlink_metadata(&path) {
            Ok(about) => about,
            Err(e) => return self.fail(&path, &e),
        };
        if about.is_symlink() {
            self.links.push(path); // junctions and places where a drive hangs in a folder, too
        } else if about.is_dir() {
            match std::fs::read_dir(&path) {
                Ok(entries) => entries.for_each(|entry| match entry {
                    Ok(entry) => self.look(entry.path(), progress),
                    Err(e) => self.fail(&path, &e),
                }),
                Err(e) => self.fail(&path, &e),
            }
            self.folders.push(path);
        } else {
            self.bytes += about.len();
            self.files.push((path, about.len()));
        }
    }
}

/// The full name, as Windows' own functions want it for long and odd names.
fn full(path: &Path) -> Result<PathBuf> {
    // a link itself, not where it leads
    if std::fs::symlink_metadata(path)?.is_symlink()
        && let (Some(folder), Some(name)) = (path.parent(), path.file_name())
    {
        return Ok(std::fs::canonicalize(folder)?.join(name));
    }
    std::fs::canonicalize(path)
}

/// The full name of something that may be erased.
pub fn allowed(guard: &Guard, path: &Path) -> std::result::Result<PathBuf, Failure> {
    let refuse = |why: String| Failure { path: path.into(), why };
    let full = full(path).map_err(|e| refuse(why(&e)))?;
    guard.objection(&full).map_or(Ok(full), |why| Err(refuse(why.into())))
}

/// Finds everything in one place, which has to be `allowed`.
pub fn find_in(path: PathBuf, progress: &Progress) -> Found {
    let mut found = Found::default();
    found.look(path, progress);
    found
}

/// Finds everything in these files and folders. Those that must stay are failures.
pub fn find(paths: &[PathBuf], progress: &Progress) -> Found {
    let mut found = Found::default();
    let guard = Guard::new();
    for path in paths {
        match allowed(&guard, path) {
            Ok(path) => found.look(path, progress),
            Err(refused) => found.failures.push(refused),
        }
    }
    found
}

// ---- what must stay ----

/// The folders Windows and the user's account need.
pub struct Guard {
    windows: String,
    own: String,
    folders: Vec<String>,
}

const NEEDED: [GUID; 21] = [
    FOLDERID_Windows,
    FOLDERID_ProgramFiles,
    FOLDERID_ProgramFilesX86,
    FOLDERID_ProgramData,
    FOLDERID_UserProfiles,
    FOLDERID_Profile,
    FOLDERID_Public,
    FOLDERID_LocalAppData,
    FOLDERID_LocalAppDataLow,
    FOLDERID_RoamingAppData,
    FOLDERID_StartMenu,
    FOLDERID_CommonStartMenu,
    FOLDERID_UserProgramFiles,
    FOLDERID_Desktop,
    FOLDERID_Documents,
    FOLDERID_Downloads,
    FOLDERID_Pictures,
    FOLDERID_Music,
    FOLDERID_Videos,
    FOLDERID_SavedGames,
    FOLDERID_SkyDrive,
];

fn known(which: &GUID) -> Option<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(which, KF_FLAG_DONT_VERIFY, None).ok()?;
        let text = path.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(path.0 as _));
        text
    }
}

/// For comparing: where it really is, in small letters, without a "\" at the end.
fn key(path: &Path) -> String {
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.into());
    plain(&real).to_lowercase().trim_end_matches('\\').to_string()
}

/// Is `path` this folder, or somewhere in it?
fn within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

impl Guard {
    pub fn new() -> Self {
        let own = std::env::current_exe().ok().and_then(|e| e.parent().map(key)).unwrap_or_default();
        let windows = known(&FOLDERID_Windows).map(|w| key(&w)).unwrap_or_default();
        let folders = NEEDED.iter().filter_map(known).map(|f| key(&f)).filter(|f| !f.is_empty());
        Guard { windows, own, folders: folders.collect() }
    }

    /// Why this must not be erased, if so.
    pub fn objection(&self, path: &Path) -> Option<&'static str> {
        let path = key(path);
        let place = Path::new(&path);
        // "c:" and "d:\folder", nothing else: no networks, no phones
        let mut parts = place.components();
        let Some(Component::Prefix(drive)) = parts.next() else { return Some("This is not on a drive of this PC.") };
        let drive = drive.as_os_str().to_string_lossy().to_string();
        if drive.len() != 2 || disk::remote(&drive) {
            return Some("It is on a network. Only the PC it is on can really overwrite it.");
        }
        if path.len() <= 3 {
            return Some("This is a whole drive. Choose what is on it, or overwrite its free space.");
        }
        if within(&path, &self.windows) {
            return Some("Windows needs it to run.");
        }
        if self.folders.iter().any(|f| within(f, &path)) {
            return Some("Windows or your programs need this folder. Choose what is in it instead.");
        }
        if !self.own.is_empty() && (within(&self.own, &path) || within(&path, &self.own)) {
            return Some("Fast Apps runs from here.");
        }
        // what Windows keeps on every drive: the recycle bin, restore points, how it starts
        let system =
            |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_SYSTEM.0 != 0);
        let top: PathBuf = place.components().take(3).collect();
        system(&top).then_some("Windows keeps its own things here.")
    }
}

// ---- erasing ----

/// What a file has, seen through a handle.
struct About {
    names: u32,
    attributes: u32,
    /// Windows moves what is in it to a new place once it is written to.
    compressed: bool,
}

fn about(path: &Path) -> Result<About> {
    // no rights to the data: this also works while it is open elsewhere
    let file = OpenOptions::new().access_mode(0).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }?;
    let marked = info.dwFileAttributes & (FILE_ATTRIBUTE_COMPRESSED.0 | FILE_ATTRIBUTE_SPARSE_FILE.0) != 0;
    // the newer kind for programs ("compact /exe") has no attribute
    let (mut out, mut size) = ([0u8; 256], 0);
    let handle = HANDLE(file.as_raw_handle());
    let into = Some(out.as_mut_ptr().cast());
    let backed =
        unsafe { DeviceIoControl(handle, FSCTL_GET_EXTERNAL_BACKING, None, 0, into, 256, Some(&mut size), None) };
    Ok(About { names: info.nNumberOfLinks, attributes: info.dwFileAttributes, compressed: marked || backed.is_ok() })
}

/// The names of the data that hides next to a file's own, such as where a download came from.
fn streams(path: &Path) -> Vec<(PathBuf, u64)> {
    let mut found = Vec::new();
    let mut data = WIN32_FIND_STREAM_DATA::default();
    unsafe {
        let name = HSTRING::from(path);
        let Ok(find) = FindFirstStreamW(&name, FindStreamInfoStandard, (&raw mut data).cast(), None) else {
            return found; // the drive doesn't have them
        };
        loop {
            let end = data.cStreamName.iter().position(|c| *c == 0).unwrap_or(data.cStreamName.len());
            let name = String::from_utf16_lossy(&data.cStreamName[..end]);
            if name != "::$DATA" {
                let mut whole = path.as_os_str().to_owned();
                whole.push(name);
                found.push((whole.into(), data.StreamSize as u64));
            }
            if FindNextStreamW(find, (&raw mut data).cast()).is_err() {
                break;
            }
        }
        let _ = FindClose(find);
    }
    found
}

/// How much is overwritten: up to the end of the last block, where older data can still be. Files below one block stay as
/// they are: they can be inside the drive's list of files, and would move out of it if they grew.
fn span(size: u64) -> u64 {
    if size < SECTOR as u64 { size } else { size.next_multiple_of(SECTOR as u64) }
}

/// All passes over one file or stream, and then it is empty.
fn overwrite_all(path: &Path, passes: Passes, verify: bool, progress: &Progress) -> Result<u64> {
    let size = std::fs::metadata(path)?.len();
    let span = span(size);
    let direct = |direct: bool| -> Result<File> {
        match open(path, false, direct) {
            // not every kind of drive can do it
            Err(e) if direct && e.raw_os_error() == Some(87) => open(path, false, false),
            result => result,
        }
    };
    let mut file = direct(span >= DIRECT)?;
    let mut last = 0;
    for pattern in passes.patterns() {
        last = seed();
        overwrite(&mut file, span, *pattern, last, progress)?;
    }
    if verify && span > 0 {
        drop(file);
        file = direct(true)?;
        check(&mut file, span, *passes.patterns().last().unwrap(), last, progress)?;
    }
    file.set_len(0)?;
    file.sync_all()?;
    Ok(size)
}

/// Another name of the same length, so that the old one isn't left in the folder. Returns the new path.
fn rename(path: &Path) -> PathBuf {
    let mut random = Random::new(seed());
    let length = path.file_name().map_or(8, |n| n.len()).clamp(4, 200);
    let mut now = path.to_path_buf();
    for _ in 0..3 {
        let next = now.with_file_name(random.name(length));
        // `rename` would take the place of a file with that name
        if std::fs::symlink_metadata(&next).is_err() && std::fs::rename(&now, &next).is_ok() {
            now = next;
        }
    }
    now
}

fn writable(path: &Path, attributes: u32) -> Result<()> {
    if attributes & FILE_ATTRIBUTE_READONLY.0 != 0 {
        let rest = FILE_FLAGS_AND_ATTRIBUTES(attributes & !FILE_ATTRIBUTE_READONLY.0);
        unsafe { SetFileAttributesW(&HSTRING::from(path), rest) }?;
    }
    Ok(())
}

/// Deletes what has another name now; if that fails, it gets its name back.
fn delete(path: &Path, remove: impl Fn(&Path) -> Result<()>) -> Result<()> {
    let now = rename(path);
    remove(&now).inspect_err(|_| {
        if now != path {
            let _ = std::fs::rename(&now, path);
        }
    })
}

/// Returns if the file was compressed.
fn erase_file(path: &Path, passes: Passes, verify: bool, progress: &Progress) -> Result<bool> {
    let about = about(path)?;
    if about.attributes & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DIRECTORY.0) != 0
        && std::fs::symlink_metadata(path)?.is_symlink()
    {
        return Err(Error::other("It is a link now."));
    }
    if about.attributes & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0 | FILE_ATTRIBUTE_OFFLINE.0) != 0 {
        return Err(Error::other("It is only in the cloud, not on this PC. Delete it there."));
    }
    if about.names > 1 {
        let words = "The same file also has another name in another place, and would be erased there, too.";
        return Err(Error::other(words));
    }
    writable(path, about.attributes)?;
    for (stream, size) in streams(path) {
        progress.all.fetch_add(span(size) * (passes.count() + verify as u64), Relaxed);
        overwrite_all(&stream, passes, verify, progress)?;
    }
    overwrite_all(path, passes, verify, progress)?;
    delete(path, |p| std::fs::remove_file(p))?;
    Ok(about.compressed)
}

/// Erases exactly what was found.
pub fn erase(found: Found, passes: Passes, verify: bool, progress: &Progress) -> Outcome {
    let each: u64 = found.files.iter().map(|f| span(f.1)).sum();
    progress.all.store(each * (passes.count() + verify as u64), Relaxed);
    // a disk that turns would only jump between the files
    let turns = found.files.first().is_none_or(|f| disk::turns(&f.0));
    let threads = if turns { 1 } else { 4.min(found.files.len()) };
    let (next, files, bytes, compressed) =
        (AtomicUsize::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    let failures = Mutex::new(found.failures);
    let fail = |path: &Path, e: Error| failures.lock().unwrap().push(Failure { path: path.into(), why: why(&e) });
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while !progress.stopped() {
                    let Some((path, size)) = found.files.get(next.fetch_add(1, Relaxed)) else { break };
                    progress.say("Overwriting", plain(path));
                    match erase_file(path, passes, verify, progress) {
                        Ok(was_compressed) => {
                            files.fetch_add(1, Relaxed);
                            bytes.fetch_add(*size, Relaxed);
                            compressed.fetch_add(was_compressed as u64, Relaxed);
                        }
                        Err(e) if e.kind() == ErrorKind::Interrupted && progress.stopped() => break,
                        Err(e) => fail(path, e),
                    }
                }
            });
        }
    });
    let mut folders = 0;
    if !progress.stopped() {
        progress.say("Removing the folders", "");
        for link in &found.links {
            // a link to a folder is a folder itself
            if let Err(e) = std::fs::remove_file(link).or_else(|_| std::fs::remove_dir(link)) {
                fail(link, e);
            }
        }
        for folder in &found.folders {
            let done = std::fs::symlink_metadata(folder)
                .and_then(|m| writable(folder, m.file_attributes()))
                .and_then(|()| delete(folder, |p| std::fs::remove_dir(p)));
            match done {
                Ok(()) => folders += 1,
                Err(e) => fail(folder, e),
            }
        }
    }
    Outcome {
        files: files.into_inner(),
        folders,
        bytes: bytes.into_inner(),
        compressed: compressed.into_inner(),
        failures: failures.into_inner().unwrap(),
        stopped: progress.stopped(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch;

    fn run(paths: &[PathBuf], passes: Passes) -> Outcome {
        let progress = Progress::default();
        let outcome = erase(find(paths, &progress), passes, true, &progress);
        if outcome.failures.is_empty() {
            assert_eq!(progress.done.load(Relaxed), progress.all.load(Relaxed));
        }
        outcome
    }

    #[test]
    fn a_folder() {
        let folder = scratch("folder");
        let (secret, keep) = (folder.join("secret"), folder.join("keep"));
        std::fs::create_dir_all(secret.join("a\\b")).unwrap();
        std::fs::create_dir(&keep).unwrap();
        std::fs::write(keep.join("k.txt"), "keep me").unwrap();
        std::fs::write(secret.join("a\\b\\large"), vec![7; 9 << 20 | 4097]).unwrap();
        std::fs::write(secret.join("a\\small"), "hello").unwrap();
        std::fs::write(secret.join("a\\small:hidden"), "where it came from").unwrap();
        std::fs::write(secret.join("empty"), "").unwrap();
        let locked = secret.join("read only");
        std::fs::write(&locked, "x").unwrap();
        read_only(&locked);
        // a junction, which needs no rights
        let mut link = std::process::Command::new("cmd");
        link.args(["/c", "mklink", "/J"]).arg(secret.join("link")).arg(&keep);
        let made = link.output().is_ok_and(|o| o.status.success());
        let found = find(std::slice::from_ref(&secret), &Progress::default());
        assert_eq!((found.files.len(), found.links.len(), found.folders.len()), (4, made as usize, 3));

        let outcome = run(std::slice::from_ref(&secret), Passes::Three);
        assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
        assert_eq!((outcome.files, outcome.folders), (4, 3));
        assert!(!secret.exists());
        assert_eq!(std::fs::read(keep.join("k.txt")).unwrap(), b"keep me");
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn read_only(path: &Path) {
        let mut rights = std::fs::metadata(path).unwrap().permissions();
        rights.set_readonly(true);
        std::fs::set_permissions(path, rights).unwrap();
    }

    #[test]
    fn overwritten_where_it_lies() {
        let folder = scratch("inplace");
        let path = folder.join("x");
        std::fs::write(&path, vec![0xab; 70_000]).unwrap();
        let progress = Progress::default();
        let mut file = open(&path, false, true).unwrap();
        overwrite(&mut file, span(70_000), crate::write::Pattern::Byte(0), 0, &progress).unwrap();
        drop(file);
        let now = std::fs::read(&path).unwrap();
        assert!(now.len() == 73_728 && now.iter().all(|b| *b == 0), "the end of the last block, too");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn compressed_is_said() {
        let folder = scratch("compressed");
        for (kind, name) in [("/exe:xpress4k", "new"), ("", "old")] {
            let path = folder.join(name);
            std::fs::write(&path, vec![b'a'; 1 << 20]).unwrap();
            assert!(!about(&path).unwrap().compressed);
            let mut compact = std::process::Command::new("compact");
            compact.arg("/c").args((!kind.is_empty()).then_some(kind)).arg(&path);
            if !compact.output().is_ok_and(|o| o.status.success()) {
                continue; // not on every drive
            }
            assert!(about(&path).unwrap().compressed, "{name}");
            let outcome = run(std::slice::from_ref(&path), Passes::Once);
            assert_eq!((outcome.files, outcome.compressed), (1, 1), "{:?}", outcome.failures);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn refused_and_whole() {
        let folder = scratch("refused");
        let (one, two, open) = (folder.join("one"), folder.join("two"), folder.join("open"));
        std::fs::write(&one, "the same file").unwrap();
        std::fs::hard_link(&one, &two).unwrap();
        std::fs::write(&open, "in use").unwrap();
        let held = File::open(&open).unwrap();
        let outcome = run(&[one.clone(), open.clone()], Passes::Once);
        assert_eq!((outcome.files, outcome.failures.len()), (0, 2), "{:?}", outcome.failures);
        drop(held);
        assert_eq!(std::fs::read(&two).unwrap(), b"the same file");
        assert_eq!(std::fs::read(&one).unwrap(), b"the same file");
        assert_eq!(std::fs::read(&open).unwrap(), b"in use");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn only_what_was_found() {
        let folder = scratch("found");
        let chosen = folder.join("chosen");
        std::fs::create_dir(&chosen).unwrap();
        std::fs::write(chosen.join("old"), "old").unwrap();
        let progress = Progress::default();
        let found = find(std::slice::from_ref(&chosen), &progress);
        std::fs::write(chosen.join("new"), "new").unwrap();
        let outcome = erase(found, Passes::Once, false, &progress);
        assert_eq!((outcome.files, outcome.failures.len()), (1, 1));
        assert_eq!(std::fs::read(chosen.join("new")).unwrap(), b"new", "the folder has its name back");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn stopped() {
        let folder = scratch("stopped");
        std::fs::write(folder.join("x"), "still here").unwrap();
        let progress = Progress::default();
        let found = find(&[folder.join("x")], &progress);
        progress.stop();
        assert!(erase(found, Passes::Once, false, &progress).stopped);
        assert_eq!(std::fs::read(folder.join("x")).unwrap(), b"still here");
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// Only asks, never erases.
    #[test]
    fn what_must_stay() {
        let guard = Guard::new();
        let windows = known(&FOLDERID_Windows).unwrap();
        let mut must: Vec<PathBuf> = NEEDED.iter().filter_map(known).filter(|p| p.exists()).collect();
        must.extend([windows.join("System32\\drivers\\etc\\hosts"), windows.parent().unwrap().into()]);
        must.extend([std::env::current_exe().unwrap(), r"\\server\share\file".into(), "nothing".into()]);
        must.extend(known(&FOLDERID_Profile).map(|p| p.join("AppData")));
        for path in must {
            assert!(guard.objection(&path).is_some(), "{}", path.display());
        }
        let folder = scratch("may");
        assert_eq!(guard.objection(&folder), None);
        assert_eq!(guard.objection(&known(&FOLDERID_Documents).unwrap().join("a letter.txt")), None);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
