//! Properties: what there is to know about files and folders, gathered bit by bit.

use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use fast_common::text;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_FRIENDLYAPPNAME, AssocQueryStringW};
use windows::core::{HSTRING, PWSTR};

use crate::archive;
use crate::listing::{HIDDEN, Item};

const READ_ONLY: u32 = 1;

/// Counting stops when another window of facts is opened, or this one closed.
static NEWEST: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub number: u64,
    pub title: String,
    pub items: Vec<Item>,
    pub rows: Vec<(&'static str, String)>,
    /// None: some are and some are not. Not for what is in an archive.
    pub read_only: Option<bool>,
    pub hidden: Option<bool>,
    pub switches: bool,
    pub counting: bool,
}

#[derive(Default)]
struct Sum {
    files: u64,
    folders: u64,
    size: u64,
}

pub fn close() {
    NEWEST.fetch_add(1, Relaxed);
}

/// False once its card was closed or another one asked for.
pub fn is_newest(number: u64) -> bool {
    NEWEST.load(Relaxed) == number
}

/// A path as an item, for what is not in a list: the folder one is in.
pub fn item(path: &Path) -> Option<Item> {
    let name = crate::tab::name_of(path);
    let folder_path = path.parent().unwrap_or(path).to_path_buf();
    if let Some((archive, inside)) = archive::split(path).filter(|s| !s.1.is_empty()) {
        let list = archive::open(&archive).ok()?;
        let e = list.find(&inside)?;
        let attributes = e.attributes | archive::INSIDE;
        return Some(Item { name, folder_path, folder: e.folder, size: e.size, modified: e.modified, attributes });
    }
    let meta = std::fs::metadata(path).ok()?;
    let size = meta.is_file().then(|| meta.file_size());
    let (modified, attributes) = (meta.last_write_time(), meta.file_attributes());
    Some(Item { name, folder_path, folder: meta.is_dir(), size, modified, attributes })
}

fn both(size: u64) -> String {
    if size < 1024 { text::size(size) } else { format!("{} ({} bytes)", text::size(size), text::count(size)) }
}

fn count(files: u64, folders: u64) -> String {
    let some = |n: u64, one: &str, many: &str| format!("{} {}", text::count(n), if n == 1 { one } else { many });
    format!("{}, {}", some(files, "file", "files"), some(folders, "folder", "folders"))
}

/// The program that opens this kind of file.
fn program(extension: &str) -> Option<String> {
    let (mut name, mut length) = ([0u16; 260], 260);
    let extension = HSTRING::from(format!(".{extension}"));
    let text = Some(PWSTR(name.as_mut_ptr()));
    unsafe { AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_FRIENDLYAPPNAME, &extension, None, text, &mut length) }
        .ok()
        .ok()?;
    Some(String::from_utf16_lossy(&name[..(length as usize).saturating_sub(1)])).filter(|n| !n.is_empty())
}

/// How much of the drive a file takes: less for a compressed one, nothing for one in the cloud.
fn on_disk(path: &Path) -> Option<u64> {
    let mut high = 0;
    let low = unsafe { GetCompressedFileSizeW(&HSTRING::from(path), Some(&mut high)) };
    (low != u32::MAX).then_some((high as u64) << 32 | low as u64)
}

