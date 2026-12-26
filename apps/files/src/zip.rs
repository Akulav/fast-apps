//! Packing and unpacking ZIP archives, on all cores. Unpacking always goes into a new folder, so nothing is replaced.

use std::fs::File;
use std::io::{BufReader, BufWriter, Cursor, Read, Seek, Write, copy};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use rayon::prelude::*;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

type Res<T> = Result<T, String>;

/// Files up to this size are packed in memory, many at once.
const SMALL: u64 = 32 << 20;
/// Already compressed: trying again only takes time.
const PACKED: [&str; 26] = [
    "jpg", "jpeg", "png", "gif", "webp", "heic", "avif", "jxl", "mp4", "mkv", "mov", "webm", "mp3", "flac", "ogg",
    "m4a", "aac", "zip", "7z", "rar", "gz", "xz", "zst", "docx", "xlsx", "pptx",
];

fn say<E: std::fmt::Display>(path: &Path) -> impl Fn(E) -> String + '_ {
    move |e| format!("{}: {e}", path.file_name().unwrap_or(path.as_os_str()).to_string_lossy())
}

/// A new name next to others: "Photos", "Photos (2)", …
fn free(inside: &Path, stem: &str, end: &str) -> PathBuf {
    let name = |n: u32| if n == 1 { format!("{stem}{end}") } else { format!("{stem} ({n}){end}") };
    (1..).map(|n| inside.join(name(n))).find(|p| !p.exists()).unwrap()
}

/// Unpacks into a new folder next to the archive, and returns its name.
pub fn unpack(archive: &Path, progress: impl Fn(u32) + Sync) -> Res<String> {
    let open = || -> Res<ZipArchive<BufReader<File>>> {
        let file = File::open(archive).map_err(say(archive))?;
        ZipArchive::new(BufReader::new(file)).map_err(say(archive))
    };
    let mut first = open()?;
    let total: u64 = first.decompressed_size().unwrap_or(0) as u64;
    let inside = archive.parent().ok_or("There is no folder for it.")?;
    let room = fast_common::shell::free_space(inside);
    if room.is_some_and(|room| total > room) {
        return Err(format!("It needs {}, which is more than there is.", fast_common::text::size(total)));
    }
    // a file from the internet stays one after unpacking, so that Windows still warns before running it
    let zone = std::fs::read(format!("{}:Zone.Identifier", archive.display())).ok();

    let target = free(inside, &archive.file_stem().unwrap_or_default().to_string_lossy(), "");
    let (mut folders, mut files) = (vec![target.clone()], Vec::new());
    for at in 0..first.len() {
        let entry = first.by_index_raw(at).map_err(say(archive))?;
        // names that lead out of the folder are refused
        let name = entry.enclosed_name().ok_or("It has a file with a name that is not allowed.")?;
        let path = target.join(name);
        if entry.is_dir() {
            folders.push(path);
        } else if !entry.is_symlink() {
            folders.extend(path.parent().map(Path::to_path_buf));
            files.push((at, path));
        }
    }
    folders.dedup();
    folders.iter().try_for_each(|f| std::fs::create_dir_all(f).map_err(say(f)))?;
    let done = AtomicU64::new(0);
    let work = |archive: &mut Res<ZipArchive<BufReader<File>>>, (at, path): &(usize, PathBuf)| -> Res<()> {
        let archive = archive.as_mut().map_err(|e| e.clone())?;
        let mut entry = archive.by_index(*at).map_err(say(path))?;
        let mut file = File::create_new(path).map_err(say(path))?;
        // never more than the archive promised
        let most = entry.size();
        let written = copy(&mut (&mut entry).take(most), &mut file).map_err(say(path))?;
        if let Some(time) = entry.last_modified().and_then(system_time) {
            let _ = file.set_modified(time);
        }
        drop(file);
        if let Some(zone) = &zone {
            let _ = std::fs::write(format!("{}:Zone.Identifier", path.display()), zone);
        }
        let done = done.fetch_add(written, Relaxed) + written;
        progress((done * 100 / total.max(1)).min(100) as u32);
        Ok(())
    };
    let result: Res<()> = files.par_iter().map_init(open, work).collect();
    if let Err(e) = result {
        // only what was made just now
        let _ = std::fs::remove_dir_all(&target);
        return Err(e);
    }
    Ok(target.file_name().unwrap_or_default().to_string_lossy().into_owned())
}

/// The time in an archive is that of the clock on the wall.
fn system_time(time: zip::DateTime) -> Option<std::time::SystemTime> {
    let part = |v: u8| v as u16;
    fast_common::text::from_local([
        time.year(),
        part(time.month()),
        part(time.day()),
        part(time.hour()),
        part(time.minute()),
        part(time.second()),
    ])
}

