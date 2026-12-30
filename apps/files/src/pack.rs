//! Making archives, on all cores, and changing ZIP archives. A changed archive is written anew and then put in the place
//! of the old one: whatever happens on the way, one of the two is whole.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufWriter, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fast_common::query::fold;
use rayon::prelude::*;
use windows::Win32::Foundation::HWND;
use windows::Win32::Storage::FileSystem::{REPLACE_FILE_FLAGS, ReplaceFileW};
use windows::core::HSTRING;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::archive::{self, Archive, Fail, Job, Res, pour, say};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Zip,
    SevenZ,
    TarGz,
    TarXz,
    TarZst,
}

impl Format {
    pub const ALL: [(Format, &'static str, &'static str); 5] = [
        (Format::Zip, ".zip", "ZIP: opens everywhere"),
        (Format::SevenZ, ".7z", "7z: the smallest"),
        (Format::TarGz, ".tar.gz", "TAR.GZ"),
        (Format::TarXz, ".tar.xz", "TAR.XZ"),
        (Format::TarZst, ".tar.zst", "TAR.ZST: the fastest"),
    ];

    fn end(self) -> &'static str {
        Format::ALL[self as usize].1
    }
}

/// Files up to this size are packed in memory, many at once.
const SMALL: u64 = 32 << 20;
/// Already compressed: trying again only takes time.
const PACKED: [&str; 26] = [
    "jpg", "jpeg", "png", "gif", "webp", "heic", "avif", "jxl", "mp4", "mkv", "mov", "webm", "mp3", "flac", "ogg",
    "m4a", "aac", "zip", "7z", "rar", "gz", "xz", "zst", "docx", "xlsx", "pptx",
];

struct Entry {
    path: PathBuf,
    /// With `/`, as archives have it.
    name: String,
    folder: bool,
    size: u64,
}

fn collect(path: &Path, name: String, entries: &mut Vec<Entry>) -> Res<()> {
    let meta = std::fs::symlink_metadata(path).map_err(say(path))?;
    if meta.is_symlink() {
        return Ok(());
    }
    entries.push(Entry { path: path.into(), name: name.clone(), folder: meta.is_dir(), size: meta.len() });
    if meta.is_dir() {
        for entry in std::fs::read_dir(path).map_err(say(path))? {
            let entry = entry.map_err(say(path))?;
            collect(&entry.path(), format!("{name}/{}", entry.file_name().to_string_lossy()), entries)?;
        }
    }
    Ok(())
}

/// A file that is opened when its turn comes and closed after it, telling the job how far it is.
struct Lazy<'a> {
    path: &'a Path,
    file: Option<File>,
    over: bool,
    job: &'a Job,
}

impl<'a> Lazy<'a> {
    fn new(path: &'a Path, job: &'a Job) -> Self {
        Lazy { path, file: None, over: false, job }
    }
}

impl Read for Lazy<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.over {
            return Ok(0);
        }
        let file = match &mut self.file {
            Some(file) => file,
            None => self.file.insert(File::open(self.path)?),
        };
        let count = file.read(buffer)?;
        if count == 0 {
            (self.over, self.file) = (true, None);
        }
        self.job.step(count as u64)?;
        Ok(count)
    }
}

fn options(modified: Option<std::time::SystemTime>) -> SimpleFileOptions {
    let mut options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    if let Some([year, rest @ ..]) = modified.and_then(fast_common::text::to_local) {
        let [month, day, hour, minute, second] = rest.map(|v| v as u8);
        if let Ok(time) = zip::DateTime::from_date_and_time(year, month, day, hour, minute, second) {
            options = options.last_modified_time(time);
        }
    }
    options
}

