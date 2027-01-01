//! Archives that open like folders. A place inside one is an ordinary path, `C:\x\photos.zip\2024`, so that the address,
//! going back and sorting need to know nothing about it. Reading only: `pack.rs` makes and changes archives.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use fast_common::query::fold;
use fast_common::{shell, text};
use rayon::prelude::*;
use zip::ZipArchive;
use zip::read::ZipArchiveMetadata;

use crate::listing::{HIDDEN, Item};

/// Set in `Item::attributes` of what is in an archive. Windows has no such attribute.
pub const INSIDE: u32 = 1 << 31;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Zip,
    SevenZ,
    Rar,
    Cab,
    Lzh,
    Tar(Squeezed),
    /// One file that was made smaller, such as `notes.txt.gz`.
    One(Squeezed),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Squeezed {
    No,
    Gz,
    Bz2,
    Xz,
    Lzma,
    Zst,
    Lz4,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fail {
    /// It needs a password. True: the one there is does not fit.
    Password(bool),
    Stopped,
    Other(String),
}

pub type Res<T> = Result<T, Fail>;

impl From<String> for Fail {
    fn from(text: String) -> Self {
        Fail::Other(text)
    }
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::Password(false) => f.write_str("It has a password."),
            Fail::Password(true) => f.write_str("This password does not fit."),
            Fail::Stopped => f.write_str("Stopped."),
            Fail::Other(text) => f.write_str(text),
        }
    }
}

/// What went wrong with a file, in front of what Windows or a decoder says.
pub fn say<E: std::fmt::Display>(path: &Path) -> impl Fn(E) -> Fail + '_ {
    move |e| Fail::Other(format!("{}: {e}", path.file_name().unwrap_or(path.as_os_str()).to_string_lossy()))
}

/// What a file with this name is, by its extension.
pub fn kind(name: &str) -> Option<Kind> {
    use Squeezed::*;
    let name = name.to_ascii_lowercase();
    // the first piece of an archive that was cut up
    let name = name.strip_suffix(".001").unwrap_or(&name);
    let (stem, extension) = name.rsplit_once('.')?;
    let one = |s| if stem.ends_with(".tar") { Kind::Tar(s) } else { Kind::One(s) };
    Some(match extension {
        "zip" | "cbz" | "zipx" | "jar" | "war" | "apk" | "xpi" | "whl" | "nupkg" | "vsix" | "epub" | "docx"
        | "xlsx" | "pptx" | "odt" | "ods" | "odp" => Kind::Zip,
        "7z" | "cb7" => Kind::SevenZ,
        "rar" | "cbr" => Kind::Rar,
        "cab" => Kind::Cab,
        "lzh" | "lha" => Kind::Lzh,
        "tar" | "cbt" => Kind::Tar(No),
        "tgz" => Kind::Tar(Gz),
        "tbz" | "tbz2" => Kind::Tar(Bz2),
        "txz" => Kind::Tar(Xz),
        "tzst" => Kind::Tar(Zst),
        "tlz" => Kind::Tar(Lzma),
        "gz" => one(Gz),
        "bz2" => one(Bz2),
        "xz" => one(Xz),
        "lzma" => one(Lzma),
        "zst" => one(Zst),
        "lz4" => one(Lz4),
        _ => return None,
    })
}

/// Does a double click look inside? Documents and programs that happen to be archives open as what they are.
pub fn opens(name: &str) -> bool {
    const OTHERS: &str = " jar war apk xpi whl nupkg vsix epub docx xlsx pptx odt ods odp ";
    let extension = name.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_ascii_lowercase());
    kind(name).is_some() && !OTHERS.contains(&format!(" {extension} "))
}

/// The archive a path leads into, and the way inside it ("" at its top). None for ordinary paths.
pub fn split(path: &Path) -> Option<(PathBuf, String)> {
    let mut whole = PathBuf::new();
    let mut parts = path.components();
    while let Some(part) = parts.next() {
        whole.push(part);
        // only names that look like it are looked up on the disk
        if let Component::Normal(name) = part
            && kind(&name.to_string_lossy()).is_some()
            && whole.is_file()
        {
            let inside: Vec<_> = parts.map(|p| p.as_os_str().to_string_lossy()).collect();
            return Some((whole, inside.join("\\")));
        }
    }
    None
}

/// Is this folder an archive, or one in an archive? An archive that is only a file in its folder is one too: whoever asks
/// about a file, and not about where to go, wants `is_entry`.
pub fn is_inside(path: &Path) -> bool {
    split(path).is_some()
}

/// Is this something in an archive? The archive itself is not: that is a file like any other.
pub fn is_entry(path: &Path) -> bool {
    split(path).is_some_and(|s| !s.1.is_empty())
}

/// Is this a place whose files can be changed? Only ZIP archives are.
pub fn can_change(archive: &Path) -> bool {
    let name = archive.to_string_lossy();
    kind(&name) == Some(Kind::Zip) && !name.ends_with(".001") && !is_copy(archive)
}

/// Taken out of another archive, only to look into it: nothing may be saved next to it.
pub fn is_copy(archive: &Path) -> bool {
    archive.starts_with(fast_common::shell::copies_folder())
}

// ---- work that takes a while ----

/// Counts up when the user wants everything to stop.
static STOPS: AtomicU32 = AtomicU32::new(0);

pub fn stop_all() {
    STOPS.fetch_add(1, Relaxed);
}

/// How far something is, and whether it should go on.
pub struct Job {
    began: u32,
    total: AtomicU64,
    done: AtomicU64,
    said: AtomicU32,
    say: Box<dyn Fn(u32) + Send + Sync>,
}

impl Job {
    pub fn new(say: impl Fn(u32) + Send + Sync + 'static) -> Arc<Job> {
        let began = STOPS.load(Relaxed);
        Arc::new(Job { began, total: 1.into(), done: 0.into(), said: u32::MAX.into(), say: Box::new(say) })
    }

    #[cfg(test)]
    pub fn silent() -> Arc<Job> {
        Job::new(|_| ())
    }

    pub fn expect(&self, total: u64) {
        self.total.store(total.max(1), Relaxed);
    }

    pub fn stopped(&self) -> bool {
        STOPS.load(Relaxed) != self.began
    }

    /// Fails when the user wants it to stop, which every decoder passes on.
    pub fn step(&self, bytes: u64) -> io::Result<()> {
        if self.stopped() {
            return Err(io::Error::other("Stopped."));
        }
        let done = self.done.fetch_add(bytes, Relaxed) + bytes;
        let percent = (done as u128 * 100 / self.total.load(Relaxed) as u128).min(100) as u32;
        if self.said.swap(percent, Relaxed) != percent {
            (self.say)(percent);
        }
        Ok(())
    }
}

