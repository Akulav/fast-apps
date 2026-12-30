//! What is in a folder and how much space it takes: from the search service at once, or by walking through it.

use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use fast_common::search::{Node, Reply, Request, ask};
use rayon::prelude::*;

const FOLDER: u32 = 0x10;
const LINK: u32 = 0x400;
/// Files that are only in the cloud take no space here.
const ELSEWHERE: u32 = 0x40_0000 | 0x1000;

/// How far a walk is, and the way to stop it.
#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    /// Folders Windows did not let us look into.
    pub closed: AtomicU64,
    pub stop: AtomicBool,
}

#[derive(Debug)]
pub struct Found {
    pub node: Node,
    /// It came from the service.
    pub instant: bool,
}

/// Reads a folder. None if it was stopped or can't be read. `detail`: also list files too small to see on a whole drive.
pub fn read(folder: &Path, detail: bool, progress: &Arc<Progress>) -> Option<Found> {
    let text = folder.to_string_lossy().into_owned();
    if let Ok(Reply::Tree(node)) = ask(&Request::Tree { folder: text.clone(), limit: 10_000 }) {
        return Some(Found { node, instant: true });
    }
    std::fs::read_dir(folder).ok()?;
    let smallest = if detail { 0 } else { 64 << 10 };
    // folders can be nested deeper than a normal stack allows
    let pool = rayon::ThreadPoolBuilder::new().stack_size(32 << 20).build().ok()?;
    let node = pool.install(|| walk(folder.to_path_buf(), text, smallest, progress));
    (!progress.stop.load(Relaxed)).then_some(Found { node, instant: false })
}

fn walk(path: PathBuf, name: String, smallest: u64, progress: &Progress) -> Node {
    let mut node = Node { name, folder: true, ..Default::default() };
    if progress.stop.load(Relaxed) {
        return node;
    }
    let Ok(entries) = std::fs::read_dir(&path) else {
        progress.closed.fetch_add(1, Relaxed);
        return node;
    };
    let mut folders = Vec::new();
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue }; // comes with the listing: no extra disk access
        let (attributes, name) = (meta.file_attributes(), entry.file_name().to_string_lossy().into_owned());
        if attributes & FOLDER != 0 {
            // what is behind a link belongs to where it really is
            if attributes & LINK == 0 {
                folders.push((entry.path(), name));
            }
            continue;
        }
        let size = if attributes & ELSEWHERE != 0 { 0 } else { meta.file_size().next_multiple_of(4096) };
        node.size += size;
        node.files += 1;
        if size > smallest {
            node.children.push(Node { name, size, files: 1, ..Default::default() });
        }
    }
    progress.files.fetch_add(node.files, Relaxed);
    progress.bytes.fetch_add(node.size, Relaxed);
    let inside: Vec<Node> = folders.into_par_iter().map(|(path, name)| walk(path, name, smallest, progress)).collect();
    for folder in inside {
        node.size += folder.size;
        node.files += folder.files;
        if folder.size > smallest {
            node.children.push(folder);
        }
    }
    node.children.sort_unstable_by_key(|c| std::cmp::Reverse(c.size));
    node
}

/// The folder some steps below another.
pub fn follow<'a>(top: &'a Node, steps: &[String]) -> Option<&'a Node> {
    steps.iter().try_fold(top, |node, step| node.children.iter().find(|c| c.name == *step))
}

fn follow_mut<'a>(top: &'a mut Node, steps: &[String]) -> Option<&'a mut Node> {
    steps.iter().try_fold(top, |node, step| node.children.iter_mut().find(|c| c.name == *step))
}

/// The largest files somewhere below a folder, the largest first: the steps to each, and its size.
pub fn largest(top: &Node, most: usize) -> Vec<(Vec<String>, u64)> {
    // what is already sure to be among them
    let mut found: Vec<(Vec<&str>, u64)> = Vec::new();
    let mut waiting: Vec<(Vec<&str>, &Node)> = vec![(Vec::new(), top)];
    while let Some((steps, folder)) = waiting.pop() {
        for child in &folder.children {
            // the children are sorted: what follows is smaller still
            if found.len() == most && found.last().is_some_and(|f| child.size <= f.1) {
                break;
            }
            let steps: Vec<&str> = steps.iter().copied().chain([child.name.as_str()]).collect();
            if child.folder {
                waiting.push((steps, child));
            } else {
                let at = found.partition_point(|f| f.1 >= child.size);
                found.insert(at, (steps, child.size));
                found.truncate(most);
            }
        }
    }
    found.into_iter().map(|(steps, size)| (steps.into_iter().map(String::from).collect(), size)).collect()
}

/// Puts newer knowledge about a folder in its place. The folders above keep their sizes in step.
pub fn replace(top: &mut Node, steps: &[String], mut with: Node) {
    let Some(old) = follow(top, steps) else { return };
    let (size, files) = (with.size as i64 - old.size as i64, with.files as i64 - old.files as i64);
    with.name = old.name.clone();
    change(top, steps, size, files);
    if let Some(place) = follow_mut(top, steps) {
        *place = with;
    }
}

/// Takes out something that was deleted.
pub fn remove(top: &mut Node, steps: &[String]) {
    let (Some(gone), Some((name, above))) = (follow(top, steps), steps.split_last()) else { return };
    let (size, files) = (gone.size as i64, gone.files as i64);
    change(top, above, -size, -files);
    if let Some(folder) = follow_mut(top, above) {
        folder.children.retain(|c| c.name != *name);
    }
}

