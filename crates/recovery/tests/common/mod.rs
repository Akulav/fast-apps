//! Disks for the tests.
#![allow(dead_code)]

use fast_recovery::device::{FsType, PartitionInfo};
use fast_recovery::error::Result;
use fast_recovery::fs::{QuickFile, ScanControl, scanner_for};
use fast_recovery::io::BlockRead;

pub struct NoCtl;
impl ScanControl for NoCtl {
    fn should_stop(&self) -> bool {
        false
    }
    fn progress(&self, _: f32) {}
}

pub fn quick(disk: &dyn BlockRead, fs: FsType) -> Result<Vec<QuickFile>> {
    let scanner = scanner_for(&fs).unwrap();
    let part = PartitionInfo { index: 0, offset: 0, len: disk.size(), fs, label: None, mount_points: vec![] };
    let mut found = Vec::new();
    scanner.scan(disk, &part, &NoCtl, &mut |f| found.push(f))?;
    Ok(found)
}

pub const NTFS_CLUSTER: u64 = 4096;
const RECORD: usize = 1024;

pub struct Ntfs {
    pub data: Vec<u8>,
}

fn reference(record: u64, seq: u16) -> u64 {
    record | (seq as u64) << 48
}

fn attribute(kind: u32, body: &[u8]) -> Vec<u8> {
    let len = (24 + body.len()).next_multiple_of(8);
    let mut a = vec![0u8; len];
    a[0..4].copy_from_slice(&kind.to_le_bytes());
    a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    a[16..20].copy_from_slice(&(body.len() as u32).to_le_bytes());
    a[20..22].copy_from_slice(&24u16.to_le_bytes());
    a[24..24 + body.len()].copy_from_slice(body);
    a
}

fn name(parent: u64, name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let mut b = vec![0u8; 66];
    b[0..8].copy_from_slice(&parent.to_le_bytes());
    (b[64], b[65]) = (units.len() as u8, 1);
    b.extend(units.iter().flat_map(|u| u.to_le_bytes()));
    attribute(0x30, &b)
}

/// Runs of (first cluster, clusters).
fn data(start_vcn: u64, size: u64, runs: &[(i64, u32)]) -> Vec<u8> {
    let mut list = Vec::new();
    let mut last = 0;
    for (lcn, len) in runs {
        list.push(0x44);
        list.extend(len.to_le_bytes());
        list.extend(((lcn - last) as i32).to_le_bytes());
        last = *lcn;
    }
    list.push(0);
    let len = (64 + list.len()).next_multiple_of(8);
    let mut a = vec![0u8; len];
    a[0..4].copy_from_slice(&0x80u32.to_le_bytes());
    a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    a[8] = 1;
    a[16..24].copy_from_slice(&start_vcn.to_le_bytes());
    a[32..34].copy_from_slice(&64u16.to_le_bytes());
    a[48..56].copy_from_slice(&size.to_le_bytes());
    a[64..64 + list.len()].copy_from_slice(&list);
    a
}

impl Ntfs {
    /// Cluster of the table, of its second piece, and of the copy of its start.
    pub const TABLE: u64 = 16;
    const FAR: u64 = 700;
    const MIRROR: u64 = 900;

    fn record(&mut self, number: u64, seq: u16, flags: u16, base: u64, attributes: &[Vec<u8>]) {
        let mut r = vec![0u8; RECORD];
        r[0..4].copy_from_slice(b"FILE");
        r[4..6].copy_from_slice(&48u16.to_le_bytes());
        r[6..8].copy_from_slice(&3u16.to_le_bytes());
        r[16..18].copy_from_slice(&seq.to_le_bytes());
        r[20..22].copy_from_slice(&56u16.to_le_bytes());
        r[22..24].copy_from_slice(&flags.to_le_bytes());
        r[32..40].copy_from_slice(&base.to_le_bytes());
        let mut at = 56;
        for a in attributes {
            r[at..at + a.len()].copy_from_slice(a);
            at += a.len();
        }
        r[at..at + 4].copy_from_slice(&[0xFF; 4]);
        r[24..28].copy_from_slice(&(at as u32 + 8).to_le_bytes());
        // what was at the end of each sector is kept elsewhere
        r[48..50].copy_from_slice(&[7, 7]);
        for i in 0..2 {
            let end = 512 * (i + 1) - 2;
            let kept = [r[end], r[end + 1]];
            r[50 + 2 * i..52 + 2 * i].copy_from_slice(&kept);
            r[end..end + 2].copy_from_slice(&[7, 7]);
        }
        // 64 records in the first piece of the table
        let at = if number < 64 {
            Self::TABLE * NTFS_CLUSTER + number * RECORD as u64
        } else {
            Self::FAR * NTFS_CLUSTER + (number - 64) * RECORD as u64
        };
        self.data[at as usize..at as usize + RECORD].copy_from_slice(&r);
        if number < 4 {
            let at = (Self::MIRROR * NTFS_CLUSTER) as usize + number as usize * RECORD;
            self.data[at..at + RECORD].copy_from_slice(&r);
        }
    }