/// Everything from a reader into a writer.
pub fn pour(from: &mut dyn Read, to: &mut dyn Write) -> io::Result<u64> {
    thread_local!(static BUFFER: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(vec![0; 256 << 10]));
    BUFFER.with_borrow_mut(|buffer| {
        let mut all = 0;
        loop {
            match from.read(buffer) {
                Ok(0) => return Ok(all),
                Ok(count) => {
                    to.write_all(&buffer[..count])?;
                    all += count as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    })
}

// ---- the file itself ----

/// An archive's file, or its pieces one after the other (`a.7z.001`, `a.7z.002`, …).
pub struct Source {
    pieces: Vec<(File, u64)>,
    at: u64,
}

impl Source {
    pub fn open(path: &Path) -> io::Result<Source> {
        let mut paths = vec![path.to_path_buf()];
        if let Some(stem) = path.to_string_lossy().strip_suffix(".001") {
            paths.extend((2..1000).map(|n| PathBuf::from(format!("{stem}.{n:03}"))).take_while(|p| p.is_file()));
        }
        let open = |p: PathBuf| {
            let file = File::open(p)?;
            let size = file.metadata()?.len();
            Ok((file, size))
        };
        Ok(Source { pieces: paths.into_iter().map(open).collect::<io::Result<_>>()?, at: 0 })
    }

    pub fn size(&self) -> u64 {
        self.pieces.iter().map(|p| p.1).sum()
    }
}

impl Read for Source {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        use std::os::windows::fs::FileExt;
        let mut start = 0;
        for (file, size) in &self.pieces {
            if self.at < start + size {
                let most = (start + size - self.at).min(buffer.len() as u64) as usize;
                let count = file.seek_read(&mut buffer[..most], self.at - start)?;
                self.at += count as u64;
                return Ok(count);
            }
            start += size;
        }
        Ok(0)
    }
}

impl Seek for Source {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => self.size().checked_add_signed(by),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

type File_ = BufReader<Source>;

fn file(path: &Path) -> Res<File_> {
    Ok(BufReader::with_capacity(64 << 10, Source::open(path).map_err(say(path))?))
}

/// Zstandard: any number of frames after each other, as several cores write them.
struct Zst<R: Read> {
    source: Option<R>,
    now: Option<Box<Frame<R>>>,
}

/// One frame, whose first four bytes were read already.
type Frame<R> = ruzstd::decoding::StreamingDecoder<io::Chain<io::Cursor<[u8; 4]>, R>, ruzstd::decoding::FrameDecoder>;

impl<R: Read> Read for Zst<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            if let Some(decoder) = &mut self.now {
                let count = decoder.read(buffer)?;
                if count > 0 || buffer.is_empty() {
                    return Ok(count);
                }
                self.source = self.now.take().map(|d| d.into_inner().into_inner().1);
            }
            let Some(mut source) = self.source.take() else { return Ok(0) };
            let mut head = Vec::new();
            (&mut source).take(4).read_to_end(&mut head)?;
            let Ok(head) = <[u8; 4]>::try_from(head) else { return Ok(0) };
            if (0x184d_2a50..=0x184d_2a5f).contains(&u32::from_le_bytes(head)) {
                // a frame with notes, to be jumped over
                let mut length = [0; 4];
                source.read_exact(&mut length)?;
                io::copy(&mut (&mut source).take(u32::from_le_bytes(length) as u64), &mut io::sink())?;
                self.source = Some(source);
                continue;
            }
            let mut decoder = ruzstd::decoding::FrameDecoder::new();
            decoder.set_max_window_size(1 << 31);
            let frame =
                ruzstd::decoding::StreamingDecoder::new_with_decoder(io::Cursor::new(head).chain(source), decoder);
            self.now = Some(Box::new(frame.map_err(|e| io::Error::other(e.to_string()))?));
        }
    }
}

fn unsqueezed(path: &Path, how: Squeezed) -> Res<Box<dyn Read>> {
    let mut source = file(path)?;
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get() as u32);
    Ok(match how {
        Squeezed::No => Box::new(source),
        Squeezed::Gz => Box::new(flate2::bufread::MultiGzDecoder::new(source)),
        Squeezed::Bz2 => Box::new(bzip2::bufread::MultiBzDecoder::new(source)),
        Squeezed::Lzma => Box::new(lzma_rust2::LzmaReader::new_mem_limit(source, u32::MAX, None).map_err(say(path))?),
        Squeezed::Xz => {
            let size = source.get_ref().size();
            // whole blocks are held in memory: only when there are many small ones
            let blocks = lzma_rust2::XzReaderMt::new(file(path)?, true, threads.min(16));
            match blocks {
                Ok(many) if many.block_count() > 1 && size / (many.block_count() as u64) < 24 << 20 => Box::new(many),
                _ => {
                    source.rewind().map_err(say(path))?;
                    Box::new(lzma_rust2::XzReader::new(source, true))
                }
            }
        }
        Squeezed::Zst => Box::new(Zst { source: Some(source), now: None }),
        Squeezed::Lz4 => Box::new(lz4_flex::frame::FrameDecoder::new(source)),
    })
}

// ---- what is in it ----

#[derive(Clone, Debug, Default)]
pub struct Entry {
    /// The whole way in the archive, with `\` and without anything Windows does not allow in names.
    pub name: String,
    pub folder: bool,
    pub size: Option<u64>,
    pub packed: Option<u64>,
    /// 100 ns since 1601; 0 if unknown.
    pub modified: u64,
    pub attributes: u32,
    /// Its number in the archive. None for a folder that is only part of a name.
    pub at: Option<usize>,
    pub locked: bool,
}

pub struct Archive {
    pub path: PathBuf,
    pub kind: Kind,
    /// Its size and time: a changed file is read again.
    stamp: (u64, u64),
    pub entries: Vec<Entry>,
    /// What is in each folder, by its folded name.
    inside: HashMap<String, Vec<u32>>,
    /// Every entry by its folded name.
    by_name: HashMap<String, u32>,
    zip: Option<Arc<ZipArchiveMetadata>>,
}

fn stamp(path: &Path) -> Res<(u64, u64)> {
    use std::os::windows::fs::MetadataExt;
    let meta = std::fs::metadata(path).map_err(say(path))?;
    Ok((meta.len(), meta.last_write_time()))
}

const EPOCH: u64 = 116_444_736_000_000_000;

fn ticks(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |t| EPOCH + (t.as_nanos() / 100) as u64)
}

fn time(ticks: u64) -> Option<SystemTime> {
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_nanos(ticks.checked_sub(EPOCH)?.checked_mul(100)?))
}

/// The clock on the wall, which is what most archives keep.
fn local(year: i32, rest: [u8; 5]) -> u64 {
    let [month, day, hour, minute, second] = rest.map(u16::from);
    text::from_local([year as u16, month, day, hour, minute, second]).map_or(0, ticks)
}

/// One part of a name as Windows allows it.
fn part(name: &str) -> String {
    let allowed = |c: char| if c < ' ' || "<>:\"|?*".contains(c) { '_' } else { c };
    let mut name: String = name.chars().map(allowed).collect();
    // ".." would lead out, and Windows drops dots and spaces at the end
    if name.ends_with(['.', ' ']) {
        name.pop();
        name.push('_');
    }
    if crate::ops::bad_name(&name).is_some() { format!("_{name}") } else { name }
}

const DEEP: usize = 200;

/// A name from an archive without anything that leads out of it.
fn clean(name: &str) -> String {
    let mut parts: Vec<String> = name.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".").map(part).collect();
    if parts.len() > DEEP {
        // nobody has folders this deep: it was made to bring programs down
        parts.drain(DEEP - 1..parts.len() - 1);
    }
    parts.join("\\")
}

fn parent(name: &str) -> &str {
    name.rsplit_once('\\').map_or("", |n| n.0)
}

pub fn last(name: &str) -> &str {
    name.rsplit_once('\\').map_or(name, |n| n.1)
}

/// Builds the tree. The last file of a name counts: that is how archives are added to.
struct Tree {
    entries: Vec<Entry>,
    by_name: HashMap<String, u32>,
}

impl Tree {
    /// The folder, made if it is only part of a name.
    fn folder(&mut self, name: &str) {
        if name.is_empty() {
            return;
        }
        match self.by_name.get(&fold(name)) {
            Some(at) if self.entries[*at as usize].folder => {}
            Some(at) => {
                // a file has this name: it gives way
                let at = *at;
                self.by_name.remove(&fold(name));
                let other = self.free(name);
                self.entries[at as usize].name = other.clone();
                self.by_name.insert(fold(&other), at);
                self.add(Entry { name: name.into(), folder: true, ..Default::default() });
            }
            None => self.add(Entry { name: name.into(), folder: true, ..Default::default() }),
        }
    }

    fn free(&self, name: &str) -> String {
        (1..).map(|n| format!("{name}{}", "_".repeat(n))).find(|n| !self.by_name.contains_key(&fold(n))).unwrap()
    }

    fn add(&mut self, mut entry: Entry) {
        if entry.name.is_empty() {
            return;
        }
        self.folder(parent(&entry.name));
        if let Some(at) = self.by_name.get(&fold(&entry.name)).copied() {
            let old = &mut self.entries[at as usize];
            if old.folder == entry.folder {
                *old = entry;
                return;
            }
            entry.name = self.free(&entry.name);
        }
        self.by_name.insert(fold(&entry.name), self.entries.len() as u32);
        self.entries.push(entry);
    }