fn change(top: &mut Node, steps: &[String], size: i64, files: i64) {
    for depth in 0..=steps.len() {
        if let Some(node) = follow_mut(top, &steps[..depth]) {
            node.size = node.size.saturating_add_signed(size);
            node.files = node.files.saturating_add_signed(files);
        }
    }
}

/// What a file is, for its colour. Four at most: any two can touch on the map, and more would not be told apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Media,
    Packed,
    Programs,
    Other,
}

impl Kind {
    pub const ALL: [(Kind, &str); 4] = [
        (Kind::Media, "Photos, videos, music"),
        (Kind::Packed, "Archives, disk images"),
        (Kind::Programs, "Programs"),
        (Kind::Other, "Everything else"),
    ];

    pub fn of(name: &str) -> Kind {
        let extension = name.rsplit_once('.').map(|e| e.1.to_ascii_lowercase()).unwrap_or_default();
        match extension.as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "avif" | "jxl" | "bmp" | "tif" | "tiff"
            | "psd" | "dng" | "cr2" | "cr3" | "nef" | "arw" | "raf" | "orf" | "rw2" | "mp4" | "mkv" | "mov" | "avi"
            | "webm" | "wmv" | "m4v" | "mpg" | "mpeg" | "m2ts" | "mp3" | "flac" | "wav" | "ogg" | "opus" | "m4a"
            | "aac" | "wma" => Kind::Media,
            "zip" | "7z" | "rar" | "gz" | "xz" | "zst" | "bz2" | "tar" | "tgz" | "cab" | "iso" | "img" | "vhd"
            | "vhdx" | "vmdk" | "vdi" | "qcow2" | "wim" | "esd" | "pak" | "bak" => Kind::Packed,
            "exe" | "dll" | "sys" | "msi" | "msix" | "appx" | "ocx" | "drv" | "pdb" | "lib" | "rlib" | "so" | "jar" => {
                Kind::Programs
            }
            _ => Kind::Other,
        }
    }

    pub fn colour(self, dark: bool) -> u32 {
        match (self, dark) {
            (Kind::Media, false) => 0x257de0,
            (Kind::Media, true) => 0x338ced,
            (Kind::Packed, false) => 0xf47230,
            (Kind::Packed, true) => 0xe76624,
            (Kind::Programs, false) => 0x00b894,
            (Kind::Programs, true) => 0x00a888,
            (Kind::Other, false) => 0x8a93a3,
            (Kind::Other, true) => 0x5c6473,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: u64) -> Node {
        Node { name: name.into(), size, files: 1, ..Default::default() }
    }

    fn steps(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    fn some_tree() -> Node {
        let inner =
            Node { name: "b".into(), folder: true, size: 30, files: 2, children: vec![file("x", 20), file("y", 10)] };
        Node { name: "C:\\".into(), folder: true, size: 80, files: 3, children: vec![file("a", 50), inner] }
    }

    #[test]
    fn the_largest_files() {
        let mut top = some_tree();
        top.children[1].children.insert(0, file("z", 50));
        let names = |most| largest(&top, most).into_iter().map(|f| f.0.join("/")).collect::<Vec<_>>();
        assert_eq!(names(9), ["a", "b/z", "b/x", "b/y"]);
        assert_eq!(names(3), ["a", "b/z", "b/x"]);
        assert!(largest(&Node::default(), 3).is_empty());
    }

    #[test]
    fn removing_and_replacing() {
        let mut top = some_tree();
        remove(&mut top, &steps(&["b", "x"]));
        assert_eq!((top.size, top.files, top.children[1].size, top.children[1].children.len()), (60, 2, 10, 1));
        replace(
            &mut top,
            &steps(&["b"]),
            Node { name: "C:\\b".into(), folder: true, size: 100, files: 9, ..Default::default() },
        );
        assert_eq!((top.size, top.files, top.children[1].name.as_str()), (150, 10, "b"));
        remove(&mut top, &steps(&["not", "there"]));
        remove(&mut top, &[]);
        assert_eq!(top.size, 150);
    }

    #[test]
    fn walking() {
        let top = std::env::temp_dir().join(format!("fast-disk-space-{}", std::process::id()));
        std::fs::create_dir_all(top.join("in/deep")).unwrap();
        std::fs::write(top.join("small.txt"), "x").unwrap();
        std::fs::write(top.join("in/deep/large.bin"), vec![0; 100_000]).unwrap();
        let progress = Progress::default();
        let all = walk(top.clone(), "top".into(), 0, &progress);
        let coarse = walk(top.clone(), "top".into(), 64 << 10, &progress);
        std::fs::remove_dir_all(&top).unwrap();
        assert_eq!((all.size, all.files, all.children.len()), (4096 + 102_400, 2, 2));
        // the small file counts but is not listed
        assert_eq!((coarse.size, coarse.files, coarse.children.len()), (all.size, 2, 1));
        assert_eq!(follow(&all, &steps(&["in", "deep", "large.bin"])).unwrap().size, 102_400);
        assert_eq!(progress.files.load(Relaxed), 4);
    }

    #[test]
    fn kinds() {
        let of = ["a.JPG", "b.tar.gz", "c.dll", "none", ".gitignore"].map(Kind::of);
        assert_eq!(of, [Kind::Media, Kind::Packed, Kind::Programs, Kind::Other, Kind::Other]);
    }
}
