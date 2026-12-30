//! All files of one drive in memory, made for looking through every name in a few milliseconds.
//!
//! The names are one long text, folded to small letters, and the entries are in the same order: a match's position leads
//! to its entry. Which letters were capitals is one bit each. Entries are only ever added at the end; one that changed
//! its name is marked as gone and added again. When a quarter is gone, everything is packed.
//!
//! It is in memory for as long as the PC runs, so every byte of an entry counts: with four million files each is 4 MB.
//! What only few files have (several names, a size that needs more room) is kept beside the entries.

use std::collections::{BinaryHeap, HashMap};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fast_common::query::{Candidate, Query, fold, fold_into};
use fast_common::search::{Item, Node, Sort};
use memchr::memmem::Finder;
use rayon::prelude::*;

const NONE: u32 = u32::MAX;
const HIDDEN_OR_SYSTEM: u32 = 2 | 4;
/// Seconds between 1601, where Windows starts to count, and 1970.
const EPOCH: u64 = 11_644_473_600;
const TICKS: u64 = 10_000_000;
/// Entries one thread looks through at a time.
const CHUNK: usize = 1 << 14;
/// Folders deeper than this are not walked: a damaged drive could have a folder inside itself.
const DEEPEST: usize = 512;

/// A file or folder as a drive describes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Record {
    pub id: u32,
    pub folder: bool,
    /// Its folder's number and its name there. A file can be in several places.
    pub names: Vec<(u32, String)>,
    pub size: u64,
    /// The bytes it takes on the disk.
    pub disk: u64,
    /// 100 ns since 1601.
    pub modified: u64,
    pub attributes: u32,
}

/// 24 bytes.
#[derive(Clone, Copy)]
struct Entry {
    /// NONE: gone.
    id: u32,
    parent: u32,
    /// Where the name starts. It ends at the next zero.
    name: u32,
    /// Seconds since 1970.
    modified: u32,
    /// Unless it is ODD.
    size: u32,
    /// The attributes, which need 24 bits, and those below.
    flags: u32,
}

const FOLDER: u32 = 1 << 24;
/// Not the file's first name: its size counts elsewhere.
const AGAIN: u32 = 1 << 25;
/// The same file has another name after this one, in `Index::next`.
const LINKED: u32 = 1 << 26;
/// So small that NTFS keeps it in its list of files: it takes no space of its own.
const INSIDE: u32 = 1 << 27;
/// It is larger than 4 GB, or takes another space on the disk than its size says, as compressed files do. Both numbers
/// are in `Index::odd`.
const ODD: u32 = 1 << 28;

/// For numbers that nobody can choose to do harm with: much faster than Rust's own.
#[derive(Default)]
struct Spread(u64);