    /// Sorts the entries into their folders, and adds the folders up.
    fn finish(&mut self) -> HashMap<String, Vec<u32>> {
        let mut inside: HashMap<String, Vec<u32>> = HashMap::from([(String::new(), Vec::new())]);
        for (at, entry) in self.entries.iter().enumerate() {
            if entry.folder {
                inside.entry(fold(&entry.name)).or_default();
            }
            inside.entry(fold(parent(&entry.name))).or_default().push(at as u32);
        }
        // a folder is as large as what is in it: the deepest first
        let mut folders: Vec<usize> = (0..self.entries.len()).filter(|i| self.entries[*i].folder).collect();
        folders.sort_by_key(|i| std::cmp::Reverse(self.entries[*i].name.matches('\\').count()));
        for at in folders {
            let (mut size, mut packed, mut newest) = (0, 0, 0);
            for child in &inside[&fold(&self.entries[at].name)] {
                let child = &self.entries[*child as usize];
                size += child.size.unwrap_or(0);
                packed += child.packed.unwrap_or(0);
                newest = newest.max(child.modified);
            }
            let folder = &mut self.entries[at];
            (folder.size, folder.packed) = (Some(size), Some(packed));
            if folder.modified == 0 {
                folder.modified = newest;
            }
        }
        inside
    }
}

/// Archives read lately, and passwords, for as long as the program runs.
static OPEN: Mutex<Vec<Arc<Archive>>> = Mutex::new(Vec::new());
static PASSWORDS: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

pub fn set_password(archive: &Path, password: Option<String>) {
    let mut all = PASSWORDS.lock().unwrap();
    all.retain(|p| p.0 != archive);
    all.extend(password.map(|p| (archive.to_path_buf(), p)));
}

fn password(archive: &Path) -> Option<String> {
    PASSWORDS.lock().unwrap().iter().find(|p| p.0 == archive).map(|p| p.1.clone())
}

fn rar_fail(e: rars::Error, given: bool) -> Fail {
    match e.kind() {
        rars::ErrorKind::PasswordRequired => Fail::Password(false),
        rars::ErrorKind::BadPassword => Fail::Password(given),
        _ => Fail::Other(e.to_string()),
    }
}

fn seven_fail(e: sevenz_rust2::Error, given: bool) -> Fail {
    match e {
        sevenz_rust2::Error::PasswordRequired => Fail::Password(false),
        sevenz_rust2::Error::MaybeBadPassword(_) => Fail::Password(given),
        e => Fail::Other(e.to_string()),
    }
}

fn zip_fail(e: zip::result::ZipError, path: &Path, given: bool) -> Fail {
    match e {
        zip::result::ZipError::InvalidPassword => Fail::Password(given),
        zip::result::ZipError::UnsupportedArchive(why) if why == zip::result::ZipError::PASSWORD_REQUIRED => {
            Fail::Password(false)
        }
        e => say(path)(e),
    }
}

fn rar_volumes(path: &Path, password: Option<&str>) -> Res<Vec<rars::Archive>> {
    let options = || rars::ArchiveReadOptions::with_optional_password(password.map(str::as_bytes));
    let set = rars::volume_name::find_set(path);
    let open = |p: &PathBuf| rars::ArchiveReader::read_path_with_options(p, options());
    set.iter().map(|p| open(p).map_err(|e| rar_fail(e, password.is_some()))).collect()
}

fn seven(path: &Path) -> Res<sevenz_rust2::ArchiveReader<File_>> {
    let given = password(path);
    let password = given.as_deref().map_or(sevenz_rust2::Password::empty(), sevenz_rust2::Password::from);
    sevenz_rust2::ArchiveReader::new(file(path)?, password).map_err(|e| seven_fail(e, given.is_some()))
}

fn tar_time(header: &tar::Header) -> u64 {
    header.mtime().ok().and_then(|t| t.checked_mul(10_000_000)?.checked_add(EPOCH)).unwrap_or(0)
}

/// Opens an archive, or gives the one that is open already.
pub fn open(path: &Path) -> Res<Arc<Archive>> {
    let stamp = stamp(path)?;
    let known = |a: &Arc<Archive>| a.path == path && a.stamp == stamp;
    if let Some(open) = OPEN.lock().unwrap().iter().find(|a| known(a)) {
        return Ok(open.clone());
    }
    let archive = Arc::new(read(path, stamp)?);
    let mut all = OPEN.lock().unwrap();
    all.retain(|a| a.path != path);
    all.insert(0, archive.clone());
    all.truncate(8);
    Ok(archive)
}

/// The archive was written anew. Its size and time alone don't always tell: two quick changes can leave the same ones.
pub fn changed(path: &Path) {
    OPEN.lock().unwrap().retain(|a| a.path != path);
}

/// Is something in it locked, with no password known yet?
pub fn needs_password(path: &Path) -> bool {
    password(path).is_none()
        && open(path).map_or_else(|e| e == Fail::Password(false), |a| a.entries.iter().any(|e| e.locked))
}