fn add<W: Write + Seek>(archive: &mut ZipWriter<W>, e: &Entry, job: &Job) -> Res<()> {
    let mut options = options(std::fs::metadata(&e.path).and_then(|m| m.modified()).ok());
    if e.folder {
        return archive.add_directory(&e.name, options).map_err(say(&e.path));
    }
    let extension = e.path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    if PACKED.contains(&&*extension) {
        options = options.compression_method(CompressionMethod::Stored);
    }
    archive.start_file(&e.name, options.large_file(e.size >= u32::MAX as u64)).map_err(say(&e.path))?;
    pour(&mut Lazy::new(&e.path, job), archive).map(|_| ()).map_err(say(&e.path))
}

fn add_all<W: Write + Seek>(archive: &mut ZipWriter<W>, entries: &[Entry], target: &Path, job: &Job) -> Res<()> {
    let mut rest = entries;
    while !rest.is_empty() {
        // as many small files as fit into the memory for them, packed at the same time
        let mut bytes = 0;
        let fits = |e: &&Entry| {
            bytes += e.size;
            e.size <= SMALL && bytes <= SMALL * 8
        };
        let count = rest.iter().take_while(fits).count();
        if count == 0 {
            add(archive, &rest[0], job)?;
            rest = &rest[1..];
        } else {
            let pieces: Vec<Cursor<Vec<u8>>> = rest[..count]
                .par_chunks(count.div_ceil(rayon::current_num_threads() * 4))
                .map(|chunk| {
                    let mut piece = ZipWriter::new(Cursor::new(Vec::new()));
                    chunk.iter().try_for_each(|e| add(&mut piece, e, job))?;
                    piece.finish().map_err(say(target))
                })
                .collect::<Res<_>>()?;
            for piece in pieces {
                archive.merge_archive(ZipArchive::new(piece).map_err(say(target))?).map_err(say(target))?;
            }
            rest = &rest[count..];
        }
    }
    Ok(())
}

/// Compresses pieces of what is written on all cores. Each is whole by itself, and gzip and Zstandard allow any number of
/// them after each other.
struct Pieces<W: Write> {
    to: W,
    full: Vec<Vec<u8>>,
    now: Vec<u8>,
    squeeze: fn(&[u8]) -> Vec<u8>,
}

const PIECE: usize = 4 << 20;

impl<W: Write> Pieces<W> {
    fn new(to: W, squeeze: fn(&[u8]) -> Vec<u8>) -> Self {
        Pieces { to, full: Vec::new(), now: Vec::with_capacity(PIECE), squeeze }
    }

    fn out(&mut self) -> io::Result<()> {
        let done: Vec<Vec<u8>> = self.full.par_iter().map(|p| (self.squeeze)(p)).collect();
        self.full.clear();
        done.iter().try_for_each(|p| self.to.write_all(p))
    }

    fn finish(mut self) -> io::Result<W> {
        let last = std::mem::take(&mut self.now);
        self.full.push(last);
        self.out()?;
        Ok(self.to)
    }
}

impl<W: Write> Write for Pieces<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = bytes.len().min(PIECE - self.now.len());
        self.now.extend_from_slice(&bytes[..count]);
        if self.now.len() == PIECE {
            self.full.push(std::mem::replace(&mut self.now, Vec::with_capacity(PIECE)));
            if self.full.len() >= rayon::current_num_threads() {
                self.out()?;
            }
        }
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn gz(piece: &[u8]) -> Vec<u8> {
    let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(6));
    let _ = out.write_all(piece); // into memory: cannot fail
    out.finish().unwrap_or_default()
}

fn zst(piece: &[u8]) -> Vec<u8> {
    ruzstd::encoding::compress_to_vec(piece, ruzstd::encoding::CompressionLevel::Fastest)
}

