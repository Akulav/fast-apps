//! Everything on a disk that is searched can be broken, or made to be. Nothing may panic, hang or ask for a lot of
//! memory. These run with checks for numbers that run over, which a release doesn't have.

mod common;

use common::{Ntfs, exfat, quick};
use fast_recovery::carve::{self, Reader};
use fast_recovery::device::FsType;
use fast_recovery::fs::partition;
use fast_recovery::io::MemSource;
use fast_recovery::signatures;
use std::time::{Duration, Instant};

struct Dice(u64);
impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    /// Changes a few places, mostly near the start, to values that numbers run over with.
    fn damage(&mut self, data: &mut [u8], near: usize) {
        for _ in 0..1 + self.below(4) {
            let reach = if self.below(4) == 0 { data.len() } else { data.len().min(near) };
            let at = self.below(reach);
            let len = [1, 2, 4, 8][self.below(4)].min(data.len() - at);
            match self.below(4) {
                0 => data[at..at + len].fill(0xFF),
                1 => data[at..at + len].fill(0),
                2 => data[at] = [1, 0x7F, 0x80, 0xFE][self.below(4)],
                _ => data[at..at + len].copy_from_slice(&self.next().to_le_bytes()[..len]),
            }
        }
    }
}

#[test]
fn damaged_files() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/samples");
    let samples: Vec<_> = std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()).collect();
    assert!(samples.len() > 20);
    std::thread::scope(|s| {
        for (seed, path) in samples.iter().enumerate() {
            s.spawn(move || {
                let whole = std::fs::read(path).unwrap();
                let whole = &whole[..whole.len().min(256 << 10)];
                let mut dice = Dice(seed as u64 * 977 + 1);
                let begin = Instant::now();
                for round in 0..3000 {
                    let mut data = whole.to_vec();
                    if round > 0 {
                        dice.damage(&mut data, 512);
                    }
                    if round % 5 == 1 {
                        data.truncate(1 + dice.below(whole.len()));
                    }
                    let disk = MemSource::new(data);
                    for sig in signatures::all() {
                        let at = sig.magic_offset as usize;
                        if !sig.magic.iter().any(|m| disk.data.get(at..at + m.len()) == Some(*m)) {
                            continue;
                        }
                        let mut r = Reader::new(&disk, 0, &disk.data);
                        r.reset_limits(64 << 20, Duration::from_secs(2));
                        let asked = Instant::now();
                        if let Some(found) = carve::resolve(sig, &mut r, 0) {
                            assert!(found.len <= disk.data.len() as u64);
                        }
                        assert!(asked.elapsed() < Duration::from_secs(5), "{} {path:?} round {round}", sig.id);
                    }
                    if begin.elapsed() > Duration::from_secs(20) {
                        break;
                    }
                }
            });
        }
    });
}

fn damaged_disks(whole: Vec<u8>, fs: FsType, near: &[usize]) {
    let files = quick(&MemSource::new(whole.clone()), fs.clone()).unwrap();
    assert!(!files.is_empty());
    let mut dice = Dice(5);
    let begin = Instant::now();
    let mut rounds = 0;
    let mut disk = MemSource::new(whole.clone());
    while begin.elapsed() < Duration::from_secs(8) {
        rounds += 1;
        disk.data.copy_from_slice(&whole);
        for _ in 0..1 + dice.below(3) {
            let from = near[dice.below(near.len())];
            dice.damage(&mut disk.data[from..], 1024);
        }
        let asked = Instant::now();
        for file in quick(&disk, fs.clone()).unwrap_or_default() {
            // what is offered can be read
            let total: u64 = file.extents.iter().map(|e| e.1).sum();
            assert_eq!(total, file.size);
            for (at, len) in file.extents.iter().filter(|e| e.0 != u64::MAX) {
                assert!(at + len <= disk.data.len() as u64, "{file:?}");
            }
        }
        partition::detect(&disk);
        assert!(asked.elapsed() < Duration::from_secs(3), "round {rounds}");
    }
    assert!(rounds > 100, "{rounds}");
}

#[test]
fn damaged_ntfs() {
    let table = (Ntfs::TABLE * common::NTFS_CLUSTER) as usize;
    let mut near = vec![0, 0, table, table + 6 * 1024, table + 15 * 1024];
    near.extend((30..41).map(|i| table + i * 1024));
    damaged_disks(Ntfs::sample().data, FsType::Ntfs, &near);
}

#[test]
fn damaged_exfat() {
    let disk = exfat();
    let files = quick(&MemSource::new(disk.clone()), FsType::ExFat).unwrap();
    let names: Vec<_> = files.iter().map(|f| (f.path.as_str(), f.name.as_str(), f.size)).collect();
    assert_eq!(names, [("", "gone.jpg", 9000), ("Old", "inside.jpg", 100)]);
    damaged_disks(disk, FsType::ExFat, &[0, 8 * 512, 64 * 512, 64 * 512 + 8 * 4096]);
}

#[test]
fn damaged_fat() {
    use std::io::{Cursor, Write};
    let mut disk = vec![0u8; 2 << 20];
    let options = fatfs::FormatVolumeOptions::new().bytes_per_cluster(512);
    fatfs::format_volume(Cursor::new(&mut disk[..]), options).unwrap();
    {
        let fs = fatfs::FileSystem::new(Cursor::new(&mut disk[..]), fatfs::FsOptions::new()).unwrap();
        let root = fs.root_dir();
        for folder in ["one", "one/two", "three"] {
            root.create_dir(folder).unwrap();
            for i in 0..5 {
                let name = format!("{folder}/a file with a long name {i}.txt");
                root.create_file(&name).unwrap().write_all(&[i; 3000]).unwrap();
                root.remove(&name).unwrap();
            }
        }
        // folders are only deleted when they are empty
        root.remove("one/two").unwrap();
    }
    let files = quick(&MemSource::new(disk.clone()), FsType::Fat12).unwrap();
    assert!(files.iter().any(|f| f.path.ends_with("two")), "{files:#?}");
    // the start of the disk, its two tables and the folders
    let used = disk.iter().rposition(|b| *b != 0).unwrap();
    damaged_disks(disk, FsType::Fat12, &[0, 0, 512, used / 8, used / 4, used / 2]);
}
