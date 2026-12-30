//! What is in a folder, in which order, and noticing when that changes.

use std::cmp::Ordering;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fast_common::query::fold;
use fast_common::shell;
use rayon::prelude::*;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects};
use windows::core::HSTRING;

use crate::archive::{self, Fail};

pub const HIDDEN: u32 = 2;
/// Asking for the content would download it.
pub const IN_THE_CLOUD: u32 = 0x1000 | 0x40000 | 0x400000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub name: String,
    /// The folder it is in.
    pub folder_path: PathBuf,
    pub folder: bool,
    /// Unknown for a folder until the search service says it.
    pub size: Option<u64>,
    /// 100 ns since 1601.
    pub modified: u64,
    pub attributes: u32,
    /// In the recycle bin: where the file really is. `folder_path` is where it was, `modified` when it was deleted.
    pub deleted: Option<Box<Path>>,
}

impl Item {
    pub fn path(&self) -> PathBuf {
        match &self.deleted {
            Some(deleted) => deleted.to_path_buf(),
            // a whole drive: "C:" alone would be the folder a program happens to be in there
            None if self.name.ends_with(':') => self.folder_path.clone(),
            None => self.folder_path.join(&self.name),
        }
    }

    /// In small letters, without the dot.
    pub fn extension(&self) -> String {
        if self.folder {
            return String::new();
        }
        self.name.rsplit_once('.').map_or(String::new(), |(_, e)| fold(e))
    }

    pub fn kind(&self) -> String {
        match self.extension() {
            _ if self.folder => "Folder".into(),
            e if e.is_empty() || e.len() > 12 => "File".into(),
            e if archive::opens(&self.name) => {
                let tar = self.name.to_lowercase().ends_with(&format!(".tar.{e}"));
                format!("{}{} archive", if tar { "TAR." } else { "" }, e.to_uppercase())
            }
            e => format!("{} file", e.to_uppercase()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Column {
    Name,
    Modified,
    Kind,
    Size,
}

impl Column {
    pub const ALL: [Column; 4] = [Column::Name, Column::Modified, Column::Kind, Column::Size];
    pub fn title(self) -> &'static str {
        ["Name", "Modified", "Type", "Size"][self as usize]
    }
    pub fn title_in_bin(self) -> &'static str {
        if self == Column::Modified { "Deleted" } else { self.title() }
    }
}

/// What is in a folder, and whether a file in it is still being written: worth another look soon.
pub fn look(folder: &Path, hidden: bool) -> Result<(Vec<Item>, bool), Fail> {
    let mut items = list(folder, hidden)?;
    let growing = !archive::is_inside(folder) && real_sizes(&mut items);
    Ok((items, growing))
}

/// While a program writes a file, the folder still has its old size, mostly 0. Asks new and empty files themselves.
fn real_sizes(items: &mut [Item]) -> bool {
    const RECENT: u64 = 60 * 10_000_000;
    /// Opening files takes time. So many are not all being written.
    const MOST: usize = 500;
    let now = shell::now();
    let new = |i: &&mut Item| {
        !i.folder && i.attributes & IN_THE_CLOUD == 0 && (i.size == Some(0) || now.abs_diff(i.modified) < RECENT)
    };
    let new: Vec<_> = items.iter_mut().filter(new).take(MOST).collect();
    let differs = |item: &mut Item| {
        let Ok(meta) = std::fs::symlink_metadata(item.path()) else { return false };
        let real = Some(meta.file_size());
        std::mem::replace(&mut item.size, real) != real
    };
    new.into_par_iter().map(differs).reduce(|| false, |a, b| a | b)
}

pub fn list(folder: &Path, hidden: bool) -> Result<Vec<Item>, Fail> {
    if let Some((archive, inside)) = archive::split(folder) {
        return archive::open(&archive)?.list(&inside, hidden);
    }
    if let Some(server) = crate::extra::server(folder) {
        return Ok(crate::extra::shares(folder, &server)?);
    }
    let entries = std::fs::read_dir(folder).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "This folder does not exist, or its drive is not there.".to_string(),
        std::io::ErrorKind::PermissionDenied => "You may not look into this folder.".into(),
        _ => e.to_string(),
    })?;
    let item = |entry: std::fs::DirEntry| {
        let meta = entry.metadata().ok()?; // comes with the listing: no extra disk access
        let attributes = meta.file_attributes();
        let folder_too = attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
        (hidden || attributes & HIDDEN == 0).then(|| Item {
            name: entry.file_name().to_string_lossy().into_owned(),
            folder_path: folder.into(),
            folder: folder_too,
            size: (!folder_too).then(|| meta.file_size()),
            modified: meta.last_write_time(),
            attributes,
            deleted: None,
        })
    };
    Ok(entries.flatten().filter_map(item).collect())
}