    pub fn sample() -> Ntfs {
        const GONE: u16 = 0;
        const THERE: u16 = 1;
        const FOLDER: u16 = 2;
        let root = reference(5, 5);
        let mut n = Ntfs { data: vec![0; 8 << 20] };
        n.data[3..11].copy_from_slice(b"NTFS    ");
        n.data[11..13].copy_from_slice(&512u16.to_le_bytes());
        n.data[13] = 8;
        n.data[48..56].copy_from_slice(&Self::TABLE.to_le_bytes());
        n.data[56..64].copy_from_slice(&Self::MIRROR.to_le_bytes());
        n.data[64] = 0xF6; // records of 1024 bytes
        // The table itself: 80 records, of which it only says where 64 are. Record 15 knows about the others.
        n.record(0, 1, THERE, 0, &[name(root, "$MFT"), data(0, 80 * 1024, &[(16, 16)])]);
        n.record(15, 1, THERE, reference(0, 1), &[data(16, 0, &[(700, 4)])]);
        n.record(5, 5, THERE | FOLDER, 0, &[name(root, ".")]);
        n.record(6, 6, THERE, 0, &[name(root, "$Bitmap"), data(0, 256, &[(600, 1)])]);
        // in use: cluster 1700, in the middle of large.bin
        n.data[600 * 4096 + 1700 / 8] = 1 << (1700 % 8);

        n.record(30, 1, THERE | FOLDER, 0, &[name(root, "Holiday")]);
        n.record(31, 2, GONE, 0, &[name(reference(30, 1), "photo.jpg"), data(0, 10_000, &[(200, 2), (300, 1)])]);
        n.record(32, 1, THERE, 0, &[name(root, "kept.txt"), attribute(0x80, b"kept")]);
        n.record(33, 4, FOLDER | GONE, 0, &[name(root, "Old")]);
        n.record(34, 2, GONE, 0, &[name(reference(33, 3), "in-deleted-folder.txt"), attribute(0x80, b"hello")]);
        n.record(35, 2, GONE, 0, &[name(reference(30, 7), "in-replaced-folder.txt"), attribute(0x80, b"hello")]);
        n.record(36, 2, GONE, 0, &[name(root, "large.bin"), data(0, 600 * 4096, &[(1200, 600)])]);
        n.record(37, 2, GONE, 0, &[name(root, "video.mp4"), data(0, 3 * 4096, &[(400, 2)])]);
        n.record(38, 9, GONE, reference(37, 1), &[data(2, 0, &[(500, 1)])]);
        n.record(39, 5, GONE, 0, &[name(root, "half-gone.mp4"), data(0, 3 * 4096, &[(410, 2)])]);
        n.record(40, 9, GONE, reference(39, 2), &[data(2, 0, &[(510, 1)])]);
        n.record(70, 2, GONE, 0, &[name(root, "far.txt"), attribute(0x80, b"far away")]);
        n
    }
}

/// A small exFAT disk with a deleted file, and one in a deleted folder.
pub fn exfat() -> Vec<u8> {
    const CLUSTER: usize = 4096;
    const HEAP: usize = 64 * 512;
    let mut d = vec![0u8; HEAP + 200 * CLUSTER];
    d[3..11].copy_from_slice(b"EXFAT   ");
    for (at, value) in [(80, 8u32), (84, 8), (88, 64), (92, 200), (96, 2)] {
        d[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    (d[108], d[109]) = (9, 3);
    d[8 * 512 + 8..8 * 512 + 12].fill(0xFF); // the root has one cluster
    let mut put = |cluster: usize, set: usize, name: &str, folder: bool, there: bool, first: u32, size: u64| {
        let at = HEAP + (cluster - 2) * CLUSTER + set * 96;
        let bit = if there { 0x80 } else { 0 };
        let e = &mut d[at..at + 96];
        (e[0], e[1], e[4]) = (5 | bit, 2, if folder { 0x10 } else { 0x20 });
        (e[32], e[33], e[35]) = (0x40 | bit, 3, name.len() as u8);
        e[52..56].copy_from_slice(&first.to_le_bytes());
        e[56..64].copy_from_slice(&size.to_le_bytes());
        e[64] = 0x41 | bit;
        for (i, c) in name.bytes().enumerate() {
            e[66 + 2 * i] = c;
        }
    };
    put(2, 0, "gone.jpg", false, false, 20, 9000);
    put(2, 1, "kept.jpg", false, true, 30, 9000);
    put(2, 2, "Old", true, false, 10, 4096);
    put(2, 3, "too-large.jpg", false, false, 190, 1 << 40);
    put(10, 0, "inside.jpg", false, true, 40, 100);
    d
}
