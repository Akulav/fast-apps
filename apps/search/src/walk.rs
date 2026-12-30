//! Listing a drive folder by folder: for exFAT and other drives without NTFS' list of files.

use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use fast_common::text;
use rayon::prelude::*;

use crate::index::{Index, Record};

const FOLDER: u32 = 0x10;
const LINK: u32 = 0x400;
/// What files take on most drives: listing them doesn't tell.
const CLUSTER: u64 = 4096;

/// Name, size, time and attributes.
type Found = (String, u64, u64, u32);

fn list(folder: &Path) -> Vec<Found> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let found = |entry: std::fs::DirEntry| {
        let meta = entry.metadata().ok()?; // comes with the listing: no extra disk access
        let attributes = meta.file_attributes();
        let size = if attributes & FOLDER != 0 { 0 } else { meta.file_size() };
        Some((entry.file_name().to_string_lossy().into_owned(), size, meta.last_write_time(), attributes))
    };
    entries.flatten().filter_map(found).collect()
}

/// Reads everything below `top`. `drive` is how paths begin.
pub fn read(drive: &str, top: &str) -> Index {
    let mut index = Index::new(drive, 0, CLUSTER);
    let root = Record { id: 0, folder: true, names: vec![(0, ".".into())], attributes: 0x10, ..Default::default() };
    index.put(&root);
    // one level of folders after the other, each level on all cores
    let (mut next, mut open) = (1, vec![(0, PathBuf::from(top))]);
    while !open.is_empty() {
        let mut below = Vec::new();
        // in parts, so that a level with very many folders doesn't fill the memory
        for part in open.chunks(4096) {
            let listed: Vec<Vec<Found>> = part.par_iter().map(|(_, folder)| list(folder)).collect();
            for ((parent, folder), files) in part.iter().zip(listed) {
                for (name, size, modified, attributes) in files {
                    let is_folder = attributes & FOLDER != 0;
                    // a link to another folder would be read twice, or for ever
                    if is_folder && attributes & LINK == 0 {
                        below.push((next, folder.join(&name)));
                    }
                    index.put(&Record {
                        id: next,
                        folder: is_folder,
                        names: vec![(*parent, name)],
                        size,
                        disk: size.next_multiple_of(CLUSTER),
                        modified,
                        attributes,
                    });
                    next += 1;
                }
            }
        }
        open = below;
    }
    index.pack(true);
    index
}

pub fn summary(index: &Index) -> String {
    format!("{}: {} files, {} folders", index.drive, text::count(index.files), text::count(index.folders))
}