/// "a2" before "a10": numbers in names count as numbers. Both names folded.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.as_bytes(), b.as_bytes());
    fn digits(s: &[u8]) -> (&[u8], &[u8]) {
        let end = s.iter().position(|c| !c.is_ascii_digit()).unwrap_or(s.len());
        let zeros = s[..end].iter().take_while(|c| **c == b'0').count();
        (&s[zeros..end], &s[end..])
    }
    while let (Some(c), Some(d)) = (x.first(), y.first()) {
        if c.is_ascii_digit() && d.is_ascii_digit() {
            let ((n, rest_x), (m, rest_y)) = (digits(x), digits(y));
            let order = n.len().cmp(&m.len()).then_with(|| n.cmp(m));
            if order != Ordering::Equal {
                return order;
            }
            (x, y) = (rest_x, rest_y);
        } else if c == d {
            (x, y) = (&x[1..], &y[1..]);
        } else {
            return c.cmp(d);
        }
    }
    x.len().cmp(&y.len()).then_with(|| a.cmp(b))
}

/// Folders first, then by a column, then by name.
pub fn sort(items: &mut Vec<Item>, by: Column, descending: bool) {
    let mut keyed: Vec<(String, String, Item)> = std::mem::take(items)
        .into_par_iter()
        .map(|i| (fold(&i.name), if by == Column::Kind { i.extension() } else { String::new() }, i))
        .collect();
    keyed.par_sort_unstable_by(|(a, kind_a, x), (b, kind_b, y)| {
        let names = || natural(a, b);
        let order = match by {
            Column::Name => names(),
            Column::Modified => x.modified.cmp(&y.modified).then_with(names),
            Column::Size => x.size.cmp(&y.size).then_with(names),
            Column::Kind => natural(kind_a, kind_b).then_with(names),
        };
        y.folder.cmp(&x.folder).then(if descending { order.reverse() } else { order })
    });
    items.extend(keyed.into_iter().map(|k| k.2));
}

/// Says when something in a folder changed, until it is dropped.
pub struct Watch {
    stop: Arc<Event>,
}

