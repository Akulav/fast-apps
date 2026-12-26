//! Makes the image of a disk with deleted files on it, to try Fast File Recovery without a disk:
//! `cargo run -p fast-recovery --example disk -- D:\test.img [folder with files to delete on it]`
use std::io::{Cursor, Write};
use std::path::PathBuf;

const SIZE: usize = 96 << 20;

fn main() {
    let mut arguments = std::env::args_os().skip(1).map(PathBuf::from);
    let to = arguments.next().expect("where to?");
    let samples = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/samples");
    let from = [Some(samples.into()), arguments.next()];
    let mut disk = vec![0u8; SIZE];
    let options = fatfs::FormatVolumeOptions::new().fat_type(fatfs::FatType::Fat32).bytes_per_cluster(512);
    fatfs::format_volume(Cursor::new(&mut disk[..]), options.volume_label(*b"HOLIDAY    ")).unwrap();
    {
        let system = fatfs::FileSystem::new(Cursor::new(&mut disk[..]), fatfs::FsOptions::new()).unwrap();
        let root = system.root_dir();
        root.create_file("still here.txt").unwrap().write_all(b"not deleted").unwrap();
        for (folder, from) in ["samples", "more"].iter().zip(from).filter_map(|(f, from)| Some((f, from?))) {
            let folder = root.create_dir(folder).unwrap();
            let files: Vec<PathBuf> = std::fs::read_dir(from).unwrap().map(|e| e.unwrap().path()).collect();
            let name = |f: &PathBuf| f.file_name().unwrap().to_string_lossy().into_owned();
            for file in files.iter().filter(|f| f.is_file()) {
                folder.create_file(&name(file)).unwrap().write_all(&std::fs::read(file).unwrap()).unwrap();
            }
            for file in files.iter().filter(|f| f.is_file()) {
                folder.remove(&name(file)).unwrap();
            }
        }
    }
    std::fs::write(to, disk).unwrap();
}
