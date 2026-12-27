//! Overwriting a drive's free space, where deleted files still are. A hidden folder is filled with files until nothing more
//! fits, and then deleted. The user's files are not touched.

use std::fs::{File, OpenOptions};
use std::io::{Error, Result, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

use fast_common::{registry, shell};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::FSCTL_SET_COMPRESSION;
use windows::core::HSTRING;

use crate::write::{Data, PIECE, Passes, Pattern, Progress, Random, SECTOR, open, overwrite, seed};
use crate::{KEY, disk};

const PREFIX: &str = ".fast-disk-eraser-";
/// As long as this is open, the folder is in use.
const LOCK: &str = "lock";
/// FAT can't have larger files than 4 GB.
const LARGEST: u64 = 1 << 30;
/// Given back once the drive is full, as room for the tiny files.
const RESERVE: u64 = 64 << 20;
/// Files as large as fit into the drive's list of files, where those of deleted small files are.
const TINY: usize = 640;
const TINY_MOST: usize = 100_000;

#[derive(Debug, Default)]
pub struct Outcome {
    pub bytes: u64,
    /// What was still free when nothing more could be written.
    pub left: u64,
    pub stopped: bool,
}

/// The folders that are being filled are written down, so that one that a power cut left behind can be found.
fn noted() -> String {
    format!("{KEY}\\Filling")
}

fn is_full(e: &Error) -> bool {
    matches!(e.raw_os_error(), Some(39 | 112 | 223 | 1295))
}

/// The folder with the files. It is deleted whatever happens.
struct Filling {
    path: PathBuf,
    lock: Option<File>,
}

impl Filling {
    fn new(root: &Path) -> Result<Self> {
        let name = format!("{PREFIX}{}", Random::new(seed()).name(10));
        // not everybody may write at the top of every drive
        let mut places = vec![root.to_path_buf()];
        places.extend(Some(std::env::temp_dir()).filter(|t| disk::letter(t) == disk::letter(root)));
        let mut last = Error::other("There is no drive.");
        for place in places {
            let path = place.join(&name);
            registry::write_text(&noted(), &path.to_string_lossy(), "");
            match std::fs::create_dir(&path) {
                Ok(()) => {
                    let mut filling = Filling { path, lock: None };
                    let lock = filling.path.join(LOCK);
                    filling.lock = Some(OpenOptions::new().write(true).create_new(true).share_mode(0).open(lock)?);
                    filling.prepare();
                    return Ok(filling);
                }
                Err(e) => {
                    registry::delete_value(&noted(), &path.to_string_lossy());
                    last = e;
                }
            }
        }
        Err(last)
    }

    /// Hidden, and never compressed: a drive that compresses would swallow zeros without end.
    fn prepare(&self) {
        unsafe {
            let hidden = FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;
            let _ = SetFileAttributesW(&HSTRING::from(self.path.as_path()), hidden);
            let folder =
                OpenOptions::new().read(true).write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(&self.path);
            if let Ok(folder) = folder {
                let (none, mut got) = (0u16, 0); // Windows writes to `got`, also when there is nothing to say
                let _ = DeviceIoControl(
                    HANDLE(folder.as_raw_handle()),
                    FSCTL_SET_COMPRESSION,
                    Some((&raw const none).cast()),
                    2,
                    None,
                    0,
                    Some(&mut got),
                    None,
                );
            }
        }
    }
}

impl Drop for Filling {
    fn drop(&mut self) {
        self.lock = None;
        if std::fs::remove_dir_all(&self.path).is_ok() {
            registry::delete_value(&noted(), &self.path.to_string_lossy());
            registry::delete_if_empty(&noted());
        }
    }
}

/// Deletes folders that a power cut left behind. Returns how many.
pub fn clean() -> usize {
    let mut count = 0;
    for name in registry::names(&noted()) {
        let path = PathBuf::from(&name);
        // only a folder of ours, whatever stands in the registry
        let ours = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with(PREFIX));
        let folder = std::fs::symlink_metadata(&path);
        if ours && folder.is_ok_and(|m| m.is_dir()) {
            // another window is at it
            let lock = path.join(LOCK);
            if lock.exists() && std::fs::remove_file(&lock).is_err() {
                continue;
            }
            if std::fs::remove_dir_all(&path).is_err() {
                continue;
            }
            count += 1;
        } else if path.parent().is_some_and(|p| !p.exists()) {
            continue; // the drive is not plugged in
        }
        registry::delete_value(&noted(), &name);
    }
    registry::delete_if_empty(&noted());
    count
}