/// A Windows event, closed when nobody has it anymore.
struct Event(HANDLE);
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Drop for Event {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl Watch {
    pub fn new(folder: &Path, changed: impl Fn() -> bool + Send + 'static) -> Option<Watch> {
        let path = HSTRING::from(folder);
        let any = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_ATTRIBUTES
            | FILE_NOTIFY_CHANGE_SIZE
            | FILE_NOTIFY_CHANGE_LAST_WRITE;
        // watching keeps a stick from being removed safely
        const REMOVABLE: u32 = 2;
        let drive = HSTRING::from(folder.components().next()?.as_os_str().to_string_lossy().into_owned() + "\\");
        if unsafe { GetDriveTypeW(&drive) } == REMOVABLE {
            return None;
        }
        let stop = Arc::new(Event(unsafe { CreateEventW(None, true, false, None) }.ok()?));
        let shared = stop.clone();
        std::thread::spawn(move || unsafe {
            let shared = shared;
            // opening it can take seconds on a sleeping network drive: not on the window's thread
            if let Ok(changes) = FindFirstChangeNotificationW(&path, false, any) {
                let both = [shared.0, HANDLE(changes.0)];
                while WaitForMultipleObjects(&both, false, INFINITE).0 == WAIT_OBJECT_0.0 + 1 {
                    // many changes come together
                    let more = WaitForMultipleObjects(&both[..1], false, 200);
                    if more == WAIT_OBJECT_0 || FindNextChangeNotification(changes).is_err() || !changed() {
                        break;
                    }
                }
                let _ = FindCloseChangeNotification(changes);
            }
        });
        Some(Watch { stop })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = unsafe { SetEvent(self.stop.0) };
    }
}

/// Files the preview shows the text of.
pub fn is_text(item: &Item) -> bool {
    const KNOWN: &str = " txt md log csv tsv json jsonc xml yml yaml toml ini cfg conf rs c h cpp hpp cc cs java kt go py rb \
                         php js mjs ts jsx tsx css scss html htm svg sh bat cmd ps1 psm1 sql lua swift zig srt vtt tex \
                         gitignore gitattributes editorconfig env properties gradle cmake diff patch reg iss lock ";
    !item.folder && item.attributes & IN_THE_CLOUD == 0 && KNOWN.contains(&format!(" {} ", item.extension()))
}

/// The first few thousand letters of a text file. None if it isn't text after all.
pub fn beginning(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut data = Vec::new();
    match std::fs::File::open(path) {
        Ok(file) => drop(file.take(16 << 10).read_to_end(&mut data).ok()?),
        Err(_) => data = archive::beginning(path, 16 << 10)?,
    }
    let text = match data.as_slice() {
        [0xff, 0xfe, rest @ ..] => {
            let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
            String::from_utf16_lossy(&units)
        }
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        all if all.contains(&0) => return None,
        all => String::from_utf8_lossy(all).into_owned(),
    };
    let lines: Vec<&str> = text.lines().take(80).map(|l| l.char_indices().nth(400).map_or(l, |c| &l[..c.0])).collect();
    Some(lines.join("\n").replace('\t', "    "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_in_names() {
        let sorted = ["", "a", "a1", "a02", "a2", "a10", "a10b", "ab", "b1.9", "b1.10"];
        for (i, a) in sorted.iter().enumerate() {
            for (j, b) in sorted.iter().enumerate() {
                assert_eq!(natural(a, b), i.cmp(&j), "{a} {b}");
            }
        }
    }

    #[test]
    fn sorting() {
        let item = |name: &str, folder, size| Item { name: name.into(), folder, size, ..Default::default() };
        let mut items = vec![
            item("b.txt", false, Some(5)),
            item("Z", true, None),
            item("a.zip", false, Some(9)),
            item("c", true, None),
        ];
        let names = |items: &[Item]| items.iter().map(|i| i.name.clone()).collect::<Vec<_>>().join(" ");
        sort(&mut items, Column::Name, false);
        assert_eq!(names(&items), "c Z a.zip b.txt");
        sort(&mut items, Column::Size, true);
        assert_eq!(names(&items), "Z c a.zip b.txt");
        sort(&mut items, Column::Kind, false);
        assert_eq!(names(&items), "c Z b.txt a.zip");
    }

    #[test]
    fn listing_and_watching() {
        let folder = std::env::temp_dir().join(format!("fast-files-test-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("inside")).unwrap();
        let (send, changed) = std::sync::mpsc::channel();
        let watch = Watch::new(&folder, move || send.send(()).is_ok());
        std::thread::sleep(std::time::Duration::from_millis(200));
        std::fs::write(folder.join("ü.txt"), "12345").unwrap();
        changed.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        let mut items = list(&folder, false).unwrap();
        sort(&mut items, Column::Name, false);
        assert_eq!((items[0].name.as_str(), items[0].folder, items[0].size), ("inside", true, None));
        assert_eq!((items[1].name.as_str(), items[1].folder, items[1].size), ("ü.txt", false, Some(5)));
        assert_eq!(items[1].kind(), "TXT file");
        drop(watch);
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(list(&folder, false).is_err());
    }

    /// The folder says 0 as long as the file is open.
    #[test]
    fn a_file_being_written() {
        use std::io::Write;
        let folder = std::env::temp_dir().join(format!("fast-files-growing-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut file = std::fs::File::create(folder.join("a.bin")).unwrap();
        file.write_all(&[1; 5000]).unwrap();
        let (items, growing) = look(&folder, false).unwrap();
        assert_eq!((items[0].size, growing), (Some(5000), true));
        drop(file);
        let (items, growing) = look(&folder, false).unwrap();
        assert_eq!((items[0].size, growing), (Some(5000), false));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