impl Hasher for Spread {
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|b| self.write_u32(*b as u32));
    }
    fn write_u32(&mut self, number: u32) {
        let spread = (self.0 ^ number as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = spread ^ spread >> 32;
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

type Few<T> = HashMap<u32, T, BuildHasherDefault<Spread>>;

/// Makes room at the end of a list that grows slowly. By itself a list doubles, which is quick while a drive is read, but
/// later one new file would take as much memory as all others together.
fn spare(length: usize) -> usize {
    length / 32 + 1024
}

fn room<T>(list: &mut Vec<T>, more: usize) {
    if list.capacity() - list.len() < more {
        list.reserve_exact(more + spare(list.len()));
    }
}

impl Entry {
    fn attributes(&self) -> u32 {
        self.flags & (FOLDER - 1)
    }
    fn folder(&self) -> bool {
        self.flags & FOLDER != 0
    }
    fn again(&self) -> bool {
        self.flags & AGAIN != 0
    }
}

/// All names, folded, each with a zero behind it so that nothing is found across two of them.
#[derive(Default)]
struct Names {
    folded: String,
    /// A bit for each letter that was a capital one.
    capitals: Vec<u64>,
    /// Names that this doesn't bring back, like "Ärger", as they are.
    odd: Few<Box<str>>,
}

impl Names {
    fn push(&mut self, name: &str) -> u32 {
        let start = self.folded.len();
        // a zero ends a name, so it can't be in one
        let clean = name.contains('\0').then(|| name.replace('\0', "?"));
        let name = clean.as_deref().unwrap_or(name);
        fold_into(name, &mut self.folded);
        self.folded.push('\0');
        self.capitals.resize(self.folded.len().div_ceil(64), 0);
        let mut plain = true;
        for (i, (was, is)) in name.bytes().zip(&self.folded.as_bytes()[start..]).enumerate() {
            if was != *is {
                self.capitals[(start + i) / 64] |= 1 << ((start + i) % 64);
                plain &= was.is_ascii_uppercase();
            }
        }
        if !plain {
            self.odd.insert(start as u32, name.into());
        }
        start as u32
    }

    /// For so many more bytes.
    fn room(&mut self, more: usize) {
        if self.folded.capacity() - self.folded.len() < more {
            self.folded.reserve_exact(more + spare(self.folded.len()));
        }
        let bits = (self.folded.len() + more).div_ceil(64);
        let more = bits.saturating_sub(self.capitals.len());
        room(&mut self.capitals, more);
    }

    fn shrink(&mut self) {
        self.folded.shrink_to(self.folded.len() + spare(self.folded.len()));
        self.capitals.shrink_to(self.capitals.len() + spare(self.capitals.len()));
        self.odd.shrink_to_fit();
    }

    fn folded(&self, start: u32) -> &str {
        let rest = &self.folded.as_bytes()[start as usize..];
        let end = start as usize + memchr::memchr(0, rest).unwrap_or(rest.len());
        &self.folded[start as usize..end]
    }

    /// Adds a name as it was written to a text.
    fn write(&self, start: u32, out: &mut String) {
        if !self.odd.is_empty()
            && let Some(name) = self.odd.get(&start)
        {
            return out.push_str(name);
        }
        for (i, c) in self.folded(start).char_indices() {
            let at = start as usize + i;
            let capital = self.capitals[at / 64] >> (at % 64) & 1 == 1;
            out.push(if capital { c.to_ascii_uppercase() } else { c });
        }
    }

    /// Adds all names of another one, and says by how much they moved.
    fn append(&mut self, other: Names) -> u32 {
        while !self.folded.len().is_multiple_of(64) {
            self.folded.push('\0');
        }
        let by = self.folded.len() as u32;
        self.folded.push_str(&other.folded);
        self.capitals.extend(other.capitals);
        self.odd.extend(other.odd.into_iter().map(|(at, name)| (at + by, name)));
        by
    }
}

/// What is in a folder and below it.
#[derive(Clone, Copy, Default)]
struct Total {
    size: u64,
    disk: u64,
    files: u64,
}

impl Total {
    fn add(&mut self, other: Total) {
        self.size += other.size;
        self.disk += other.disk;
        self.files += other.files;
    }
}

/// The folders' numbers in order, and what is in each. Only few numbers are folders.
struct Totals {
    folders: Vec<u32>,
    totals: Vec<Total>,
}

impl Totals {
    fn of(&self, folder: u32) -> Total {
        self.folders.binary_search(&folder).map_or(Total::default(), |at| self.totals[at])
    }
}

pub struct Index {
    /// "C:"
    pub drive: String,
    root: u32,
    /// Files take space on the disk in pieces of this size.
    cluster: u64,
    /// It was read once. From now on it grows slowly.
    settled: bool,
    entries: Vec<Entry>,
    names: Names,
    /// The first entry of each number.
    first: Vec<u32>,
    /// From an entry to the same file's next name. Few files have several.
    next: Few<u32>,
    /// Size and space on the disk of the ODD ones, by the place of their name.
    odd: Few<(u64, u64)>,
    gone: usize,
    pub files: u64,
    pub folders: u64,
    totals: Mutex<Option<(Instant, Arc<Totals>)>>,
}

/// A match, and what it is sorted by.
pub struct Hit {
    entry: u32,
    pub key: u64,
}

pub struct Found {
    pub total: u64,
    pub hits: Vec<Hit>,
}

impl Index {
    pub fn new(drive: &str, root: u32, cluster: u64) -> Self {
        Index {
            drive: drive.into(),
            root,
            cluster,
            settled: false,
            entries: Vec::new(),
            names: Names::default(),
            first: Vec::new(),
            next: Few::default(),
            odd: Few::default(),
            gone: 0,
            files: 0,
            folders: 0,
            totals: Mutex::new(None),
        }
    }

    fn entry(&self, id: u32) -> Option<&Entry> {
        self.entries.get(*self.first.get(id as usize)? as usize)
    }

    fn name(&self, e: &Entry) -> String {
        let mut name = String::new();
        self.names.write(e.name, &mut name);
        name
    }

    fn folded(&self, e: &Entry) -> &str {
        self.names.folded(e.name)
    }

    fn size(&self, e: &Entry) -> u64 {
        if e.flags & ODD == 0 { e.size as u64 } else { self.odd.get(&e.name).map_or(0, |o| o.0) }
    }

    /// The bytes it takes on the disk.
    fn disk(&self, e: &Entry) -> u64 {
        match e.flags & (ODD | INSIDE) {
            0 => (e.size as u64).next_multiple_of(self.cluster),
            INSIDE => 0,
            _ => self.odd.get(&e.name).map_or(0, |o| o.1),
        }
    }

    /// Notes both sizes, and says how: the size and the flags of the entry with this name.
    fn note_sizes(&mut self, name: u32, size: u64, disk: u64) -> (u32, u32) {
        match u32::try_from(size) {
            Ok(small) if disk == 0 => (small, INSIDE),
            Ok(small) if disk == size.next_multiple_of(self.cluster) => (small, 0),
            _ => {
                self.odd.insert(name, (size, disk));
                (0, ODD)
            }
        }
    }

    /// The entries of a number, one per name.
    fn links(&self, id: u32) -> impl Iterator<Item = u32> + '_ {
        let first = self.first.get(id as usize).copied().unwrap_or(NONE);
        std::iter::successors((first != NONE).then_some(first), |at| {
            let more = self.entries[*at as usize].flags & LINKED != 0;
            more.then(|| self.next.get(at).copied()).flatten()
        })
    }

    /// Adds a file, or brings a known one up to date.
    pub fn put(&mut self, record: &Record) {
        let known: Vec<u32> = self.links(record.id).collect();
        let same = known.len() == record.names.len()
            && known.iter().zip(&record.names).all(|(at, (parent, name))| {
                let e = &self.entries[*at as usize];
                e.parent == *parent && e.folder() == record.folder && self.name(e) == *name
            });
        let modified = (record.modified / TICKS).saturating_sub(EPOCH).min(u32::MAX as u64) as u32;
        let flags = record.attributes & (FOLDER - 1) | if record.folder { FOLDER } else { 0 };
        if same {
            for at in known {
                let Entry { name, flags: before, .. } = self.entries[at as usize];
                if before & ODD != 0 {
                    self.odd.remove(&name);
                }
                let (size, how) = self.note_sizes(name, record.size, record.disk);
                let e = &mut self.entries[at as usize];
                (e.size, e.modified, e.flags) = (size, modified, flags | how | before & (AGAIN | LINKED));
            }
            return;
        }
        self.remove(record.id);
        // the top folder has a name too, "."
        if record.names.is_empty() {
            return;
        }
        let id = record.id as usize;
        if self.settled {
            let more = (id + 1).saturating_sub(self.first.len());
            room(&mut self.first, more);
            room(&mut self.entries, record.names.len());
            // small letters can be longer than capital ones, but not twice as long
            self.names.room(record.names.iter().map(|n| n.1.len() * 2 + 1).sum());
        }
        if self.first.len() <= id {
            self.first.resize(id + 1, NONE);
        }
        let mut before = NONE;
        for (parent, name) in &record.names {
            let at = self.entries.len() as u32;
            if self.names.folded.len() + name.len() + 1 > NONE as usize {
                return; // four billion letters: full
            }
            let name = self.names.push(name);
            let again = if before != NONE { AGAIN } else { 0 };
            let (size, how) = self.note_sizes(name, record.size, record.disk);
            self.entries.push(Entry {
                id: record.id,
                parent: *parent,
                name,
                modified,
                size,
                flags: flags | how | again,
            });
            self.link(record.id, before, at);
            before = at;
        }
        *(if record.folder { &mut self.folders } else { &mut self.files }) += 1;
    }

    /// An entry is the first of its number, or the next one after `before`.
    fn link(&mut self, id: u32, before: u32, at: u32) {
        if before == NONE {
            self.first[id as usize] = at;
        } else {
            self.entries[before as usize].flags |= LINKED;
            self.next.insert(before, at);
        }
    }

    /// Adds everything in another index of the same drive. No file may be in both.
    pub fn append(&mut self, other: Index) {
        if self.names.folded.len() + other.names.folded.len() + 64 > NONE as usize {
            return;
        }
        let (by, at) = (self.names.append(other.names), self.entries.len() as u32);
        if self.first.len() < other.first.len() {
            self.first.resize(other.first.len(), NONE);
        }
        for (i, e) in other.entries.iter().enumerate().filter(|(_, e)| e.id != NONE) {
            if !e.again() {
                self.first[e.id as usize] = at + i as u32;
            }
        }
        self.entries.extend(other.entries.into_iter().map(|e| Entry { name: e.name + by, ..e }));
        self.next.extend(other.next.into_iter().map(|(a, b)| (a + at, b + at)));
        self.odd.extend(other.odd.into_iter().map(|(name, sizes)| (name + by, sizes)));
        self.gone += other.gone;
        self.files += other.files;
        self.folders += other.folders;
    }

    pub fn remove(&mut self, id: u32) {
        let known: Vec<u32> = self.links(id).collect();
        let Some(first) = known.first() else { return };
        let folder = self.entries[*first as usize].folder();
        *(if folder { &mut self.folders } else { &mut self.files }) -= 1;
        for at in &known {
            let e = &mut self.entries[*at as usize];
            e.id = NONE;
            if e.flags & ODD != 0 {
                self.odd.remove(&e.name);
            }
            self.names.odd.remove(&e.name);
            self.next.remove(at);
        }
        self.first[id as usize] = NONE;
        self.gone += known.len();
    }

    /// Gives back memory: after the first reading, and when much was renamed or deleted.
    pub fn pack(&mut self, now: bool) {
        if !now && (self.gone < 20_000 || self.gone < self.entries.len() / 4) {
            return;
        }
        if self.gone > 0 {
            let old = std::mem::replace(self, Index::new(&self.drive, self.root, self.cluster));
            let count = old.entries.len() - old.gone;
            self.entries.reserve_exact(count + spare(count));
            self.names.room(old.names.folded.len());
            self.first.reserve_exact(old.first.len() + spare(old.first.len()));
            self.first.resize(old.first.len(), NONE);
            for id in 0..old.first.len() as u32 {
                let mut before = NONE;
                for at in old.links(id) {
                    let e = old.entries[at as usize];
                    let new = self.entries.len() as u32;
                    let name = self.names.push(&old.name(&e));
                    if let Some(sizes) = old.odd.get(&e.name) {
                        self.odd.insert(name, *sizes);
                    }
                    self.entries.push(Entry { name, flags: e.flags & !LINKED, ..e });
                    self.link(id, before, new);
                    before = new;
                }
            }
            (self.files, self.folders) = (old.files, old.folders);
        }
        self.settled = true;
        self.entries.shrink_to(self.entries.len() + spare(self.entries.len()));
        self.first.shrink_to(self.first.len() + spare(self.first.len()));
        self.names.shrink();
        self.next.shrink_to_fit();
        self.odd.shrink_to_fit();
    }

    /// The whole path, its names written by `name`. None for what NTFS keeps for itself, outside of any folder.
    fn path_with(&self, e: &Entry, name: impl Fn(&Entry, &mut String)) -> Option<String> {
        let mut parts = vec![*e];
        let mut parent = e.parent;
        while parent != self.root {
            if parts.len() > DEEPEST {
                return None;
            }
            let folder = self.entry(parent)?;
            parts.push(*folder);
            parent = folder.parent;
        }
        let mut path = String::with_capacity(120);
        path.push_str(&self.drive);
        for part in parts.iter().rev() {
            path.push('\\');
            name(part, &mut path);
        }
        Some(path)
    }

    fn folded_path(&self, e: &Entry) -> Option<String> {
        self.path_with(e, |e, out| out.push_str(self.folded(e)))
    }

    fn path(&self, e: &Entry) -> Option<String> {
        if e.id == self.root {
            Some(format!("{}\\", self.drive))
        } else {
            self.path_with(e, |e, out| self.names.write(e.name, out))
        }
    }

    /// Is something in the folder `parent` somewhere below this folder?
    fn below(&self, mut parent: u32, folder: u32) -> bool {
        for _ in 0..DEEPEST {
            if parent == folder {
                return true;
            }
            match self.entry(parent) {
                Some(p) if parent != self.root => parent = p.parent,
                _ => return false,
            }
        }
        false
    }

    /// The number of a folder, by its path.
    pub fn folder(&self, path: &str) -> Option<u32> {
        let path = fold(path);
        let rest = path.strip_prefix(&*fold(&self.drive))?;
        let parts: Vec<&str> = rest.split('\\').filter(|p| !p.is_empty()).collect();
        let Some(last) = parts.last() else { return Some(self.root) };
        // all folders with its name, and of them the one whose folders fit too
        let fits = |e: &Entry| {
            let mut e = e;
            for (i, part) in parts.iter().enumerate().rev() {
                if e.id == NONE || !e.folder() || self.folded(e) != *part {
                    return false;
                }
                if i == 0 {
                    return e.parent == self.root;
                }
                match self.entry(e.parent) {
                    Some(up) => e = up,
                    None => return false,
                }
            }
            false
        };
        let finder = Finder::new(last.as_bytes());
        self.chunks()
            .find_map_any(|(from, to)| self.named(&finder, from, to, |at| fits(&self.entries[at]).then_some(at)).pop())
            .map(|at| self.entries[at].id)
    }

    /// Files, folders and bytes below a folder.
    pub fn count(&self, folder: u32) -> (u64, u64, u64) {
        let part = |(from, to): (usize, usize)| {
            let (mut last, mut sum) = ((NONE, false), (0, 0, 0));
            for e in self.entries[from..to].iter().filter(|e| e.id != NONE && e.id != self.root) {
                if last.0 != e.parent {
                    last = (e.parent, self.below(e.parent, folder));
                }
                match (last.1, e.folder()) {
                    (false, _) => {}
                    (_, true) => sum.1 += 1,
                    _ => (sum.0, sum.2) = (sum.0 + 1, sum.2 + self.size(e)),
                }
            }
            sum
        };
        self.chunks().map(part).reduce(|| (0, 0, 0), |a, b| (a.0 + b.0, a.1 + b.1, a.2 + b.2))
    }

    /// The entries in parts for the threads: from, to.
    fn chunks(&self) -> impl ParallelIterator<Item = (usize, usize)> {
        let count = self.entries.len();
        (0..count.div_ceil(CHUNK)).into_par_iter().map(move |c| (c * CHUNK, ((c + 1) * CHUNK).min(count)))
    }

    /// The entry whose name is at this place of the text, which is at or after `at`. Mostly it is one of the next: takes
    /// larger and larger steps, and looks more closely only at the last one.
    fn entry_at(&self, place: usize, mut at: usize, to: usize) -> usize {
        let mut step = 1;
        while at + step < to && self.entries[at + step].name as usize <= place {
            at += step;
            step *= 2;
        }
        let end = (at + step).min(to);
        at + self.entries[at..end].partition_point(|e| e.name as usize <= place) - 1
    }

    /// Looks for a text in the names of some entries, and asks `check` about each entry that has it.
    fn named<T>(&self, finder: &Finder, from: usize, to: usize, mut check: impl FnMut(usize) -> Option<T>) -> Vec<T> {
        let start = |at: usize| self.entries.get(at).map_or(self.names.folded.len(), |e| e.name as usize);
        let text = self.names.folded.as_bytes();
        let (mut position, end, mut at, mut found) = (start(from), start(to), from, Vec::new());
        while let Some(offset) = finder.find(&text[position..end]) {
            let place = position + offset;
            // the entry this position is in
            at = self.entry_at(place, at, to);
            found.extend(check(at));
            at += 1;
            if at >= to {
                break;
            }
            position = start(at);
        }
        found
    }

    /// Finds all matches and keeps the `limit` best.
    pub fn search(&self, query: &Query, folder: Option<u32>, sort: Sort, descending: bool, limit: usize) -> Found {
        let needle = query.needle();
        let finder = needle.as_ref().map(|n| Finder::new(n.as_bytes()));
        // `last`: the folder looked at before, and if it counts. Files of one folder mostly stand together.
        let check = |at: usize, last: &mut (u32, bool)| {
            let e = &self.entries[at];
            if e.id == NONE || e.id == self.root {
                return None;
            }
            let name = self.folded(e);
            let modified = (e.modified as u64 + EPOCH) * TICKS;
            let size = self.size(e);
            let candidate = Candidate { name, folder: e.folder(), size, modified };
            if !query.matches(&candidate, || self.folded_path(e)) {
                return None;
            }
            if last.0 != e.parent {
                *last = (e.parent, self.below(e.parent, folder.unwrap_or(self.root)));
            }
            if !last.1 {
                return None;
            }
            let key = match sort {
                Sort::Rank => {
                    let quiet = if e.flags & HIDDEN_OR_SYSTEM != 0 { 5000 } else { 0 };
                    (query.rank(name) + quiet) as u64
                }
                Sort::Size => size,
                Sort::Modified => e.modified as u64,
                Sort::Name | Sort::Path => 0,
            };
            Some(Hit { entry: at as u32, key })
        };
        let compare = |a: &Hit, b: &Hit| self.compare(a, self, b, sort, descending);
        let best = |hits: &mut Vec<Hit>| {
            if hits.len() > limit {
                hits.select_nth_unstable_by(limit, compare);
                hits.truncate(limit);
            }
        };
        // every thread keeps only its best ones
        let (total, mut hits) = self
            .chunks()
            .map(|(from, to)| {
                let mut last = (NONE, false);
                let mut hits: Vec<Hit> = match &finder {
                    Some(finder) => self.named(finder, from, to, |at| check(at, &mut last)),
                    None => (from..to).filter_map(|at| check(at, &mut last)).collect(),
                };
                let total = hits.len() as u64;
                best(&mut hits);
                (total, hits)
            })
            .reduce(
                || (0, Vec::new()),
                |mut a, mut b| {
                    a.0 += b.0;
                    a.1.append(&mut b.1);
                    best(&mut a.1);
                    a
                },
            );
        hits.par_sort_unstable_by(compare);
        Found { total, hits }
    }

    /// The order of two matches, which may be on different drives.
    pub fn compare(&self, a: &Hit, other: &Index, b: &Hit, sort: Sort, descending: bool) -> std::cmp::Ordering {
        let (x, y) = (&self.entries[a.entry as usize], &other.entries[b.entry as usize]);
        let names = || self.folded(x).cmp(other.folded(y));
        let order = match sort {
            Sort::Path => self.folded_path(x).cmp(&other.folded_path(y)),
            _ => a.key.cmp(&b.key).then_with(names),
        };
        let order = if descending { order.reverse() } else { order };
        // never equal: a list must not jump around
        order.then_with(|| (&self.drive, a.entry).cmp(&(&other.drive, b.entry)))
    }

    pub fn item(&self, hit: &Hit) -> Option<Item> {
        let e = &self.entries[hit.entry as usize];
        Some(Item {
            path: self.path(e)?,
            folder: e.folder(),
            size: if e.folder() { 0 } else { self.size(e) },
            modified: (e.modified as u64 + EPOCH) * TICKS,
            attributes: e.attributes(),
        })
    }

    // ---- sizes of folders ----

    /// Adding up takes some milliseconds, so the result is used for a few seconds.
    fn totals(&self) -> Arc<Totals> {
        let mut kept = self.totals.lock().unwrap();
        if let Some((made, totals)) = &*kept
            && made.elapsed() < Duration::from_secs(3)
        {
            return totals.clone();
        }
        let is_folder = |e: &&Entry| e.id != NONE && e.folder() && !e.again();
        let mut folders = Vec::with_capacity(self.folders as usize);
        folders.extend(self.entries.iter().filter(is_folder).map(|e| e.id));
        folders.sort_unstable();
        // where each folder is in that list, plus one, by its number: only needed while adding up
        let mut place = vec![0u32; self.first.len()];
        for (at, id) in folders.iter().enumerate() {
            place[*id as usize] = at as u32 + 1;
        }
        let at = |id: u32| place.get(id as usize).and_then(|p| (*p as usize).checked_sub(1));
        let mut own = vec![Total::default(); folders.len()];
        for e in self.entries.iter().filter(|e| e.id != NONE && !e.folder() && !e.again()) {
            if let Some(at) = at(e.parent) {
                own[at].add(Total { size: self.size(e), disk: self.disk(e), files: 1 });
            }
        }
        let mut totals = own.clone();
        for e in self.entries.iter().filter(is_folder).filter(|e| e.id != self.root) {
            let Some(own) = at(e.id).map(|at| own[at]).filter(|own| own.files > 0) else { continue };
            let mut parent = e.parent;
            for _ in 0..DEEPEST {
                let Some(at) = at(parent) else { break };
                totals[at].add(own);
                match self.entry(parent) {
                    Some(up) if parent != self.root => parent = up.parent,
                    _ => break,
                }
            }
        }
        let totals = Arc::new(Totals { folders, totals });
        *kept = Some((Instant::now(), totals.clone()));
        totals
    }

    /// Lets go of what `totals` keeps, once nobody asks anymore.
    pub fn forget_totals(&self) {
        let mut kept = self.totals.lock().unwrap();
        if kept.as_ref().is_some_and(|k| k.0.elapsed() > Duration::from_secs(10)) {
            *kept = None;
        }
    }

    /// The folders in a folder, and how much is in them.
    pub fn sizes(&self, folder: u32) -> Vec<(String, u64)> {
        let totals = self.totals();
        let inside = |e: &&Entry| e.id != NONE && e.folder() && e.parent == folder && e.id != self.root;
        let named = |e: &Entry| (self.name(e), totals.of(e.id).size);
        self.entries.par_iter().with_min_len(CHUNK).filter(inside).map(named).collect()
    }

    /// What fills a folder: always the largest folder known so far is opened next, until there are `limit` entries.
    /// `allowed` says if a folder's contents may be shown.
    pub fn tree(&self, folder: u32, limit: usize, allowed: impl Fn(&str) -> bool) -> Option<Node> {
        let totals = self.totals();
        // the entries sorted by the folder they are in
        let mut inside: Vec<(u32, u32)> = self
            .entries
            .par_iter()
            .enumerate()
            .with_min_len(CHUNK)
            .filter(|(_, e)| e.id != NONE && !e.again() && e.id != self.root)
            .map(|(at, e)| (e.parent, at as u32))
            .collect();
        inside.par_sort_unstable();
        let disk = |e: &Entry| if e.folder() { totals.of(e.id).disk } else { self.disk(e) };

        let top = self.entry(folder)?;
        let path = self.path(top)?;
        // every node knows its parent's place in this list, so children come after their parents
        let mut nodes = vec![(0usize, 0usize, *top)];
        let whole = totals.of(folder).disk;
        let mut open = BinaryHeap::from([(whole, 0usize)]);
        let smallest = whole / 50_000;
        while let Some((_, at)) = open.pop() {
            let (_, depth, e) = nodes[at];
            if nodes.len() >= limit || depth > 100 {
                break;
            }
            if !allowed(&if at == 0 { path.clone() } else { self.path(&e)? }) {
                continue;
            }
            let from = inside.partition_point(|i| i.0 < e.id);
            let mut children: Vec<Entry> =
                inside[from..].iter().take_while(|i| i.0 == e.id).map(|i| self.entries[i.1 as usize]).collect();
            children.retain(|c| disk(c) > smallest);
            children.sort_unstable_by_key(|c| std::cmp::Reverse(disk(c)));
            children.truncate(limit - nodes.len());
            for child in children {
                if child.folder() {
                    open.push((disk(&child), nodes.len()));
                }
                nodes.push((at, depth + 1, child));
            }
        }
        let mut built: Vec<Node> = nodes
            .iter()
            .map(|(_, _, e)| Node {
                name: self.name(e),
                folder: e.folder(),
                size: disk(e),
                files: if e.folder() { totals.of(e.id).files } else { 1 },
                children: Vec::new(),
            })
            .collect();
        for at in (1..built.len()).rev() {
            let mut node = built.pop()?;
            node.children.reverse(); // they were added last one first
            built[nodes[at].0].children.push(node);
        }
        let mut node = built.pop()?;
        node.children.reverse();
        node.name = path;
        Some(node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(id: u32, parent: u32, name: &str, size: u64) -> Record {
        let names = vec![(parent, name.to_string())];
        Record { id, folder: false, names, size, disk: size.next_multiple_of(4096), modified: 0, attributes: 0x20 }
    }
    fn folder(id: u32, parent: u32, name: &str) -> Record {
        Record { folder: true, disk: 0, size: 0, attributes: 0x10, ..file(id, parent, name, 0) }
    }

    fn sample() -> Index {
        let mut i = Index::new("C:", 5, 4096);
        for r in [
            folder(5, 5, "."),
            folder(30, 5, "Users"),
            folder(31, 30, "Me"),
            file(32, 31, "Holiday in Rome.jpg", 5000),
            file(33, 31, "rome.txt", 10),
            file(34, 5, "chrome.exe", 100_000),
            folder(35, 5, "Rome"),
            file(36, 9, "lost rome", 1), // in none of our folders
        ] {
            i.put(&r);
        }
        i
    }

    fn paths(i: &Index, query: &str, folder: Option<&str>, sort: Sort, limit: usize) -> Vec<String> {
        let folder = folder.map(|f| i.folder(f).unwrap());
        let found = i.search(&Query::parse(query), folder, sort, false, limit);
        found.hits.iter().map(|h| i.item(h).unwrap().path).collect()
    }

    #[test]
    fn counting() {
        let mut i = sample();
        let count = |i: &Index, path: &str| i.count(i.folder(path).unwrap());
        assert_eq!(count(&i, "C:\\"), (3, 3, 105_010)); // without the lost one and the drive itself
        assert_eq!((count(&i, "C:\\users"), count(&i, "C:\\Rome")), ((2, 1, 5010), (0, 0, 0)));
        // a second name in another folder counts there too
        i.put(&Record { names: vec![(31, "rome.txt".into()), (35, "again.txt".into())], ..file(33, 31, "", 10) });
        assert_eq!((count(&i, "C:\\Rome"), count(&i, "C:\\Users").0), ((1, 0, 10), 2));
        i.remove(32);
        assert_eq!(count(&i, "C:\\Users"), (1, 1, 10));
    }

    #[test]
    fn searching() {
        let i = sample();
        let all = ["C:\\Rome", "C:\\Users\\Me\\rome.txt", "C:\\Users\\Me\\Holiday in Rome.jpg", "C:\\chrome.exe"];
        assert_eq!(paths(&i, "ROME", None, Sort::Rank, 10), all);
        assert_eq!(paths(&i, "rome", None, Sort::Rank, 2), all[..2]);
        assert_eq!(i.search(&Query::parse("rome"), None, Sort::Rank, false, 1).total, 4);
        assert_eq!(paths(&i, "rome", Some("c:\\users"), Sort::Name, 10), [all[2], all[1]]);
        assert_eq!(paths(&i, "users\\ jpg", None, Sort::Name, 10), [all[2]]);
        assert_eq!(paths(&i, "file:", None, Sort::Size, 10), [all[1], all[2], all[3]]);
        assert_eq!(paths(&i, "*.txt", None, Sort::Path, 10), [all[1]]);
        assert!(i.folder("C:\\Users\\You").is_none() && i.folder("D:\\").is_none());
    }

    #[test]
    fn changes() {
        let mut i = sample();
        i.put(&file(33, 35, "Paris.txt", 20)); // moved and renamed
        assert_eq!(paths(&i, "paris", None, Sort::Rank, 9), ["C:\\Rome\\Paris.txt"]);
        i.put(&folder(35, 5, "France")); // what is in a renamed folder moves with it
        assert_eq!(paths(&i, "paris", None, Sort::Rank, 9), ["C:\\France\\Paris.txt"]);
        i.remove(34);
        i.remove(34);
        assert!(paths(&i, "chrome", None, Sort::Rank, 9).is_empty());
        assert_eq!((i.files, i.folders), (3, 4));
        i.pack(true);
        assert_eq!(i.gone, 0);
        assert_eq!(paths(&i, "paris", None, Sort::Rank, 9), ["C:\\France\\Paris.txt"]);
        assert_eq!((i.files, i.folders), (3, 4));
        i.put(&file(34, 5, "new.txt", 1));
        assert_eq!(paths(&i, "new", None, Sort::Rank, 9), ["C:\\new.txt"]);
    }

    /// Read in parts, as a whole drive is.
    #[test]
    fn in_parts() {
        let (mut whole, mut parts) = (Index::new("C:", 5, 4096), Index::new("C:", 5, 4096));
        let mut records = vec![folder(5, 5, "."), folder(30, 5, "ÄRGER und Straße İ"), folder(31, 30, "DOCS")];
        records.extend(
            (0..300).map(|n| file(100 + n, 30 + n % 2, &format!("Bild {n} ÜBER Ab{}", "X".repeat(n as usize % 9)), 5)),
        );
        let twins = vec![(30, "Twin A".to_string()), (31, "Twin B".to_string()), (5, "nul\0l".to_string())];
        records.push(Record { names: twins, ..file(90, 0, "", 7) });
        records.iter().for_each(|r| whole.put(r));
        for some in records.chunks(37) {
            let mut part = Index::new("C:", 5, 4096);
            some.iter().for_each(|r| part.put(r));
            parts.append(part);
        }
        for i in [&mut whole, &mut parts] {
            i.put(&file(100, 31, "Moved.TXT", 9));
            i.remove(101);
        }
        let all = |i: &Index| paths(i, "size:<99", None, Sort::Path, 999);
        let expected = all(&whole);
        assert_eq!(expected.len(), 299 + 3);
        assert!(expected.contains(&"C:\\ÄRGER und Straße İ\\DOCS\\Moved.TXT".to_string()));
        assert!(expected.contains(&"C:\\nul?l".to_string()));
        assert_eq!(all(&parts), expected);
        parts.pack(true);
        assert_eq!(all(&parts), expected);
        assert_eq!((parts.files, parts.folders), (whole.files, whole.folders));
        assert_eq!(parts.folder("c:\\ärger UND straße İ\\docs"), Some(31));
        assert!(parts.folder("c:\\docs").is_none() && parts.folder("c:\\moved.txt").is_none());
        parts.put(&file(90, 5, "Alone", 7));
        assert_eq!(paths(&parts, "twin", None, Sort::Name, 9).len(), 0);
    }

    #[test]
    fn a_file_in_two_places() {
        let mut i = sample();
        let names = vec![(31, "twin a".to_string()), (35, "twin b".to_string())];
        i.put(&Record { names, ..file(40, 31, "", 7000) });
        assert_eq!(paths(&i, "twin", None, Sort::Name, 9), ["C:\\Users\\Me\\twin a", "C:\\Rome\\twin b"]);
        // its size counts once
        assert_eq!(i.sizes(5), [("Users".to_string(), 12_010), ("Rome".to_string(), 0)]);
        i.pack(true);
        i.put(&file(40, 35, "twin b", 7000));
        assert_eq!(paths(&i, "twin", None, Sort::Name, 9), ["C:\\Rome\\twin b"]);
    }

    #[test]
    fn what_fills_it() {
        let i = sample();
        let tree = i.tree(5, 100, |_| true).unwrap();
        assert_eq!((tree.name.as_str(), tree.files), ("C:\\", 3));
        let names: Vec<_> = tree.children.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["chrome.exe", "Users"]);
        let me = &tree.children[1].children[0];
        assert_eq!((me.name.as_str(), me.size, me.children.len()), ("Me", 8192 + 4096, 2));
        assert_eq!(me.children[0].name, "Holiday in Rome.jpg");
        // a folder the user may not look into shows its size, and nothing else
        let closed = i.tree(5, 100, |p| p != "C:\\Users\\Me").unwrap();
        let me = &closed.children[1].children[0];
        assert!(me.size > 0 && me.children.is_empty());
        assert_eq!(i.tree(5, 2, |_| true).unwrap().children.len(), 1);
    }

    /// Against looking at every name one by one, over enough files for many threads.
    #[test]
    fn finds_what_a_simple_search_finds() {
        let mut i = Index::new("D:", 5, 4096);
        i.put(&folder(5, 5, "."));
        let name = |n: u32| {
            format!("{:x}-Bild {}.{}", n.wrapping_mul(2_654_435_761), n, ["jpg", "txt", "Ärger"][n as usize % 3])
        };
        let count = 60_000;
        (0..count).for_each(|n| i.put(&file(100 + n, 5, &name(n), n as u64)));
        for n in (0..count).step_by(7) {
            i.remove(100 + n);
        }
        for query in ["a", "bild 12", "ff jpg", "*.ärger", "size:<100", "zzz", "9.txt"] {
            let q = Query::parse(query);
            let simple = (0..count).filter(|n| n % 7 != 0).filter(|n| {
                let name = fold(&name(*n));
                let modified = EPOCH * TICKS;
                q.matches(&Candidate { name: &name, folder: false, size: *n as u64, modified }, || None)
            });
            assert_eq!(i.search(&q, None, Sort::Rank, false, 10).total, simple.count() as u64, "{query}");
        }
    }

    /// Sizes that don't fit into an entry come through every change, and leave nothing behind.
    #[test]
    fn odd_sizes() {
        let mut i = sample();
        let sizes = [(40, 5 << 30, 5 << 30), (41, 100_000, 8192), (42, 300, 0), (43, 9, 4096), (44, 0, 0)];
        let record = |(id, size, disk): (u32, u64, u64)| Record { disk, ..file(id, 35, &format!("n{id}"), size) };
        sizes.iter().for_each(|s| i.put(&record(*s)));
        let mut other = Index::new("C:", 5, 4096);
        other.put(&record((50, 6 << 30, 512)));
        i.append(other);
        let look = |i: &Index| {
            let of = |id| i.entry(id).map(|e| (id, i.size(e), i.disk(e))).unwrap();
            assert_eq!(sizes.map(|s| of(s.0)), sizes);
            assert_eq!(of(50), (50, 6 << 30, 512));
            let total = i.totals().of(35);
            assert_eq!((total.size, total.disk), ((11 << 30) + 100_309, (5 << 30) + 8192 + 4096 + 512));
        };
        look(&i);
        i.remove(32);
        i.pack(true);
        assert_eq!(i.gone, 0);
        look(&i);
        assert_eq!(i.odd.len(), 3);
        // it became an ordinary one, with the same name and with another one
        i.put(&record((40, 10, 4096)));
        i.remove(41);
        i.put(&Record { names: vec![(5, "other".into())], ..record((50, 1, 4096)) });
        assert!(i.odd.is_empty());
    }

    /// One more file must not take as much memory as all others together.
    #[test]
    fn grows_slowly() {
        let mut i = Index::new("C:", 5, 4096);
        (10..60_000).for_each(|n| i.put(&file(n, 5, &format!("Some file {n}.txt"), 1)));
        i.pack(true);
        (60_000..70_000).for_each(|n| i.put(&file(n, 5, &format!("Some file {n}.txt"), 1)));
        for (len, room) in [
            (i.entries.len(), i.entries.capacity()),
            (i.first.len(), i.first.capacity()),
            (i.names.folded.len(), i.names.folded.capacity()),
            (i.names.capitals.len(), i.names.capitals.capacity()),
        ] {
            assert!(room < len + len / 16 + 3000, "{len} in {room}");
        }
    }
}