/// Writes until the file has `limit` bytes or the drive is full. Returns how much, and if it is full.
fn fill(
    file: &mut (impl Write + Seek),
    limit: u64,
    data: &mut Data,
    piece: &mut usize,
    progress: &Progress,
) -> Result<(u64, bool)> {
    let mut written = 0;
    while written < limit {
        if progress.stopped() {
            break;
        }
        let size = (*piece as u64).min(limit - written) as usize;
        match file.seek(SeekFrom::Start(written)).and_then(|_| file.write(data.next(size)?)) {
            Ok(0) => return Ok((written, true)),
            Ok(more) => {
                written += more as u64;
                progress.done.fetch_add(more as u64, Relaxed);
            }
            // smaller pieces still fit
            Err(e) if is_full(&e) && *piece > SECTOR => *piece = (*piece / 16).max(SECTOR),
            Err(e) if is_full(&e) => return Ok((written, true)),
            Err(e) => return Err(e),
        }
    }
    Ok((written, false))
}

/// The free space of one drive.
struct Space<'a> {
    folder: &'a Path,
    /// What must not be exceeded, however long the drive takes more.
    most: u64,
    files: Vec<(PathBuf, u64)>,
    made: usize,
}

impl Space<'_> {
    fn total(&self) -> u64 {
        self.files.iter().map(|f| f.1).sum()
    }

    /// One file. Returns if the drive is full.
    fn file(&mut self, limit: u64, data: &mut Data, piece: &mut usize, progress: &Progress) -> Result<bool> {
        let path = self.folder.join(format!("{:05}", self.made));
        self.made += 1;
        let mut file = match open(&path, true, true).or_else(|_| open(&path, true, false)) {
            Ok(file) => file,
            Err(e) if is_full(&e) => return Ok(true),
            Err(e) => return Err(e),
        };
        let (written, full) = fill(&mut file, limit, data, piece, progress)?;
        match file.sync_all() {
            Err(e) if !is_full(&e) => return Err(e),
            _ => {}
        }
        self.files.push((path, written));
        Ok(full)
    }

    fn fill(&mut self, pattern: Pattern, progress: &Progress) -> Result<()> {
        let mut data = Data::new(pattern, seed(), u64::MAX);
        let mut piece = PIECE;
        while !progress.stopped() && self.total() < self.most {
            if self.file(LARGEST, &mut data, &mut piece, progress)? {
                break;
            }
        }
        Ok(())
    }

    /// Small deleted files are in the drive's list of files itself. New ones take their places.
    fn tiny(&self, progress: &Progress) {
        progress.say("Overwriting small deleted files", "");
        let (mut random, mut data) = (Random::new(seed()), [0; TINY]);
        for at in 0..TINY_MOST {
            let folder = self.folder.join(format!("t{}", at / 2000));
            if progress.stopped() || (at % 2000 == 0 && std::fs::create_dir(&folder).is_err()) {
                return;
            }
            random.fill(&mut data);
            let made = File::create_new(folder.join(at.to_string())).and_then(|mut f| f.write_all(&data));
            if made.is_err() {
                return; // full
            }
        }
    }
}

