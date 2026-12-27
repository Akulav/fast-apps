//! A small NTFS disk made by hand, with what is hard about it: a table in pieces, files in pieces, deleted folders.

mod common;

use common::{NTFS_CLUSTER as CLUSTER, Ntfs, quick};
use fast_recovery::carve::Confidence;
use fast_recovery::device::FsType;
use fast_recovery::fs::QuickFile;
use fast_recovery::io::{BlockRead, FaultyReader, MemSource};

fn find<'a>(files: &'a [QuickFile], name: &str) -> &'a QuickFile {
    files.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("{name} is missing: {files:#?}"))
}

fn scan(disk: impl BlockRead) -> Vec<QuickFile> {
    quick(&disk, FsType::Ntfs).unwrap()
}

#[test]
fn deleted_files_are_found_where_they_were() {
    let files = scan(MemSource::new(Ntfs::sample().data));
    let photo = find(&files, "photo.jpg");
    assert_eq!((photo.path.as_str(), photo.size), ("Holiday", 10_000));
    assert_eq!(photo.extents, vec![(200 * CLUSTER, 8192), (300 * CLUSTER, 1808)]);
    assert_eq!(photo.confidence, Confidence::High);
    // the folder went with it: its record has been let go, which counts its number up
    assert_eq!(find(&files, "in-deleted-folder.txt").path, "Old");
    assert_eq!(find(&files, "in-deleted-folder.txt").inline.as_deref(), Some(&b"hello"[..]));
    // that record is another folder's by now
    assert_eq!(find(&files, "in-replaced-folder.txt").path, "$Orphaned");
    assert!(!files.iter().any(|f| f.name == "kept.txt"));
}

#[test]
fn a_file_whose_end_was_overwritten_is_not_sure() {
    // far behind its first clusters
    assert_eq!(find(&scan(MemSource::new(Ntfs::sample().data)), "large.bin").confidence, Confidence::Low);
}

#[test]
fn files_and_tables_in_many_pieces() {
    let files = scan(MemSource::new(Ntfs::sample().data));
    // the second half of its runs is in another record
    let video = find(&files, "video.mp4");
    assert_eq!(video.extents, vec![(400 * CLUSTER, 8192), (500 * CLUSTER, 4096)]);
    // here that record belongs to something else by now: half a file isn't shown as a whole one
    assert!(!files.iter().any(|f| f.name == "half-gone.mp4"));
    // this one is in the part of the table that only a further record tells about
    assert_eq!(find(&files, "far.txt").inline.as_deref(), Some(&b"far away"[..]));
}

#[test]
fn bad_sectors_in_the_table() {
    let disk = Ntfs::sample().data;
    // where the first records are: they are there twice
    let at = Ntfs::TABLE * CLUSTER;
    let files =
        scan(FaultyReader { inner: MemSource::new(disk.clone()), bad: std::iter::once(at..at + 512).collect() });
    assert_eq!(find(&files, "far.txt").path, "");
    // in the middle of it: only what is there is lost
    let at = at + 25 * 1024;
    let files = scan(FaultyReader { inner: MemSource::new(disk), bad: std::iter::once(at..at + 512).collect() });
    assert_eq!(find(&files, "far.txt").path, "");
    assert!(find(&files, "photo.jpg").size > 0);
}