fn write_tar<W: Write>(to: W, entries: &[Entry], job: &Job) -> Res<W> {
    let mut tar = tar::Builder::new(to);
    for e in entries {
        let meta = std::fs::metadata(&e.path).map_err(say(&e.path))?;
        let since = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        let mut head = tar::Header::new_gnu();
        head.set_mtime(since.map_or(0, |t| t.as_secs()));
        head.set_entry_type(if e.folder { tar::EntryType::Directory } else { tar::EntryType::Regular });
        head.set_mode(if e.folder { 0o755 } else { 0o644 });
        head.set_size(if e.folder { 0 } else { meta.len() });
        if e.folder {
            tar.append_data(&mut head, format!("{}/", e.name), io::empty()).map_err(say(&e.path))?;
        } else {
            // the size is written before the file: exactly as much has to follow
            let mut file = Lazy::new(&e.path, job).take(meta.len());
            tar.append_data(&mut head, &e.name, &mut file).map_err(say(&e.path))?;
            if file.limit() > 0 {
                return Err(say(&e.path)("It became smaller while it was being packed."));
            }
        }
    }
    tar.into_inner().map_err(|e| e.to_string().into())
}

fn cores(most: usize) -> u32 {
    std::thread::available_parallelism().map_or(4, |n| n.get()).min(most) as u32
}

fn write_seven(to: File, entries: &[Entry], job: &Job) -> Res<()> {
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter, SourceReader, encoder_options::Lzma2Options};
    let fail = |e: sevenz_rust2::Error| Fail::Other(e.to_string());
    let mut seven = ArchiveWriter::new(BufWriter::with_capacity(1 << 20, to)).map_err(fail)?;
    // several cores, each with 16 MB: more would need gigabytes of memory
    seven.set_content_methods(vec![Lzma2Options::from_level_mt(5, cores(12), 16 << 20).into()]);
    let (full, empty): (Vec<&Entry>, Vec<&Entry>) = entries.iter().partition(|e| !e.folder && e.size > 0);
    for e in empty {
        let mut entry = ArchiveEntry::from_path(&e.path, e.name.clone());
        entry.has_stream = false;
        seven.push_archive_entry::<&[u8]>(entry, None).map_err(fail)?;
    }
    if !full.is_empty() {
        let heads = full.iter().map(|e| ArchiveEntry::from_path(&e.path, e.name.clone())).collect();
        let files = full.iter().map(|e| SourceReader::from(Lazy::new(&e.path, job))).collect();
        seven.push_archive_entries(heads, files).map_err(fail)?;
    }
    seven.finish().and_then(|mut f| f.flush()).map_err(|e| e.to_string().into())
}

/// Packs files and folders into a new archive in `inside`, and returns its name.
pub fn pack(files: &[PathBuf], inside: &Path, format: Format, job: &Arc<Job>) -> Res<String> {
    let mut entries = Vec::new();
    for file in files {
        collect(file, file.file_name().unwrap_or_default().to_string_lossy().into_owned(), &mut entries)?;
    }
    job.expect(entries.iter().filter(|e| !e.folder).map(|e| e.size).sum());
    let first = files.first().ok_or("Nothing is selected.".to_string())?;
    let stem = if first.is_dir() { first.file_name() } else { first.file_stem() }.unwrap_or_default().to_string_lossy();
    let name = crate::ops::free_name(inside, &stem, format.end());
    let target = inside.join(&name);
    let file = File::create_new(&target).map_err(say(&target))?;
    let work = |file: File| -> Res<()> {
        let error = say(&target);
        let buffered = |file| BufWriter::with_capacity(1 << 20, file);
        match format {
            Format::Zip => {
                let mut zip = ZipWriter::new(buffered(file));
                add_all(&mut zip, &entries, &target, job)?;
                zip.finish().map_err(say(&target))?.flush().map_err(error)
            }
            Format::SevenZ => write_seven(file, &entries, job),
            Format::TarGz | Format::TarZst => {
                let squeeze = if format == Format::TarGz { gz } else { zst };
                write_tar(Pieces::new(file, squeeze), &entries, job)?.finish().map(|_| ()).map_err(error)
            }
            Format::TarXz => {
                let mut options = lzma_rust2::XzOptions::with_preset(5);
                options.set_block_size(std::num::NonZeroU64::new(16 << 20));
                let xz = lzma_rust2::XzWriterMt::new(buffered(file), options, cores(12)).map_err(say(&target))?;
                write_tar(xz, &entries, job)?.finish().and_then(|mut f| f.flush()).map_err(error)
            }
        }
    };
    if let Err(e) = work(file) {
        let _ = std::fs::remove_file(&target);
        return Err(if job.stopped() { Fail::Stopped } else { e });
    }
    Ok(name)
}