fn read(path: &Path, stamp: (u64, u64)) -> Res<Archive> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let kind = kind(&name).ok_or("This is not an archive.".to_string())?;
    let mut tree = Tree { entries: Vec::new(), by_name: HashMap::new() };
    let mut metadata = None;
    match kind {
        Kind::Zip => {
            let zip = ZipArchive::new(file(path)?).map_err(say(path))?;
            for at in 0..zip.len() {
                let e = zip.by_index_data(at).map_err(say(path))?;
                if e.is_symlink() {
                    continue;
                }
                let when = e
                    .last_modified()
                    .map_or(0, |t| local(t.year() as i32, [t.month(), t.day(), t.hour(), t.minute(), t.second()]));
                let name = e.name().map_or_else(|_| String::from_utf8_lossy(e.name_raw()).into_owned(), |n| n.into());
                tree.add(Entry {
                    name: clean(&name),
                    folder: e.is_dir(),
                    size: Some(e.size()),
                    packed: Some(e.compressed_size()),
                    modified: when,
                    attributes: if e.system() == zip::System::Dos { e.external_attributes() & 7 } else { 0 },
                    at: Some(at),
                    locked: e.encrypted(),
                });
            }
            metadata = Some(zip.metadata());
        }
        Kind::SevenZ => {
            let reader = seven(path)?;
            let archive = reader.archive();
            for (at, e) in archive.files.iter().enumerate().filter(|(_, e)| !e.is_anti_item) {
                tree.add(Entry {
                    name: clean(&e.name),
                    folder: e.is_directory,
                    size: Some(e.size),
                    packed: None,
                    modified: if e.has_last_modified_date { e.last_modified_date.into() } else { 0 },
                    attributes: if e.has_windows_attributes { e.windows_attributes & 7 } else { 0 },
                    at: Some(at),
                    locked: archive.is_file_encrypted(at),
                });
            }
        }
        Kind::Rar => {
            let password = password(path);
            let volumes = rar_volumes(path, password.as_deref())?;
            let members = rars::volume_members(&volumes).map_err(|e| rar_fail(e, password.is_some()))?;
            for (at, member) in members.iter().enumerate() {
                let meta = &member.meta;
                let unix =
                    matches!(meta.attr_source(), rars::AttrSource::Unix) && meta.file_attr & 0o170000 == 0o120000;
                if !meta.is_directory && (unix || !meta.has_payload()) {
                    continue; // a link
                }
                let name = member.decoded_name(None).map_or(meta.name.clone(), |n| n.into_owned());
                let when = meta
                    .modification_time()
                    .map_or(0, |t| (t.unix_nanoseconds() / 100 + EPOCH as i128).clamp(0, i64::MAX as i128) as u64);
                let dos = matches!(meta.attr_source(), rars::AttrSource::Dos);
                tree.add(Entry {
                    name: clean(&String::from_utf8_lossy(&name)),
                    folder: meta.is_directory,
                    size: Some(meta.unpacked_size),
                    packed: Some(meta.packed_size),
                    modified: when,
                    attributes: if dos { meta.file_attr as u32 & 7 } else { 0 },
                    at: Some(at),
                    locked: meta.is_encrypted,
                });
            }
        }
        Kind::Cab => {
            let cab = cab::Cabinet::new(file(path)?).map_err(say(path))?;
            let files = cab.folder_entries().flat_map(|f| f.file_entries().collect::<Vec<_>>());
            for (at, e) in files.enumerate() {
                let when = e
                    .datetime()
                    .map_or(0, |t| local(t.year(), [t.month() as u8, t.day(), t.hour(), t.minute(), t.second()]));
                let hidden = (e.is_read_only() as u32) | (e.is_hidden() as u32) << 1 | (e.is_system() as u32) << 2;
                let size = Some(e.uncompressed_size() as u64);
                let name = clean(e.name());
                tree.add(Entry { name, size, modified: when, attributes: hidden, at: Some(at), ..Default::default() });
            }
        }
        Kind::Lzh => {
            let mut reader = delharc::LhaDecodeReader::new(file(path)?).map_err(say(path))?;
            for at in 0.. {
                let h = reader.header();
                let when = match h.parse_last_modified() {
                    delharc::header::TimestampResult::Naive(t) => {
                        let part = |f: &str| t.format(f).to_string().parse::<u16>().unwrap_or(0);
                        let clock = ["%Y", "%m", "%d", "%H", "%M", "%S"].map(part);
                        text::from_local(clock).map_or(0, ticks)
                    }
                    delharc::header::TimestampResult::Utc(t) => {
                        (t.timestamp() * 10_000_000).checked_add(EPOCH as i64).unwrap_or(0).max(0) as u64
                    }
                    _ => 0,
                };
                tree.add(Entry {
                    name: clean(&h.parse_pathname_to_str()),
                    folder: h.is_directory(),
                    size: Some(h.original_size),
                    packed: Some(h.compressed_size),
                    modified: when,
                    at: Some(at),
                    ..Default::default()
                });
                if !reader.seek_next_file().map_err(say(path))? {
                    break;
                }
            }
        }
        Kind::Tar(how) => {
            let mut add = |at: usize, header: &tar::Header, name: Vec<u8>, size: u64| {
                if header.entry_type().is_file() || header.entry_type().is_dir() {
                    tree.add(Entry {
                        name: clean(&String::from_utf8_lossy(&name)),
                        folder: header.entry_type().is_dir(),
                        size: Some(size),
                        modified: tar_time(header),
                        at: Some(at),
                        ..Default::default()
                    });
                }
            };
            if how == Squeezed::No {
                // jumps over what is in the files
                let mut archive = tar::Archive::new(file(path)?);
                for (at, e) in archive.entries_with_seek().map_err(say(path))?.enumerate() {
                    let e = e.map_err(say(path))?;
                    add(at, e.header(), e.path_bytes().into_owned(), e.size());
                }
            } else {
                let mut archive = tar::Archive::new(unsqueezed(path, how)?);
                for (at, e) in archive.entries().map_err(say(path))?.enumerate() {
                    let e = e.map_err(say(path))?;
                    add(at, e.header(), e.path_bytes().into_owned(), e.size());
                }
            }
        }
        Kind::One(how) => {
            let stem = name.rsplit_once('.').map_or(name.clone(), |n| n.0.to_string());
            // gzip says the size at its end, as far as 4 GB
            let size = (how == Squeezed::Gz && stamp.0 < 1 << 30)
                .then(|| {
                    let (mut source, mut end) = (Source::open(path).ok()?, [0; 4]);
                    source.seek(SeekFrom::End(-4)).ok()?;
                    source.read_exact(&mut end).ok()?;
                    Some(u32::from_le_bytes(end) as u64)
                })
                .flatten();
            let entry = Entry { name: clean(&stem), size, modified: stamp.1, at: Some(0), ..Default::default() };
            tree.add(Entry { packed: Some(stamp.0), ..entry });
        }
    }
    let inside = tree.finish();
    Ok(Archive { path: path.into(), kind, stamp, entries: tree.entries, inside, by_name: tree.by_name, zip: metadata })
}

/// Where the bytes of an entry go. Called from several threads at once.
type Open<'a> = &'a (dyn Fn(usize) -> io::Result<Box<dyn Write>> + Sync);

impl Archive {
    fn item(&self, entry: &Entry) -> Item {
        let folder = parent(&entry.name);
        Item {
            name: last(&entry.name).into(),
            folder_path: if folder.is_empty() { self.path.clone() } else { self.path.join(folder) },
            folder: entry.folder,
            size: entry.size,
            modified: entry.modified,
            attributes: entry.attributes | INSIDE,
            deleted: None,
        }
    }

    /// What is in one of its folders.
    pub fn list(&self, inside: &str, hidden: bool) -> Res<Vec<Item>> {
        let list = self.inside.get(&fold(inside)).ok_or("This folder is not in the archive.".to_string())?;
        let entries = list.iter().map(|at| &self.entries[*at as usize]);
        Ok(entries.filter(|e| hidden || e.attributes & HIDDEN == 0).map(|e| self.item(e)).collect())
    }

    pub fn find(&self, name: &str) -> Option<&Entry> {
        self.by_name.get(&fold(name)).map(|at| &self.entries[*at as usize])
    }

    /// Everything below a folder, for searching.
    pub fn below(&self, inside: &str) -> Vec<Item> {
        let start = if inside.is_empty() { String::new() } else { fold(inside) + "\\" };
        self.entries.iter().filter(|e| fold(&e.name).starts_with(&start)).map(|e| self.item(e)).collect()
    }