struct Entry {
    path: PathBuf,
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

fn add<W: Write + Seek>(archive: &mut ZipWriter<W>, e: &Entry) -> Res<()> {
    let extension = e.path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let packed = PACKED.contains(&&*extension);
    let mut options = SimpleFileOptions::default()
        .compression_method(if packed { CompressionMethod::Stored } else { CompressionMethod::Deflated })
        .large_file(e.size >= u32::MAX as u64);
    let modified = std::fs::metadata(&e.path).and_then(|m| m.modified()).ok();
    if let Some([year, rest @ ..]) = modified.and_then(fast_common::text::to_local) {
        let [month, day, hour, minute, second] = rest.map(|v| v as u8);
        if let Ok(time) = zip::DateTime::from_date_and_time(year, month, day, hour, minute, second) {
            options = options.last_modified_time(time);
        }
    }
    if e.folder {
        return archive.add_directory(&e.name, options).map_err(say(&e.path));
    }
    let mut file = File::open(&e.path).map_err(say(&e.path))?;
    archive.start_file(&e.name, options).map_err(say(&e.path))?;
    copy(&mut file, archive).map(|_| ()).map_err(say(&e.path))
}

/// Packs files and folders into a new archive in `inside`, and returns its name.
pub fn pack(files: &[PathBuf], inside: &Path, progress: impl Fn(u32)) -> Res<String> {
    let mut entries = Vec::new();
    for file in files {
        collect(file, file.file_name().unwrap_or_default().to_string_lossy().into_owned(), &mut entries)?;
    }
    let first = files.first().ok_or("Nothing is selected.")?;
    let stem = if first.is_dir() { first.file_name() } else { first.file_stem() }.unwrap_or_default().to_string_lossy();
    let target = free(inside, &stem, ".zip");
    let result = write(&target, &entries, progress);
    if result.is_err() {
        let _ = std::fs::remove_file(&target);
    }
    result.map(|_| target.file_name().unwrap_or_default().to_string_lossy().into_owned())
}

fn write(target: &Path, entries: &[Entry], progress: impl Fn(u32)) -> Res<()> {
    let file = File::create_new(target).map_err(say(target))?;
    let mut archive = ZipWriter::new(BufWriter::with_capacity(1 << 20, file));
    let (total, mut done) = (entries.iter().map(|e| e.size).sum::<u64>().max(1), 0);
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
            add(&mut archive, &rest[0])?;
            done += rest[0].size;
            rest = &rest[1..];
        } else {
            let pieces: Vec<Cursor<Vec<u8>>> = rest[..count]
                .par_chunks(count.div_ceil(rayon::current_num_threads() * 4))
                .map(|chunk| {
                    let mut piece = ZipWriter::new(Cursor::new(Vec::new()));
                    chunk.iter().try_for_each(|e| add(&mut piece, e))?;
                    piece.finish().map_err(say(target))
                })
                .collect::<Res<_>>()?;
            for piece in pieces {
                archive.merge_archive(ZipArchive::new(piece).map_err(say(target))?).map_err(say(target))?;
            }
            done += rest[..count].iter().map(|e| e.size).sum::<u64>();
            rest = &rest[count..];
        }
        progress((done * 100 / total) as u32);
    }
    archive.finish().map_err(say(target))?.flush().map_err(say(target))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let top = std::env::temp_dir().join(format!("fast-files-zip-{}", std::process::id()));
        let from = top.join("Ordner ü 日本");
        std::fs::create_dir_all(from.join("in/empty")).unwrap();
        let text = "words and words ".repeat(50_000);
        for i in 0..60 {
            std::fs::write(from.join(format!("in/file {i}.txt")), &text[..i * 1000]).unwrap();
        }
        std::fs::write(from.join("photo.jpg"), &text).unwrap();
        let name = pack(&[from.clone(), from.join("photo.jpg")], &top, |_| ()).unwrap();
        assert_eq!(name, "Ordner ü 日本.zip");
        std::fs::write(format!("{}:Zone.Identifier", top.join(&name).display()), "[ZoneTransfer]\r\nZoneId=3\r\n")
            .unwrap();
        // the folder is there already, so it becomes a second one
        let out = unpack(&top.join(&name), |p| assert!(p <= 100)).unwrap();
        assert_eq!(out, "Ordner ü 日本 (2)");
        let back = top.join(&out);
        assert!(back.join("Ordner ü 日本/in/empty").is_dir());
        for i in 0..60 {
            let path = back.join(format!("Ordner ü 日本/in/file {i}.txt"));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text[..i * 1000]);
            assert!(std::fs::read(format!("{}:Zone.Identifier", path.display())).is_ok());
        }
        assert_eq!(std::fs::read_to_string(back.join("photo.jpg")).unwrap(), text);
        let age = |p: &Path| std::fs::metadata(p).unwrap().modified().unwrap();
        let (a, b) = (age(&from.join("photo.jpg")), age(&back.join("photo.jpg")));
        assert!(a.max(b).duration_since(a.min(b)).unwrap().as_secs() <= 2);
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn names_that_lead_out() {
        let top = std::env::temp_dir().join(format!("fast-files-zip-out-{}", std::process::id()));
        std::fs::create_dir_all(&top).unwrap();
        let mut archive = ZipWriter::new(File::create(top.join("bad.zip")).unwrap());
        archive.start_file("../../escaped.txt", SimpleFileOptions::default()).unwrap();
        archive.write_all(b"x").unwrap();
        archive.finish().unwrap();
        let result = unpack(&top.join("bad.zip"), |_| ());
        let left: Vec<_> = std::fs::read_dir(&top).unwrap().flatten().map(|e| e.file_name()).collect();
        assert!(!top.parent().unwrap().join("escaped.txt").exists() && !top.join("escaped.txt").exists());
        assert!(result.is_err() && left == ["bad.zip"], "{result:?} {left:?}");
        assert!(unpack(Path::new("C:\\not there.zip"), |_| ()).is_err());
        std::fs::remove_dir_all(&top).unwrap();
    }
}
