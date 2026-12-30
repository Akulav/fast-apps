//! What is known of a folder: its documents, and in which part of the index each one is. The list is small, and written
//! as a new file that then takes the old one's place, so that it is always whole.

use std::collections::HashSet;
use std::fs::File;
use std::hash::Hasher;
use std::io::{self, Read};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::bytes::{Bytes, put, put_text};
use crate::read::{self, Parts, Problem};
use crate::segment::Segment;

/// Another number when documents are read in another way: then all are read again.
const MAGIC: &[u8; 8] = b"FASTLST1";
const LIST: &str = "list";

const REPARSE_POINT: u32 = 0x400;
const SYSTEM: u32 = 0x4;
/// Only in the cloud: opening it would download it.
const RECALL: u32 = 0x40_0000;
const OFFLINE: u32 = 0x1000;

/// Where all folders' indexes are kept.
pub fn home() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Akulav").join("Fast Documents"))
}

/// Where the index of one folder is.
pub fn place_of(home: &Path, folder: &Path) -> PathBuf {
    let mut hash = rustc_hash::FxHasher::default();
    let name = folder.to_string_lossy().to_lowercase();
    hash.write(name.trim_end_matches('\\').as_bytes());
    home.join(format!("{:016x}", hash.finish()))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Doc {
    /// Below the folder.
    pub path: Box<str>,
    pub size: u64,
    pub modified: u64,
    /// Which part of the index, and the how-manieth document there. Its name is there even if its text can't be read.
    pub segment: u32,
    pub number: u32,
    pub parts: Parts,
    pub problem: Option<Problem>,
}

impl Doc {
    pub fn name(&self) -> &str {
        self.path.rsplit_once('\\').map_or(&self.path, |p| p.1)
    }

    pub fn folder(&self) -> &str {
        self.path.rsplit_once('\\').map_or("", |p| p.0)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    pub id: u32,
    /// Documents in it, those that are gone too.
    pub documents: u32,
    pub size: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    pub folder: PathBuf,
    pub docs: Vec<Doc>,
    pub parts: Vec<Part>,
    pub next: u32,
}

/// New ones go at the end: they are kept by their number.
const PROBLEMS: [Problem; 7] = [
    Problem::Password,
    Problem::NoText,
    Problem::Broken,
    Problem::Trouble,
    Problem::Cloud,
    Problem::TooLarge,
    Problem::Locked,
];

fn check(data: &[u8]) -> [u8; 8] {
    let mut hash = rustc_hash::FxHasher::default();
    hash.write(data);
    hash.finish().to_le_bytes()
}

impl List {
    pub fn part_path(place: &Path, id: u32) -> PathBuf {
        place.join(format!("{id}.part"))
    }

    fn write(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        put_text(&mut out, &self.folder.to_string_lossy());
        put(&mut out, self.next.into());
        put(&mut out, self.parts.len() as u64);
        for part in &self.parts {
            [part.id.into(), part.documents.into(), part.size].into_iter().for_each(|n| put(&mut out, n));
        }
        put(&mut out, self.docs.len() as u64);
        for doc in &self.docs {
            put_text(&mut out, &doc.path);
            let parts = match doc.parts {
                Parts::None => 0,
                Parts::Pages => 1,
                Parts::Slides => 2,
            };
            let problem = doc.problem.map_or(0, |p| 1 + PROBLEMS.iter().position(|o| *o == p).unwrap_or(0) as u64);
            [doc.size, doc.modified, doc.segment.into(), doc.number.into(), parts + problem * 4]
                .into_iter()
                .for_each(|n| put(&mut out, n));
        }
        let sum = check(&out);
        out.extend(sum);
        out
    }

    fn parse(data: &[u8]) -> Option<List> {
        let (data, sum) = data.split_last_chunk::<8>()?;
        if *sum != check(data) {
            return None;
        }
        let mut data = Bytes(data.strip_prefix(MAGIC)?);
        let mut list = List { folder: data.text()?.into(), next: data.small()?, ..List::default() };
        for _ in 0..data.number()? {
            list.parts.push(Part { id: data.small()?, documents: data.small()?, size: data.number()? });
        }
        for _ in 0..data.number()? {
            let path = data.text()?.into();
            let (size, modified) = (data.number()?, data.number()?);
            let (segment, number, state) = (data.small()?, data.small()?, data.number()? as usize);
            let parts = [Parts::None, Parts::Pages, Parts::Slides].get(state % 4).copied()?;
            let problem = (state / 4).checked_sub(1).and_then(|i| PROBLEMS.get(i)).copied();
            list.docs.push(Doc { path, size, modified, segment, number, parts, problem });
        }
        Some(list)
    }

    pub fn load(place: &Path) -> Option<List> {
        List::parse(&std::fs::read(place.join(LIST)).ok()?)
    }

    /// Only which folder it is for.
    pub fn folder_of(place: &Path) -> Option<PathBuf> {
        let mut data = Vec::new();
        File::open(place.join(LIST)).ok()?.take(4096).read_to_end(&mut data).ok()?;
        Some(Bytes(data.strip_prefix(MAGIC)?).text()?.into())
    }

    pub fn save(&self, place: &Path) -> io::Result<()> {
        use std::io::Write;
        let new = place.join("list.new");
        let mut file = File::create(&new)?;
        file.write_all(&self.write())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&new, place.join(LIST))
    }

    /// Deletes parts that the list doesn't name anymore. A window that still has one open can go on reading it.
    pub fn tidy(&self, place: &Path) {
        let used: HashSet<PathBuf> = self.parts.iter().map(|p| List::part_path(place, p.id)).collect();
        for entry in std::fs::read_dir(place).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "part") && !used.contains(&path) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// When the list was last written, to see if there is something new.
pub fn stamp(place: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(place.join(LIST)).ok()?;
    Some((meta.last_write_time(), meta.len()))
}

/// A document in the folder as it is now.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub path: String,
    pub size: u64,
    pub modified: u64,
    pub cloud: bool,
}

/// Every document below a folder, and the folders that couldn't be looked into.
pub fn look(folder: &Path) -> io::Result<(Vec<Seen>, Vec<String>)> {
    // if the drive is gone, nothing is known: that must not look like an empty folder
    std::fs::read_dir(folder)?;
    let closed = Mutex::new(Vec::new());
    let seen = look_in(folder, "", 0, &closed);
    Ok((seen, closed.into_inner().unwrap_or_default()))
}

fn look_in(top: &Path, below: &str, deep: usize, closed: &Mutex<Vec<String>>) -> Vec<Seen> {
    let (mut folders, mut seen) = (Vec::new(), Vec::new());
    let entries = match std::fs::read_dir(top.join(below)) {
        Ok(entries) => entries,
        Err(_) => {
            closed.lock().unwrap().push(format!("{below}\\"));
            return seen;
        }
    };
    for entry in entries.flatten() {
        let (Ok(meta), Ok(name)) = (entry.metadata(), entry.file_name().into_string()) else { continue };
        let attributes = meta.file_attributes();
        let path = if below.is_empty() { name.clone() } else { format!("{below}\\{name}") };
        if meta.is_dir() || attributes & 0x10 != 0 {
            // a link would lead to documents twice, or around in a circle; the recycle bin is no place to look
            let cloud = attributes & (RECALL | OFFLINE) != 0;
            if (attributes & REPARSE_POINT == 0 || cloud) && attributes & SYSTEM == 0 && deep < 64 {
                folders.push(path);
            }
        } else if read::knows(&name) && !name.starts_with("~$") && meta.len() > 0 {
            let cloud = attributes & (RECALL | OFFLINE) != 0;
            seen.push(Seen { path, size: meta.len(), modified: meta.last_write_time(), cloud });
        }
    }
    seen.par_extend(folders.par_iter().flat_map_iter(|f| look_in(top, f, deep + 1, closed)));
    seen
}

/// Compares what is known with what is there. Returns what stays, and what must be read.
pub fn compare(list: &List, seen: Vec<Seen>, closed: &[String]) -> (Vec<Doc>, Vec<Seen>) {
    let mut known: FxHashMap<&str, &Doc> = list.docs.iter().map(|d| (&d.path[..], d)).collect();
    let (mut stay, mut new) = (Vec::new(), Vec::new());
    for one in seen {
        match known.remove(&one.path[..]) {
            Some(doc)
                if doc.size == one.size
                    && doc.modified == one.modified
                    && (doc.problem == Some(Problem::Cloud)) <= one.cloud
                    // only when it can be opened now, or it would be written down anew each time
                    && (doc.problem != Some(Problem::Locked) || File::open(list.folder.join(&one.path)).is_err()) =>
            {
                stay.push(doc.clone())
            }
            _ => new.push(one),
        }
    }
    // what is in a folder that is closed just now isn't gone
    stay.extend(known.into_values().filter(|d| closed.iter().any(|c| d.path.starts_with(&c[..]))).cloned());
    (stay, new)
}

/// An open index, to search in.
pub struct Index {
    pub list: List,
    pub segments: Vec<Segment>,
    /// For each segment, which document in the list each of its documents is. `GONE` if it was changed or deleted.
    pub docs: Vec<Vec<u32>>,
}

pub const GONE: u32 = u32::MAX;

impl Index {
    pub fn open(place: &Path) -> Option<Index> {
        // the indexer may put two parts together just now, and delete them
        (0..5).find_map(|_| {
            let list = List::load(place)?;
            let open = |p: &Part| Segment::open(&List::part_path(place, p.id)).ok();
            let segments: Option<Vec<_>> = list.parts.par_iter().map(open).collect();
            Some(Index::new(list, segments?))
        })
    }

    fn new(list: List, segments: Vec<Segment>) -> Index {
        let mut docs: Vec<Vec<u32>> = segments.iter().map(|s| vec![GONE; s.documents.len()]).collect();
        for (i, doc) in list.docs.iter().enumerate() {
            let segment = list.parts.iter().position(|p| p.id == doc.segment);
            if let Some(slot) = segment.and_then(|s| docs[s].get_mut(doc.number as usize)) {
                *slot = i as u32;
            }
        }
        Index { list, segments, docs }
    }

    pub fn memory(&self) -> usize {
        self.segments.iter().map(Segment::memory).sum::<usize>()
            + self.list.docs.iter().map(|d| d.path.len() + size_of::<Doc>() + 4).sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list() {
        let doc = |path: &str, problem| Doc {
            path: path.into(),
            size: 5,
            modified: 1 << 60,
            segment: 3,
            number: 7,
            parts: Parts::Slides,
            problem,
        };
        let docs =
            vec![doc("a\\ż.pdf", None), doc("b.docx", Some(Problem::Password)), doc("c", Some(Problem::TooLarge))];
        let parts = vec![Part { id: 3, documents: 9, size: 1 << 40 }];
        let list = List { folder: "C:\\x".into(), docs, parts, next: 4 };
        let data = list.write();
        assert_eq!(List::parse(&data).as_ref(), Some(&list));
        for i in 0..data.len() {
            let mut bad = data.clone();
            bad[i] ^= 1;
            assert!(List::parse(&bad).is_none() && List::parse(&data[..i]).is_none());
        }
        assert_eq!((list.docs[0].name(), list.docs[0].folder(), list.docs[1].folder()), ("ż.pdf", "a", ""));
        let home = Path::new("h");
        assert_eq!(place_of(home, Path::new("C:\\Ab\\")), place_of(home, Path::new("c:\\aB")));
        assert_ne!(place_of(home, Path::new("C:\\Ab")), place_of(home, Path::new("C:\\Ac")));
    }

    #[test]
    fn only_what_is_new() {
        let seen = |path: &str, size, cloud| Seen { path: path.into(), size, modified: 1, cloud };
        let doc = |path: &str, problem| Doc {
            path: path.into(),
            size: 1,
            modified: 1,
            segment: 0,
            number: 0,
            parts: Parts::None,
            problem,
        };
        let cloud = Some(Problem::Cloud);
        let docs =
            vec![doc("a", None), doc("b", None), doc("c", cloud), doc("d", cloud), doc("e", None), doc("f\\g", None)];
        let list = List { docs, ..List::default() };
        let now = vec![
            seen("a", 1, false),
            seen("b", 2, false),
            seen("c", 1, true),
            seen("d", 1, false),
            seen("h", 1, false),
        ];
        let (stay, new) = compare(&list, now, &["f\\".into()]);
        assert_eq!(stay.iter().map(|d| &d.path[..]).collect::<Vec<_>>(), ["a", "c", "f\\g"]);
        assert_eq!(new.iter().map(|d| &d.path[..]).collect::<Vec<_>>(), ["b", "d", "h"]);
        assert!(look(Path::new("Z:\\no such folder")).is_err());
    }
}