// ---- changing ----

#[derive(Clone, Debug)]
pub enum Change {
    /// Files from the disk into a folder of the archive.
    Add {
        files: Vec<PathBuf>,
        inside: String,
    },
    Delete(Vec<String>),
    /// From the whole way in the archive to a new name.
    Rename(Vec<(String, String)>),
    NewFolder {
        inside: String,
        name: String,
    },
}

fn join(inside: &str, name: &str) -> String {
    if inside.is_empty() { name.into() } else { format!("{inside}\\{name}") }
}

/// A name nothing in this folder of the archive has. `taken`: folded names that will be in it, too.
pub fn free(archive: &Archive, inside: &str, name: &str, taken: &HashSet<String>) -> String {
    let (stem, end) = crate::ops::halves(name);
    let name = |n: u32| if n == 1 { name.to_string() } else { format!("{stem} ({n}){end}") };
    (1..).map(name).find(|n| archive.find(&join(inside, n)).is_none() && !taken.contains(&fold(n))).unwrap()
}

/// Changes a ZIP archive, and returns the names of what is new in it.
pub fn change(path: &Path, change: &Change, job: &Arc<Job>) -> Res<Vec<String>> {
    if !archive::can_change(path) {
        return Err("Only ZIP archives can be changed. Extract this one first.".to_string().into());
    }
    let open = archive::open(path)?;
    let mut gone: HashSet<usize> = HashSet::new();
    let mut renamed: std::collections::HashMap<usize, String> = Default::default();
    let mut add: Vec<Entry> = Vec::new();
    // folders to write by themselves: they are not in the archive or would vanish with their last file
    let mut folders: Vec<String> = Vec::new();
    let mut made = Vec::new();
    match change {
        Change::Add { files, inside } => {
            let mut taken = HashSet::new();
            for file in files {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                let name = free(&open, inside, &name, &taken);
                taken.insert(fold(&name));
                collect(file, join(inside, &name).replace('\\', "/"), &mut add)?;
                made.push(name);
            }
        }
        Change::Delete(names) => {
            gone.extend(open.picked(names).iter().filter_map(|e| e.at));
            folders.extend(names.iter().filter_map(|n| n.rsplit_once('\\')).map(|n| n.0.to_string()));
            folders.retain(|f| !names.iter().any(|n| f == n || f.starts_with(&format!("{n}\\"))));
        }
        Change::Rename(pairs) => {
            for (from, name) in pairs {
                let to = join(from.rsplit_once('\\').map_or("", |n| n.0), name);
                // only capital letters changed: the same thing, not another one
                if fold(&to) != fold(from) && open.find(&to).is_some() {
                    return Err(format!("There is already something called {name}.").into());
                }
                for entry in open.picked(std::slice::from_ref(from)) {
                    let new = format!("{to}{}", &entry.name[from.len()..]).replace('\\', "/");
                    match entry.at {
                        Some(at) => drop(renamed.insert(at, if entry.folder { new + "/" } else { new })),
                        None => folders.push(new),
                    }
                }
                made.push(name.clone());
            }
        }
        Change::NewFolder { inside, name } => {
            let name = free(&open, inside, name, &HashSet::new());
            folders.push(join(inside, &name));
            made.push(name);
        }
    }
    folders.sort();
    folders.dedup();
    if !matches!(change, Change::Rename(_)) {
        folders.retain(|f| open.find(f).is_none_or(|e| e.at.is_none()));
    }

    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let new = path.with_file_name(crate::ops::free_name(path.parent().unwrap_or(path), &format!("{name}.new"), ""));
    let error = |e: zip::result::ZipError| say(path)(e);
    let work = || -> Res<()> {
        let mut old = ZipArchive::new(io::BufReader::new(File::open(path).map_err(say(path))?)).map_err(error)?;
        let kept: u64 = open.entries.iter().filter(|e| !e.folder).filter_map(|e| e.packed).sum();
        job.expect(kept + add.iter().map(|e| e.size).sum::<u64>());
        let mut zip = ZipWriter::new(BufWriter::with_capacity(1 << 20, File::create_new(&new).map_err(say(&new))?));
        zip.set_raw_comment(old.comment().into()).map_err(error)?;
        for at in (0..old.len()).filter(|at| !gone.contains(at)) {
            let entry = old.by_index_raw(at).map_err(error)?;
            let size = entry.entry().compressed_size();
            // as it is, without unpacking and packing it again
            match renamed.get(&at) {
                Some(name) => zip.raw_copy_file_rename(entry, name).map_err(error)?,
                None => zip.raw_copy_file(entry).map_err(error)?,
            }
            job.step(size).map_err(say(path))?;
        }
        for folder in &folders {
            let now = options(Some(std::time::SystemTime::now()));
            zip.add_directory(folder.replace('\\', "/"), now).map_err(error)?;
        }
        add_all(&mut zip, &add, path, job)?;
        let file = zip.finish().map_err(error)?.into_inner().map_err(|e| say(path)(e.into_error()))?;
        file.sync_all().map_err(say(path))
    };
    let swap = || -> Res<()> {
        if matches!(change, Change::Delete(_)) {
            // what was deleted can be got back: the old archive goes to the recycle bin
            let zone = std::fs::read(format!("{}:Zone.Identifier", path.display())).ok();
            if let Some(zone) = zone {
                let _ = std::fs::write(format!("{}:Zone.Identifier", new.display()), zone);
            }
            // tests leave nothing in the recycle bin
            let gone = if cfg!(test) {
                std::fs::remove_file(path).is_ok()
            } else {
                fast_common::shell::recycle(HWND::default(), &[path.to_path_buf()])
            };
            if !gone || path.exists() {
                return Err("The archive is in use, so it was not changed.".to_string().into());
            }
            return std::fs::rename(&new, path).map_err(say(path));
        }
        // keeps who may read it, and where it came from
        let (old, new) = (HSTRING::from(path), HSTRING::from(new.as_path()));
        unsafe { ReplaceFileW(&old, &new, None, REPLACE_FILE_FLAGS(0), None, None) }.map_err(|e| say(path)(e.message()))
    };
    let result = work().and_then(|_| swap());
    archive::changed(path);
    if let Err(e) = result {
        if path.exists() {
            let _ = std::fs::remove_file(&new);
        }
        return Err(if job.stopped() { Fail::Stopped } else { e });
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `FAST_FILES_PACK=<folder> cargo test -p fast-files --release -- packs_quickly --nocapture --ignored`
    #[test]
    #[ignore = "measures"]
    fn packs_quickly() {
        let Some(folder) = std::env::var_os("FAST_FILES_PACK").map(PathBuf::from) else { return };
        let into = std::env::temp_dir();
        // the first one also reads the files for the first time
        for (format, end, _) in [Format::ALL[0]].into_iter().chain(Format::ALL) {
            let start = std::time::Instant::now();
            let name = pack(std::slice::from_ref(&folder), &into, format, &Job::silent()).unwrap();
            let took = start.elapsed();
            let size = std::fs::metadata(into.join(&name)).unwrap().len();
            println!("{end}: {:.0} ms, {size} bytes", took.as_secs_f64() * 1000.0);
            std::fs::remove_file(into.join(name)).unwrap();
        }
    }
}