    /// An entry and everything in it.
    fn with_children<'a>(&'a self, entry: &'a Entry, all: &mut Vec<&'a Entry>) {
        all.push(entry);
        if entry.folder {
            for at in self.inside.get(&fold(&entry.name)).into_iter().flatten() {
                self.with_children(&self.entries[*at as usize], all);
            }
        }
    }

    /// The entries of these names with everything in them. No names: all there is.
    pub fn picked(&self, names: &[String]) -> Vec<&Entry> {
        let mut all = Vec::new();
        if names.is_empty() {
            all.extend(&self.entries);
        }
        names.iter().filter_map(|n| self.find(n)).for_each(|e| self.with_children(e, &mut all));
        all
    }

    fn zip(&self) -> Res<ZipArchive<File_>> {
        let metadata = self.zip.clone().ok_or("This is not a ZIP archive.".to_string())?;
        // SAFETY: nothing to do with memory. They have to be of the same file, and `open` looks for a changed one
        Ok(unsafe { ZipArchive::unsafe_new_with_metadata(file(&self.path)?, metadata) })
    }

    /// Reads the wanted entries, in the order that is fastest.
    fn read(&self, wanted: &HashSet<usize>, open: Open, job: &Job) -> Res<()> {
        let path = &self.path;
        let password = password(path);
        let given = password.is_some();
        match self.kind {
            Kind::Zip => {
                let mut list: Vec<usize> = wanted.iter().copied().collect();
                list.sort_unstable();
                let one = |zip: &mut Res<ZipArchive<File_>>, at: usize| -> Res<()> {
                    let zip = zip.as_mut().map_err(|e| e.clone())?;
                    let (zstd, locked) = {
                        let e = zip.by_index_data(at).map_err(say(path))?;
                        (e.compression() == zip::CompressionMethod::ZSTD, e.encrypted())
                    };
                    if locked && !given {
                        return Err(Fail::Password(false));
                    }
                    let mut to = open(at).map_err(say(path))?;
                    if zstd && !locked {
                        let e = zip.by_index_raw(at).map_err(say(path))?;
                        let mut plain = Zst { source: Some(BufReader::new(e)), now: None };
                        pour(&mut plain, &mut *to).map_err(say(path))?;
                    } else {
                        let options =
                            zip::read::ZipReadOptions::new().password(password.as_ref().map(|p| p.as_bytes()));
                        let mut e = zip.by_index_with_options(at, options).map_err(|e| zip_fail(e, path, given))?;
                        // a wrong password of the old kind is noticed only by what comes out
                        pour(&mut e, &mut *to)
                            .map_err(|e| if locked && !job.stopped() { Fail::Password(true) } else { say(path)(e) })?;
                    }
                    to.flush().map_err(say(path))
                };
                list.par_iter().map_init(|| self.zip(), |zip, at| one(zip, *at)).collect()
            }
            Kind::SevenZ => {
                let reader = seven(path)?;
                let archive = reader.archive();
                let blocks: HashSet<usize> =
                    wanted.iter().filter_map(|at| *archive.stream_map.file_block_index.get(*at)?).collect();
                // files without anything in them are in no block
                let empty = wanted.iter().filter(|at| archive.stream_map.file_block_index.get(**at) == Some(&None));
                empty.into_iter().try_for_each(|at| open(*at).and_then(|mut f| f.flush()).map_err(say(path)))?;
                let mut blocks: Vec<usize> = blocks.into_iter().collect();
                blocks.sort_unstable();
                let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
                let threads = (cores / blocks.len().max(1)).clamp(1, 16) as u32;
                let secret = password.as_deref().map_or(sevenz_rust2::Password::empty(), sevenz_rust2::Password::from);
                let one = |block: &usize| -> Res<()> {
                    let mut source = file(path)?;
                    let mut at = archive.stream_map.block_first_file_index[*block];
                    let decoder = sevenz_rust2::BlockDecoder::new(threads, *block, archive, &secret, &mut source);
                    let mut left =
                        decoder.entries().iter().enumerate().filter(|(i, _)| wanted.contains(&(at + i))).count();
                    let mut failed = None;
                    let result = decoder.for_each_entries(&mut |_, bytes: &mut dyn Read| {
                        let now = at;
                        at += 1;
                        if wanted.contains(&now) {
                            left -= 1;
                            let done = open(now).and_then(|mut to| pour(bytes, &mut *to).and_then(|_| to.flush()));
                            if let Err(e) = done {
                                failed = Some(e.to_string());
                                return Err(sevenz_rust2::Error::from(e));
                            }
                        } else {
                            // what comes later needs what is before it
                            job.step(0)?;
                        }
                        Ok(left > 0)
                    });
                    match result {
                        Ok(_) => Ok(()),
                        Err(_) if job.stopped() => Err(Fail::Stopped),
                        Err(_) if given => Err(Fail::Password(true)),
                        Err(e) => match seven_fail(e, given) {
                            Fail::Other(_) if failed.is_some() => Err(Fail::Other(failed.unwrap())),
                            fail => Err(fail),
                        },
                    }
                };
                blocks.par_iter().map(one).collect()
            }
            Kind::Rar => {
                let volumes = rar_volumes(path, password.as_deref())?;
                let options = rars::ArchiveReadOptions::with_optional_password(password.as_ref().map(|p| p.as_bytes()))
                    .with_solid_skip_budget(u64::MAX);
                let error = |e: rars::Error| {
                    let checksum = e.kind() == rars::ErrorKind::ChecksumMismatch;
                    if given && checksum { Fail::Password(true) } else { rar_fail(e, given) }
                };
                if let [volume] = &volumes[..] {
                    let (mut at, mut left) = (0, wanted.len());
                    let decide = |_: &rars::ArchiveMember| {
                        job.step(0)?;
                        let now = at;
                        at += 1;
                        Ok(if left == 0 {
                            rars::ExtractionDecision::Stop
                        } else if wanted.contains(&now) {
                            left -= 1;
                            rars::ExtractionDecision::Extract(open(now)?)
                        } else {
                            rars::ExtractionDecision::Skip
                        })
                    };
                    return volume.extract_with_control(options, decide).map(|_| ()).map_err(error);
                }
                // over several files everything is read, and what nobody wants is thrown away
                let members = rars::volume_members(&volumes).map_err(error)?;
                let mut names: HashMap<Vec<u8>, usize> = HashMap::new();
                names.extend(members.iter().enumerate().map(|(at, m)| (m.meta.name.clone(), at)));
                rars::extract_volumes_to_with_options(&volumes, options, |meta| {
                    job.step(0)?;
                    match names.get(&meta.name).filter(|at| wanted.contains(at)) {
                        Some(at) => Ok(open(*at)?),
                        None => Ok(Box::new(io::sink())),
                    }
                })
                .map_err(error)
            }
            Kind::Cab => {
                let mut cab = cab::Cabinet::new(file(path)?).map_err(say(path))?;
                let files = cab.folder_entries().flat_map(|f| f.file_entries().collect::<Vec<_>>());
                let names: Vec<String> = files.map(|e| e.name().to_string()).collect();
                for (at, name) in names.iter().enumerate().filter(|(at, _)| wanted.contains(at)) {
                    let mut bytes = cab.read_file(name).map_err(say(path))?;
                    let mut to = open(at).map_err(say(path))?;
                    pour(&mut bytes, &mut *to).and_then(|_| to.flush()).map_err(say(path))?;
                }
                Ok(())
            }
            Kind::Lzh => {
                let mut reader = delharc::LhaDecodeReader::new(file(path)?).map_err(say(path))?;
                for at in 0.. {
                    if wanted.contains(&at) && !reader.header().is_directory() {
                        if !reader.is_decoder_supported() {
                            return Err("It is packed in a way that is not known here.".to_string().into());
                        }
                        let mut to = open(at).map_err(say(path))?;
                        pour(&mut reader, &mut *to).and_then(|_| to.flush()).map_err(say(path))?;
                        reader.crc_check().map_err(say(path))?;
                    }
                    job.step(0).map_err(say(path))?;
                    if !reader.seek_next_file().map_err(say(path))? {
                        break;
                    }
                }
                Ok(())
            }
            Kind::Tar(how) => {
                let mut left = wanted.len();
                let mut one = |at: usize, bytes: &mut dyn Read| -> Res<bool> {
                    job.step(0).map_err(say(path))?;
                    if wanted.contains(&at) {
                        let mut to = open(at).map_err(say(path))?;
                        pour(bytes, &mut *to).and_then(|_| to.flush()).map_err(say(path))?;
                        left -= 1;
                    }
                    Ok(left > 0)
                };
                if how == Squeezed::No {
                    let mut archive = tar::Archive::new(file(path)?);
                    for (at, e) in archive.entries_with_seek().map_err(say(path))?.enumerate() {
                        if !one(at, &mut e.map_err(say(path))?)? {
                            break;
                        }
                    }
                } else {
                    let mut archive = tar::Archive::new(unsqueezed(path, how)?);
                    for (at, e) in archive.entries().map_err(say(path))?.enumerate() {
                        if !one(at, &mut e.map_err(say(path))?)? {
                            break;
                        }
                    }
                }
                Ok(())
            }
            Kind::One(how) => {
                let mut to = open(0).map_err(say(path))?;
                pour(&mut *unsqueezed(path, how)?, &mut *to).and_then(|_| to.flush()).map_err(say(path))
            }
        }
    }
}

// ---- taking things out ----

/// Making a file takes longer than unpacking a small one. Those are kept until they are whole, and then written by
/// several threads.
const SMALL: u64 = 1 << 20;

struct Whole {
    path: PathBuf,
    modified: u64,
    bytes: Vec<u8>,
}

enum Target {
    File(File),
    Later(Vec<u8>, SyncSender<Whole>),
}

/// A file being written. Gets its time and its mark once it is whole.
struct Out {
    to: Target,
    path: PathBuf,
    modified: u64,
    /// Never more than the archive promised.
    left: u64,
    zone: Option<Arc<Vec<u8>>>,
    job: Arc<Job>,
}