/// Overwrites the free space of the drive `root` ("D:\"). `limit` is for tests: all of it, if there is none.
pub fn wipe(root: &Path, passes: Passes, limit: Option<u64>, progress: &Progress) -> Result<Outcome> {
    let free = shell::free_space(root).ok_or_else(Error::last_os_error)?;
    let aim = limit.unwrap_or(free).min(free);
    progress.all.store(aim.max(1) * passes.count(), Relaxed);
    progress.say("Filling the free space", "");
    let filling = Filling::new(root)?;
    let most = if limit.is_some() { aim } else { free + free / 20 + RESERVE };
    let mut space = Space { folder: &filling.path, most, files: Vec::new(), made: 0 };
    let patterns = passes.patterns();
    let small = disk::system(root) == "NTFS";
    if small {
        let mut data = Data::new(patterns[0], seed(), u64::MAX);
        let size = RESERVE.min(aim / 4) / SECTOR as u64 * SECTOR as u64;
        space.file(size, &mut data, &mut { PIECE }, progress)?;
    }
    if limit.is_none() {
        space.fill(patterns[0], progress)?;
    }
    if small && !progress.stopped() {
        let (reserve, size) = space.files.remove(0);
        std::fs::remove_file(reserve)?;
        progress.done.fetch_sub(size, Relaxed);
        space.tiny(progress);
        progress.say("Filling the rest", "");
        if limit.is_none() {
            space.fill(patterns[0], progress)?;
        }
    }
    let bytes = space.total();
    let left = shell::free_space(root).unwrap_or(0);
    // other programs wrote and deleted meanwhile
    progress.all.store(bytes.max(1) * passes.count(), Relaxed);
    progress.done.store(bytes, Relaxed);
    for pattern in &patterns[1..] {
        progress.say("Overwriting it once more", "");
        for (path, size) in &space.files {
            if progress.stopped() {
                break;
            }
            let done = open(path, false, true)
                .or_else(|_| open(path, false, false))
                .and_then(|mut file| overwrite(&mut file, *size, *pattern, seed(), progress));
            if let Err(e) = done
                && !progress.stopped()
            {
                return Err(e);
            }
        }
    }
    progress.say("Giving the space back", "");
    let path = filling.path.clone();
    drop(filling);
    if path.exists() {
        let words = format!("The folder {} could not be deleted. Delete it to get the space back.", path.display());
        return Err(Error::other(words));
    }
    Ok(Outcome { bytes, left, stopped: progress.stopped() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_filled_to_its_limit() {
        let folder = crate::scratch("fill");
        let progress = Progress::default();
        let mut space = Space { folder: &folder, most: 0, files: Vec::new(), made: 0 };
        let mut data = Data::new(Pattern::Random, 1, u64::MAX);
        let size = (PIECE + 3 * SECTOR) as u64;
        assert!(!space.file(size, &mut data, &mut { PIECE }, &progress).unwrap());
        assert_eq!((space.total(), std::fs::metadata(folder.join("00000")).unwrap().len()), (size, size));
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// A drive with room for `room` bytes, that also breaks on demand.
    struct Small(u64, i32);

    impl Write for Small {
        fn write(&mut self, data: &[u8]) -> Result<usize> {
            if data.len() as u64 > self.0 {
                return Err(Error::from_raw_os_error(self.1));
            }
            self.0 -= data.len() as u64;
            Ok(data.len())
        }

        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }

    impl Seek for Small {
        fn seek(&mut self, _: SeekFrom) -> Result<u64> {
            Ok(0)
        }
    }

    #[test]
    fn until_nothing_more_fits() {
        let progress = Progress::default();
        let mut data = Data::new(Pattern::Random, 1, u64::MAX);
        let room = 3 * PIECE as u64 + 5 * SECTOR as u64 + 100;
        let (written, full) = fill(&mut Small(room, 112), LARGEST, &mut data, &mut { PIECE }, &progress).unwrap();
        assert_eq!((written, full), (room - 100, true), "all but less than a sector");
        // anything else than a full drive is a failure, not the end
        assert!(fill(&mut Small(room, 1117), LARGEST, &mut data, &mut { PIECE }, &progress).is_err());
    }

    /// The folder goes, also when it is stopped; one in use stays. Never fills a drive: it is stopped before it begins.
    #[test]
    fn nothing_is_left() {
        let root = PathBuf::from(format!("{}\\", disk::letter(&std::env::temp_dir()).unwrap()));
        let filling = Filling::new(&root).unwrap();
        let path = filling.path.clone();
        std::fs::write(path.join("x"), "x").unwrap();
        clean();
        assert!(path.join("x").exists(), "it is in use");
        drop(filling);
        assert!(!path.exists());

        let progress = Progress::default();
        progress.stop();
        let outcome = wipe(&root, Passes::Three, Some(1 << 20), &progress).unwrap();
        assert!(outcome.stopped && outcome.bytes == 0);
        assert!(!registry::names(&noted()).iter().any(|n| Path::new(n).exists()));
    }
}