fn describe(facts: &mut Facts, sum: &Sum) {
    let items = &facts.items;
    let mut rows: Vec<(&'static str, String)> = Vec::new();
    let mut row = |name, value: String| {
        if !value.is_empty() {
            rows.push((name, value));
        }
    };
    let first = &items[0];
    let inside = first.attributes & archive::INSIDE != 0;
    let same = items.iter().all(|i| i.kind() == first.kind());
    row("Type", if same { first.kind() } else { "Different kinds".into() });
    if items.iter().all(|i| i.folder_path == first.folder_path) && first.path() != first.folder_path {
        row("Location", first.folder_path.to_string_lossy().into_owned());
    }
    let more = if facts.counting { " so far…" } else { "" };
    row("Size", both(sum.size) + more);
    if items.len() > 1 || first.folder {
        row("Contains", count(sum.files, sum.folders) + more);
    }
    if let [one] = &items[..] {
        let path = one.path();
        if inside {
            let entry = archive::split(&path).and_then(|(a, name)| Some(archive::open(&a).ok()?.find(&name)?.clone()));
            if let Some(entry) = entry {
                row("Packed", entry.packed.map(both).unwrap_or_default());
                row("Password", if entry.locked { "Yes".into() } else { String::new() });
            }
            row("Modified", if one.modified == 0 { String::new() } else { text::date(one.modified) });
        } else {
            if !one.folder {
                row("On the disk", on_disk(&path).map(both).unwrap_or_default());
                row("Opens with", program(&one.extension()).unwrap_or_default());
            }
            if let Ok(meta) = std::fs::metadata(&path) {
                row("Created", text::date(meta.creation_time()));
                row("Modified", text::date(meta.last_write_time()));
                row("Opened", text::date(meta.last_access_time()));
            }
            if let Some(open) =
                (!one.folder && archive::kind(&one.name).is_some()).then(|| archive::open(&path).ok()).flatten()
            {
                let folders = open.entries.iter().filter(|e| e.folder).count() as u64;
                let size = open.entries.iter().filter(|e| !e.folder).filter_map(|e| e.size).sum();
                row("Contains", count(open.entries.len() as u64 - folders, folders));
                row("Extracted", both(size));
            }
        }
    }
    facts.rows = rows;
}

fn switch(items: &[Item], bit: u32) -> Option<bool> {
    let on = items.iter().filter(|i| i.attributes & bit != 0).count();
    if on == 0 { Some(false) } else { (on == items.len()).then_some(true) }
}

/// Tells what is known at once, and then again and again while folders are being counted.
pub fn gather(items: Vec<Item>, tell: impl Fn(Facts)) {
    let Some(first) = items.first() else { return };
    let number = NEWEST.fetch_add(1, Relaxed) + 1;
    let title =
        if items.len() == 1 { first.name.clone() } else { format!("{} items", text::count(items.len() as u64)) };
    let inside = first.attributes & archive::INSIDE != 0;
    let drive = first.path().parent().is_none();
    let (read_only, hidden) = (switch(&items, READ_ONLY), switch(&items, HIDDEN));
    let mut facts = Facts {
        number,
        title,
        items,
        read_only,
        hidden,
        switches: !inside && !drive,
        counting: true,
        ..Default::default()
    };
    let mut sum = Sum::default();
    let mut waiting: Vec<PathBuf> = Vec::new();
    for item in &facts.items {
        if item.folder {
            sum.folders += 1;
            waiting.push(item.path());
        } else {
            sum.files += 1;
            sum.size += item.size.unwrap_or(0);
        }
    }
    if let ([one], true) = (&facts.items[..], true)
        && one.folder
    {
        sum.folders = 0; // only what is in it
    }
    if inside {
        for path in waiting.drain(..) {
            let Some((archive, name)) = archive::split(&path) else { continue };
            for item in archive::open(&archive).map(|a| a.below(&name)).unwrap_or_default() {
                if item.folder {
                    sum.folders += 1;
                } else {
                    sum.files += 1;
                    sum.size += item.size.unwrap_or(0);
                }
            }
        }
    }
    facts.counting = !waiting.is_empty();
    describe(&mut facts, &sum);
    tell(facts.clone());
    if waiting.is_empty() {
        return;
    }
    let mut said = Instant::now();
    while let Some(folder) = waiting.pop() {
        if NEWEST.load(Relaxed) != number {
            return;
        }
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
                sum.folders += 1;
                // a link to another folder is not in this one
                if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 {
                    waiting.push(entry.path());
                }
            } else {
                sum.files += 1;
                sum.size += meta.file_size();
            }
        }
        if said.elapsed() > Duration::from_millis(200) {
            describe(&mut facts, &sum);
            tell(facts.clone());
            said = Instant::now();
        }
    }
    facts.counting = false;
    describe(&mut facts, &sum);
    tell(facts);
}

/// Turns read-only or hidden on or off for these files themselves, not for what is in them.
pub fn set(items: &mut [Item], bit: Bit, on: bool) -> Result<(), String> {
    let bit = if bit == Bit::Hidden { HIDDEN } else { READ_ONLY };
    for item in items {
        let path = HSTRING::from(item.path().as_path());
        let now = unsafe { GetFileAttributesW(&path) };
        if now == INVALID_FILE_ATTRIBUTES {
            return Err(format!("{} is no longer there.", item.name));
        }
        let new = if on { now | bit } else { now & !bit };
        unsafe { SetFileAttributesW(&path, FILE_FLAGS_AND_ATTRIBUTES(new)) }.map_err(|e| e.message())?;
        item.attributes = new;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Bit {
    ReadOnly,
    Hidden,
}

impl Facts {
    /// After a switch was pressed.
    pub fn look_again(&mut self) {
        (self.read_only, self.hidden) = (switch(&self.items, READ_ONLY), switch(&self.items, HIDDEN));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counting_and_switching() {
        let top = std::env::temp_dir().join(format!("fast-files-facts-{}", std::process::id()));
        std::fs::create_dir_all(top.join("a/b")).unwrap();
        std::fs::write(top.join("a/x.txt"), vec![0; 3000]).unwrap();
        std::fs::write(top.join("a/b/y.txt"), vec![0; 2000]).unwrap();
        let folder = item(&top.join("a")).unwrap();
        let mut file = vec![item(&top.join("a/x.txt")).unwrap()];
        let last = std::cell::RefCell::new(Facts::default());
        let row = |name: &str| last.borrow().rows.iter().find(|r| r.0 == name).map(|r| r.1.clone()).unwrap_or_default();
        let found = std::sync::Mutex::new(());
        let _one = found.lock();
        gather(vec![folder.clone()], |f| *last.borrow_mut() = f);
        assert_eq!(row("Contains"), "2 files, 1 folder");
        assert!(row("Size").contains(&text::count(5000)) && !last.borrow().counting, "{}", row("Size"));
        gather(vec![folder, file[0].clone()], |f| *last.borrow_mut() = f);
        assert_eq!((last.borrow().title.as_str(), row("Contains").as_str()), ("2 items", "3 files, 2 folders"));
        set(&mut file, Bit::ReadOnly, true).unwrap();
        assert!(std::fs::metadata(top.join("a/x.txt")).unwrap().permissions().readonly());
        assert_eq!(switch(&file, READ_ONLY), Some(true));
        set(&mut file, Bit::ReadOnly, false).unwrap();
        std::fs::remove_dir_all(&top).unwrap();
        assert!(set(&mut file, Bit::Hidden, true).is_err());
    }
}