impl Write for Out {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.job.step(bytes.len() as u64)?;
        self.left = self.left.checked_sub(bytes.len() as u64).ok_or(io::Error::other("It is larger than it says."))?;
        match &mut self.to {
            Target::File(file) => file.write_all(bytes)?,
            Target::Later(all, _) => all.extend_from_slice(bytes),
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn mark(file: &File, path: &Path, modified: u64, zone: Option<&Arc<Vec<u8>>>) {
    if let Some(zone) = zone {
        let _ = std::fs::write(format!("{}:Zone.Identifier", path.display()), &**zone);
    }
    if let Some(time) = time(modified) {
        let _ = file.set_modified(time);
    }
}

impl Drop for Out {
    fn drop(&mut self) {
        match &mut self.to {
            Target::File(file) => mark(file, &self.path, self.modified, self.zone.as_ref()),
            Target::Later(bytes, to) => {
                let (path, bytes) = (std::mem::take(&mut self.path), std::mem::take(bytes));
                let _ = to.send(Whole { path, modified: self.modified, bytes });
            }
        }
    }
}

/// Writes small files as they come, until nobody sends any more.
fn write_small(files: &Mutex<Receiver<Whole>>, new: &New, zone: Option<&Arc<Vec<u8>>>) -> io::Result<()> {
    let mut result = Ok(());
    loop {
        let next = files.lock().unwrap().recv();
        let Ok(Whole { path, modified, bytes }) = next else { return result };
        let done = new.file(&path).and_then(|mut file| {
            file.write_all(&bytes)?;
            mark(&file, &path, modified, zone);
            Ok(())
        });
        // goes on taking files, or the one who sends them would wait for ever
        result = result.and(done);
    }
}

/// A new name next to others: "Photos", "Photos (2)", …
pub fn free(inside: &Path, name: &str) -> String {
    let (stem, end) = crate::ops::halves(name);
    crate::ops::free_name(inside, stem, end)
}

/// Makes files and folders, and remembers which ones in the folder `to` are its own. If something goes wrong those are
/// taken away again, and never what another program put there meanwhile.
struct New<'a> {
    to: &'a Path,
    made: Mutex<Vec<PathBuf>>,
}

impl New<'_> {
    fn note(&self, path: &Path) {
        if path.parent() == Some(self.to) {
            self.made.lock().unwrap().push(path.into());
        }
    }

    fn file(&self, path: &Path) -> io::Result<File> {
        File::create_new(path).inspect(|_| self.note(path))
    }

    fn folder(&self, path: &Path) -> io::Result<()> {
        if path.parent() != Some(self.to) {
            return std::fs::create_dir_all(path);
        }
        std::fs::create_dir(path).inspect(|_| self.note(path))
    }

    fn take_away(self) {
        for path in self.made.into_inner().unwrap() {
            let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        }
    }
}

/// The name without what makes it an archive.
pub fn stem(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let name = name.strip_suffix(".001").unwrap_or(&name);
    let name = name.rsplit_once('.').map_or(name, |n| n.0);
    let lower = name.to_ascii_lowercase();
    let cut = lower.strip_suffix(".tar").or_else(|| {
        // "film.part1.rar"
        let (rest, part) = lower.rsplit_once('.')?;
        part.strip_prefix("part").filter(|n| n.chars().all(|c| c.is_ascii_digit())).map(|_| rest)
    });
    name[..cut.map_or(name.len(), str::len)].into()
}

/// Takes files and folders out into the folder `to`; no names: everything. Nothing there is replaced: what has the name of
/// something else gets a number. Returns the names of what is new.
pub fn extract(archive: &Archive, names: &[String], to: &Path, job: &Arc<Job>) -> Res<Vec<String>> {
    let tops: Vec<&Entry> = if names.is_empty() {
        archive.inside[""].iter().map(|at| &archive.entries[*at as usize]).collect()
    } else {
        names.iter().filter_map(|n| archive.find(n)).collect()
    };
    // a file from the internet stays one after unpacking, so that Windows still warns before running it
    let zone = std::fs::read(format!("{}:Zone.Identifier", archive.path.display())).ok().map(Arc::new);
    let (mut made, mut taken, mut folders) = (Vec::new(), HashSet::new(), Vec::new());
    let mut files: HashMap<usize, (PathBuf, &Entry)> = HashMap::new();
    for top in &tops {
        let mut name = free(to, last(&top.name));
        if taken.contains(&fold(&name)) {
            // from two folders of the archive
            let (stem, end) = crate::ops::halves(&name);
            let other = (2..).map(|n| format!("{stem} ({n}){end}"));
            name = { other }.find(|n| !taken.contains(&fold(n)) && !to.join(n).exists()).unwrap();
        }
        taken.insert(fold(&name));
        let mut all = Vec::new();
        archive.with_children(top, &mut all);
        for entry in all {
            let path = to.join(format!("{name}{}", &entry.name[top.name.len()..]));
            match entry.at {
                _ if entry.folder => folders.push(path),
                Some(at) => drop(files.insert(at, (path, entry))),
                None => {}
            }
        }
        made.push(name);
    }
    if files.values().any(|f| f.1.locked) && password(&archive.path).is_none() {
        return Err(Fail::Password(false));
    }
    let total: u64 = files.values().filter_map(|f| f.1.size).fold(0, u64::saturating_add);
    if shell::free_space(to).is_some_and(|room| total > room) {
        return Err(format!("It needs {}, which is more than there is.", text::size(total)).into());
    }
    job.expect(total);
    let new = New { to, made: Mutex::default() };
    let work = || -> Res<()> {
        folders.iter().try_for_each(|f| new.folder(f).map_err(say(f)))?;
        let opened = AtomicU64::new(0);
        std::thread::scope(|scope| {
            let (later, small) = sync_channel(64);
            let small = Arc::new(Mutex::new(small));
            // the entries of a ZIP are unpacked by many threads already
            let threads = if archive.kind == Kind::Zip { 0 } else { files.len().min(8) };
            let writers: Vec<_> = (0..threads)
                .map(|_| {
                    let (small, new, zone) = (small.clone(), &new, zone.as_ref());
                    scope.spawn(move || write_small(&small, new, zone))
                })
                .collect();
            drop(small);
            let open = |at: usize| -> io::Result<Box<dyn Write>> {
                let (path, entry) = &files[&at];
                opened.fetch_add(1, Relaxed);
                let size = entry.size.filter(|_| !matches!(archive.kind, Kind::One(_)));
                let to = match size {
                    Some(size) if threads > 0 && size <= SMALL => {
                        Target::Later(Vec::with_capacity(size as usize), later.clone())
                    }
                    _ => Target::File(new.file(path)?),
                };
                let (path, zone, job) = (path.clone(), zone.clone(), job.clone());
                Ok(Box::new(Out { to, path, modified: entry.modified, left: size.unwrap_or(u64::MAX), zone, job }))
            };
            let read = archive.read(&files.keys().copied().collect(), &open, job);
            drop(later);
            let written = writers.into_iter().try_for_each(|w| w.join().unwrap_or(Ok(())));
            read.and(written.map_err(say(to)))
        })?;
        if opened.load(Relaxed) < files.len() as u64 {
            return Err("Some files in it can’t be read.".to_string().into());
        }
        Ok(())
    };
    if let Err(e) = work() {
        new.take_away();
        return Err(if job.stopped() { Fail::Stopped } else { e });
    }
    Ok(made)
}

/// Everything into one new thing in `to`: the archive's only folder or file, or a new folder around what is in it.
pub fn extract_all(archive: &Archive, to: &Path, job: &Arc<Job>) -> Res<Vec<String>> {
    if archive.inside[""].len() == 1 {
        return extract(archive, &[], to, job);
    }
    let name = crate::ops::free_name(to, &stem(&archive.path), "");
    let folder = to.join(&name);
    std::fs::create_dir(&folder).map_err(say(&folder))?;
    match extract(archive, &[], &folder, job) {
        Ok(_) => Ok(vec![name]),
        Err(e) => {
            let _ = std::fs::remove_dir(&folder);
            Err(e)
        }
    }
}

/// What is in archives, by archive. Archives themselves are left out.
pub fn by_archive(paths: &[PathBuf]) -> Vec<(PathBuf, Vec<String>)> {
    let mut all: Vec<(PathBuf, Vec<String>)> = Vec::new();
    for (archive, inside) in paths.iter().filter_map(|p| split(p)).filter(|s| !s.1.is_empty()) {
        match all.iter_mut().find(|a| a.0 == archive) {
            Some(found) => found.1.push(inside),
            None => all.push((archive, vec![inside])),
        }
    }
    all
}

