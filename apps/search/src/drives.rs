//! The drives of this PC: each is read on a thread of its own, which then keeps its index up to date.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::HSTRING;

use crate::index::Index;
use crate::{ntfs, walk};

/// Fixed drives only.
const FIXED: u32 = 3;

const SOON: Duration = Duration::from_secs(5);
const LATE: Duration = Duration::from_secs(3600);

pub struct Volume {
    /// "C:"
    pub name: String,
    /// None until it was read once.
    pub index: RwLock<Option<Index>>,
    /// Milliseconds.
    pub took: AtomicU32,
    /// Bytes of its list of files, and how many of them were read. 0 of 0 where nobody knows.
    size: AtomicU64,
    done: AtomicU64,
}

#[derive(Default)]
pub struct Drives {
    pub all: RwLock<Vec<Arc<Volume>>>,
}

impl Volume {
    fn new(name: &str) -> Arc<Self> {
        Arc::new(Volume {
            name: name.into(),
            index: RwLock::new(None),
            took: AtomicU32::new(0),
            size: AtomicU64::new(0),
            done: AtomicU64::new(0),
        })
    }

    /// How far the first reading is, in percent.
    pub fn progress(&self) -> Option<u8> {
        let (size, done) = (self.size.load(Ordering::Relaxed), self.done.load(Ordering::Relaxed));
        (size > 0).then(|| (done * 100 / size).min(99) as u8)
    }

    fn set(&self, index: Index, since: Instant) {
        self.took.store(since.elapsed().as_millis() as u32, Ordering::Relaxed);
        println!("{} in {} ms", walk::summary(&index), since.elapsed().as_millis());
        *self.index.write().unwrap() = Some(index);
    }

    /// Reads the drive and follows its changes. Returns when that stopped working.
    fn follow_ntfs(&self) -> Result<(), String> {
        let since = Instant::now();
        let mut drive = ntfs::Drive::open(&self.name)?;
        let mut index = Index::new(&self.name, ntfs::ROOT, drive.cluster());
        self.size.store(drive.size(), Ordering::Relaxed);
        self.done.store(0, Ordering::Relaxed);
        drive.files(&mut index, &self.done)?;
        index.pack(true);
        self.set(index, since);
        loop {
            let changed = drive.changes()?;
            // ask the drive first, so that searches wait only for the moment the answers are put in
            let now: Vec<_> = changed.into_iter().map(|id| (id, drive.file(id))).collect();
            if let Some(index) = &mut *self.index.write().unwrap() {
                for (id, record) in &now {
                    match record {
                        Some(record) => index.put(record),
                        None => index.remove(*id),
                    }
                }
                index.pack(false);
                index.forget_totals();
            }
        }
    }

    /// For other file systems: read everything again some time after something changed.
    fn follow_other(&self) {
        let top = format!("{}\\", self.name);
        let any = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_SIZE
            | FILE_NOTIFY_CHANGE_LAST_WRITE;
        let Ok(changes) = (unsafe { FindFirstChangeNotificationW(&HSTRING::from(&top), true, any) }) else {
            return;
        };
        loop {
            let since = Instant::now();
            self.set(walk::read(&self.name, &top), since);
            // a large drive is read less often
            std::thread::sleep((since.elapsed() * 20).max(Duration::from_secs(2)));
            unsafe {
                if WaitForSingleObject(HANDLE(changes.0), u32::MAX) != WAIT_OBJECT_0
                    || FindNextChangeNotification(changes).is_err()
                {
                    let _ = FindCloseChangeNotification(changes);
                    return;
                }
            }
        }
    }
}

fn fixed(name: &str) -> bool {
    unsafe { GetDriveTypeW(&HSTRING::from(format!("{name}\\"))) == FIXED }
}

fn is_ntfs(name: &str) -> bool {
    let mut system = [0u16; 32];
    let top = HSTRING::from(format!("{name}\\"));
    let known = unsafe { GetVolumeInformationW(&top, None, None, None, None, Some(&mut system)) };
    known.is_ok() && String::from_utf16_lossy(&system).trim_end_matches('\0') == "NTFS"
}

/// How long to wait before a drive whose changes can't be followed any more is read again. What is known of it stays
/// until then. If it keeps failing the wait grows, so that no drive is ever read over and over.
fn next_wait(last: Duration, worked_for: Duration, was_read: bool) -> Duration {
    if was_read && worked_for < LATE { (last * 4).min(LATE) } else { SOON }
}

/// One folder instead of the drives, for trying things out without being the system.
pub fn only(folder: &str) -> Arc<Drives> {
    let drives = Arc::new(Drives::default());
    let folder = folder.trim_end_matches('\\');
    let volume = Volume::new(folder);
    drives.all.write().unwrap().push(volume.clone());
    let since = Instant::now();
    volume.set(walk::read(folder, &format!("{folder}\\")), since);
    drives
}

/// Starts reading all fixed drives, and notices those that come and go.
pub fn follow() -> Arc<Drives> {
    let drives = Arc::new(Drives::default());
    let shared = drives.clone();
    let look = move || {
        let mask = unsafe { GetLogicalDrives() };
        let letters = (0..26u8).filter(|i| mask >> i & 1 == 1).map(|i| format!("{}:", (b'A' + i) as char));
        let present: Vec<String> = letters.filter(|n| fixed(n)).collect();
        let mut all = shared.all.write().unwrap();
        all.retain(|v| present.contains(&v.name));
        for name in present {
            if all.iter().any(|v| v.name == name) {
                continue;
            }
            let volume = Volume::new(&name);
            all.push(volume.clone());
            let shared = shared.clone();
            std::thread::spawn(move || {
                let mut wait = SOON;
                loop {
                    let since = Instant::now();
                    let ntfs = is_ntfs(&volume.name);
                    if ntfs {
                        let why = volume.follow_ntfs().unwrap_err();
                        println!("{}: {why}", volume.name);
                    }
                    // not NTFS (anymore), or it can't be read as a whole: folder by folder
                    if !ntfs || volume.index.read().unwrap().is_none() {
                        volume.follow_other();
                    }
                    wait = next_wait(wait, since.elapsed(), volume.index.read().unwrap().is_some());
                    std::thread::sleep(wait);
                    // unplugged: a look took it off the list
                    if !shared.all.read().unwrap().iter().any(|v| Arc::ptr_eq(v, &volume)) {
                        return;
                    }
                }
            });
        }
        all.sort_by(|a, b| a.name.cmp(&b.name));
    };
    look();
    let shared = drives.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(5));
            look();
            for volume in shared.all.read().unwrap().iter() {
                // a drive on which nothing changes would keep them for ever
                if let Ok(Some(index)) = volume.index.try_read().as_deref() {
                    index.forget_totals();
                }
            }
        }
    });
    drives
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_over_and_over() {
        let (mut wait, mut readings, mut time) = (SOON, 0, Duration::ZERO);
        while time < Duration::from_secs(24 * 3600) {
            wait = next_wait(wait, Duration::from_secs(5), true);
            time += wait;
            readings += 1;
        }
        assert!(readings < 30, "{readings} readings in a day");
        // it worked for a long time, or was never read, like a locked drive: soon again
        assert_eq!((next_wait(LATE, LATE, true), next_wait(LATE, SOON, false)), (SOON, SOON));
    }
}