/// Copies for other programs, in a folder for temporary files. The same file is taken out only once.
pub fn copies(paths: &[PathBuf], job: &Arc<Job>) -> Res<Vec<PathBuf>> {
    type Copies = HashMap<(PathBuf, (u64, u64)), PathBuf>;
    static MADE: Mutex<Option<Copies>> = Mutex::new(None);
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let mut result = Vec::new();
    for (path, names) in by_archive(paths) {
        let archive = open(&path)?;
        let key = |name: &String| (path.join(name), archive.stamp);
        let known: Vec<Option<PathBuf>> = {
            let made = MADE.lock().unwrap();
            let find = |n| made.as_ref()?.get(&key(n)).filter(|p| p.exists()).cloned();
            names.iter().map(find).collect()
        };
        let missing: Vec<String> =
            names.iter().zip(&known).filter(|(_, k)| k.is_none()).map(|(n, _)| n.clone()).collect();
        result.extend(known.into_iter().flatten());
        if missing.is_empty() {
            continue;
        }
        let number = format!("{:x}-{}", ticks(SystemTime::now()), NUMBER.fetch_add(1, Relaxed));
        let folder = shell::copies_folder().join(number);
        std::fs::create_dir_all(&folder).map_err(say(&folder))?;
        let made = extract(&archive, &missing, &folder, job).inspect_err(|_| {
            let _ = std::fs::remove_dir(&folder);
        })?;
        // read-only: what someone changes in such a copy would be lost
        shell::write_protect(&folder);
        for (name, file) in missing.iter().zip(made) {
            let copy = folder.join(file);
            MADE.lock().unwrap().get_or_insert_default().insert(key(name), copy.clone());
            result.push(copy);
        }
    }
    Ok(result)
}

/// The beginning of a file in an archive, for the preview. Only where it can be reached without reading everything.
pub fn beginning(path: &Path, most: usize) -> Option<Vec<u8>> {
    let (archive, name) = split(path)?;
    let archive = open(&archive).ok().filter(|a| a.kind == Kind::Zip)?;
    let entry = archive.find(&name)?;
    let mut zip = archive.zip().ok()?;
    let password = password(&archive.path);
    let options = zip::read::ZipReadOptions::new().password(password.as_ref().map(|p| p.as_bytes()));
    let mut data = Vec::new();
    zip.by_index_with_options(entry.at?, options).ok()?.take(most as u64).read_to_end(&mut data).ok()?;
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::{Change, Format, change, pack};

    fn folder(name: &str) -> PathBuf {
        let top = std::env::temp_dir().join(format!("fast-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        std::fs::create_dir_all(&top).unwrap();
        top
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut all: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        all.sort();
        all
    }

    #[test]
    fn every_format_there_and_back() {
        let top = folder("formats");
        let from = top.join("Ordner ü 日本");
        std::fs::create_dir_all(from.join("in/empty")).unwrap();
        let text = "words and words ".repeat(400_000); // more than one piece
        for i in 0..60 {
            std::fs::write(from.join(format!("in/file {i}.txt")), &text[..i * 1000]).unwrap();
        }
        std::fs::write(from.join("photo.jpg"), &text).unwrap();
        for (format, end, _) in Format::ALL {
            let name = pack(&[from.clone(), from.join("photo.jpg")], &top, format, &Job::silent()).unwrap();
            assert_eq!(name, format!("Ordner ü 日本{end}"));
            let path = top.join(&name);
            std::fs::write(format!("{}:Zone.Identifier", path.display()), "[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
            let archive = open(&path).unwrap();
            assert_eq!(archive.list("", true).unwrap().len(), 2, "{name}");
            let inside = archive.list("Ordner ü 日本\\in", true).unwrap();
            assert_eq!((inside.len(), inside.iter().filter(|i| i.folder).count()), (61, 1), "{name}");
            // two things at the top: a folder around them, a second one because the first is there
            let out = extract_all(&archive, &top, &Job::silent()).unwrap();
            assert_eq!(out, ["Ordner ü 日本 (2)"], "{name}");
            let back = top.join(&out[0]);
            assert!(back.join("Ordner ü 日本/in/empty").is_dir(), "{name}");
            for i in 0..60 {
                let path = back.join(format!("Ordner ü 日本/in/file {i}.txt"));
                assert_eq!(std::fs::read_to_string(&path).unwrap(), text[..i * 1000], "{name} {i}");
                assert!(std::fs::read(format!("{}:Zone.Identifier", path.display())).is_ok());
            }
            assert!(std::fs::read_to_string(back.join("photo.jpg")).unwrap() == text, "{name}");
            let age = |p: &Path| std::fs::metadata(p).unwrap().modified().unwrap();
            let (a, b) = (age(&from.join("photo.jpg")), age(&back.join("photo.jpg")));
            assert!(a.max(b).duration_since(a.min(b)).unwrap().as_secs() <= 2, "{name}");
            // one file from the middle
            let one = extract(&archive, &["Ordner ü 日本\\in\\file 7.txt".into()], &back, &Job::silent()).unwrap();
            assert_eq!(
                (one, std::fs::metadata(back.join("file 7.txt")).unwrap().len()),
                (vec!["file 7.txt".into()], 7000)
            );
            std::fs::remove_dir_all(&back).unwrap();
        }
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn changing_a_zip() {
        let top = folder("change");
        std::fs::create_dir_all(top.join("a/b")).unwrap();
        std::fs::write(top.join("a/one.txt"), "one").unwrap();
        std::fs::write(top.join("a/b/two.txt"), "two").unwrap();
        let path = top.join(pack(&[top.join("a")], &top, Format::Zip, &Job::silent()).unwrap());
        let list = |inside: &str| {
            let mut all: Vec<_> =
                open(&path).unwrap().list(inside, true).unwrap().into_iter().map(|i| i.name).collect();
            all.sort();
            all.join(" ")
        };
        let go = |c: Change| change(&path, &c, &Job::silent());
        let add = Change::Add { files: vec![top.join("a/one.txt"), top.join("a/b")], inside: "a".into() };
        assert_eq!(go(add).unwrap(), ["one (2).txt", "b (2)"]);
        assert_eq!((list("a").as_str(), list("a\\b (2)").as_str()), ("b b (2) one (2).txt one.txt", "two.txt"));
        go(Change::Rename(vec![("a\\b".into(), "C".into())])).unwrap();
        assert_eq!((list("a").as_str(), list("a\\C").as_str()), ("C b (2) one (2).txt one.txt", "two.txt"));
        assert!(go(Change::Rename(vec![("a\\C".into(), "ONE.txt".into())])).is_err());
        assert_eq!(go(Change::NewFolder { inside: "a\\C".into(), name: "new".into() }).unwrap(), ["new"]);
        assert_eq!(go(Change::NewFolder { inside: "a\\C".into(), name: "new".into() }).unwrap(), ["new (2)"]);
        go(Change::Delete(vec!["a\\C\\two.txt".into(), "a\\b (2)".into()])).unwrap();
        assert_eq!((list("a").as_str(), list("a\\C").as_str()), ("C one (2).txt one.txt", "new new (2)"));
        extract(&open(&path).unwrap(), &["a\\one (2).txt".into()], &top, &Job::silent()).unwrap();
        assert_eq!(std::fs::read_to_string(top.join("one (2).txt")).unwrap(), "one");
        assert_eq!(names(&top), ["a", "a.zip", "one (2).txt"]);
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn passwords() {
        let top = folder("passwords");
        let options = zip::write::SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, "secret");
        let mut writer = zip::ZipWriter::new(File::create(top.join("a.zip")).unwrap());
        writer.start_file("in.txt", options).unwrap();
        writer.write_all(b"hello").unwrap();
        writer.finish().unwrap();
        let mut writer = sevenz_rust2::ArchiveWriter::create(top.join("b.7z")).unwrap();
        writer.set_content_methods(vec![
            sevenz_rust2::encoder_options::AesEncoderOptions::new("secret".into()).into(),
            sevenz_rust2::EncoderMethod::LZMA2.into(),
        ]);
        let entry = sevenz_rust2::ArchiveEntry::new_file("in.txt");
        writer.push_archive_entry(entry, Some(&b"hello"[..])).unwrap();
        writer.finish().unwrap(); // with a locked list of names
        for name in ["a.zip", "b.7z"] {
            let path = top.join(name);
            assert!(needs_password(&path), "{name}");
            let go = || extract(&*open(&path)?, &[], &top, &Job::silent());
            assert_eq!(go(), Err(Fail::Password(false)), "{name}");
            set_password(&path, Some("wrong".into()));
            assert_eq!(go(), Err(Fail::Password(true)), "{name}");
            set_password(&path, Some("secret".into()));
            assert_eq!(go().unwrap(), ["in.txt"], "{name}");
            assert_eq!(std::fs::read(top.join("in.txt")).unwrap(), b"hello");
            std::fs::remove_file(top.join("in.txt")).unwrap();
        }
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn names_that_lead_out() {
        assert_eq!(clean("../../x.txt"), "._\\._\\x.txt");
        assert_eq!(clean("C:/a//./b?/nul "), "C_\\a\\b_\\nul_");
        assert_eq!(clean("/CON/x."), "_CON\\x_");
        let top = folder("out");
        let mut writer = zip::ZipWriter::new(File::create(top.join("bad.zip")).unwrap());
        for name in ["../../escaped.txt", "a", "a/b", "x", "X"] {
            writer.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            writer.write_all(name.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
        let made = extract_all(&open(&top.join("bad.zip")).unwrap(), &top, &Job::silent()).unwrap();
        assert_eq!((made, names(&top)), (vec!["bad".to_string()], vec!["bad".to_string(), "bad.zip".into()]));
        assert_eq!(names(&top.join("bad")), ["._", "X", "a", "a_"]);
        assert_eq!(std::fs::read_to_string(top.join("bad/X")).unwrap(), "X");
        assert!(open(&top.join("not there.zip")).is_err());
        std::fs::write(top.join("junk.zip"), "junk").unwrap();
        std::fs::write(top.join("junk.rar"), "junk").unwrap();
        std::fs::write(top.join("junk.7z"), "junk").unwrap();
        assert!(["junk.zip", "junk.rar", "junk.7z"].iter().all(|n| open(&top.join(n)).is_err()));
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn stopping_and_pieces() {
        let top = folder("stop");
        std::fs::write(top.join("a.bin"), vec![7; 3 << 20]).unwrap();
        let path = top.join(pack(&[top.join("a.bin")], &top, Format::SevenZ, &Job::silent()).unwrap());
        // the user stops it: nothing is left over. Only this job: other tests are running
        let mut job = Job::silent();
        Arc::get_mut(&mut job).unwrap().began = u32::MAX;
        assert_eq!(extract(&open(&path).unwrap(), &[], &top, &job), Err(Fail::Stopped));
        assert_eq!(names(&top), ["a.7z", "a.bin"]);
        // cut into pieces
        let whole = std::fs::read(&path).unwrap();
        for (i, piece) in whole.chunks(whole.len() / 2).enumerate() {
            std::fs::write(top.join(format!("cut.7z.{:03}", i + 1)), piece).unwrap();
        }
        assert_eq!(stem(&top.join("cut.7z.001")), "cut");
        assert_eq!(extract(&open(&top.join("cut.7z.001")).unwrap(), &[], &top, &Job::silent()).unwrap(), ["a (2).bin"]);
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn single_files_and_old_ones() {
        let top = folder("single");
        let text = "again and again ".repeat(1000);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(6));
        gz.write_all(text.as_bytes()).unwrap();
        std::fs::write(top.join("a.txt.gz"), gz.finish().unwrap()).unwrap();
        let mut bz = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::new(6));
        bz.write_all(text.as_bytes()).unwrap();
        std::fs::write(top.join("b.txt.bz2"), bz.finish().unwrap()).unwrap();
        let mut lz = lz4_flex::frame::FrameEncoder::new(Vec::new());
        lz.write_all(text.as_bytes()).unwrap();
        std::fs::write(top.join("c.txt.lz4"), lz.finish().unwrap()).unwrap();
        // a stored file in an LZH archive, by hand
        let mut head = vec![0u8, 0];
        head.extend(b"-lh0-");
        head.extend((text.len() as u32).to_le_bytes());
        head.extend((text.len() as u32).to_le_bytes());
        head.extend([0, 0, 0x21, 0x58, 0x20, 0, 5]);
        head.extend(b"d.txt");
        let crc = text
            .bytes()
            .fold(0u16, |crc, b| (0..8).fold(crc ^ b as u16, |c, _| if c & 1 == 1 { c >> 1 ^ 0xa001 } else { c >> 1 }));
        head.extend(crc.to_le_bytes());
        head[0] = head.len() as u8 - 2;
        head[1] = head[2..].iter().fold(0u8, |sum, b| sum.wrapping_add(*b));
        head.extend(text.as_bytes());
        head.push(0);
        std::fs::write(top.join("d.lzh"), head).unwrap();
        for (archive, file) in
            [("a.txt.gz", "a.txt"), ("b.txt.bz2", "b.txt"), ("c.txt.lz4", "c.txt"), ("d.lzh", "d.txt")]
        {
            let made = extract_all(&open(&top.join(archive)).unwrap(), &top, &Job::silent());
            assert_eq!(made, Ok(vec![file.to_string()]), "{archive}");
            assert_eq!(std::fs::read_to_string(top.join(file)).unwrap(), text, "{archive}");
        }
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn places_in_archives() {
        let top = folder("places");
        std::fs::create_dir_all(top.join("folder.zip")).unwrap();
        std::fs::write(top.join("a.tar.gz"), "").unwrap();
        assert_eq!(split(&top.join("folder.zip/x")), None);
        assert_eq!(split(&top.join("b.zip/x")), None);
        assert_eq!(split(&top.join("a.tar.gz/x/y")), Some((top.join("a.tar.gz"), "x\\y".into())));
        assert_eq!(split(&top.join("a.tar.gz")), Some((top.join("a.tar.gz"), String::new())));
        assert_eq!(
            (kind("a.tar.xz"), kind("a.xz"), kind("b.TGZ"), kind("zip")),
            (Some(Kind::Tar(Squeezed::Xz)), Some(Kind::One(Squeezed::Xz)), Some(Kind::Tar(Squeezed::Gz)), None)
        );
        assert!(opens("a.zip") && !opens("a.docx") && kind("a.docx").is_some());
        assert_eq!((stem(Path::new("x.tar.gz")), stem(Path::new("f.part01.rar"))), ("x".into(), "f".into()));
        std::fs::remove_dir_all(&top).unwrap();
    }

    /// Looks into every archive of a folder and takes everything out: `FAST_FILES_ARCHIVES=C:\\some\\folder`.
    #[test]
    #[ignore]
    fn archives_of_others() {
        let from = PathBuf::from(std::env::var("FAST_FILES_ARCHIVES").unwrap());
        for name in names(&from).into_iter().filter(|n| opens(n)) {
            let (out, path) = (folder("others"), from.join(&name));
            let began = std::time::Instant::now();
            if let Ok(password) = std::env::var("FAST_FILES_PASSWORD") {
                set_password(&path, Some(password));
            }
            let result = open(&path).and_then(|a| {
                let read = began.elapsed().as_millis();
                extract(&a, &[], &out, &Job::silent()).map(|_| (a.entries.len(), read))
            });
            let mut files = 0;
            let mut bytes = 0;
            let mut folders = vec![out.clone()];
            while let Some(folder) = folders.pop() {
                for e in std::fs::read_dir(folder).unwrap().flatten() {
                    let meta = e.metadata().unwrap();
                    if meta.is_dir() {
                        folders.push(e.path())
                    } else {
                        (files, bytes) = (files + 1, bytes + meta.len())
                    }
                }
            }
            println!("{name}: {result:?} {files} files, {bytes} bytes, {} ms", began.elapsed().as_millis());
            std::fs::remove_dir_all(&out).unwrap();
        }
    }
}
