//! Reading an NTFS drive's own list of files, the master file table (MFT), and its journal of changes. Listing a
//! million files folder by folder takes minutes; this takes seconds, but only the system may do it. Nothing is written.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::sync_channel;

use rayon::prelude::*;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_NO_BUFFERING};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::*;

use crate::index::{Index, Record};

/// The number of a drive's top folder in its MFT. The first 24 are NTFS' own.
pub const ROOT: u32 = 5;
const OWN: u32 = 24;
const END: u32 = 0xffff_ffff;

type Res<T> = Result<T, String>;

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?))
}
fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?))
}
fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(d.get(at..at + 8)?.try_into().ok()?))
}
/// A reference to a file: 48 bits of number, 16 of how often the number was used again.
fn number(reference: u64) -> Option<u32> {
    u32::try_from(reference & 0xffff_ffff_ffff).ok()
}

/// What one record of the MFT says. A file with many names or pieces has several records.
#[derive(Debug, Default)]
struct Parsed {
    record: Record,
    /// The file this record belongs to, if it is not the file's first.
    base: Option<u32>,
    /// Its other records, if it lists them here.
    others: Vec<u32>,
    /// It has a list of other records, here or elsewhere.
    listed: bool,
}

/// Puts back the two bytes at the end of each 512 that NTFS replaced to notice half-written records.
fn repair(record: &mut [u8]) -> Option<()> {
    let (at, count) = (u16_at(record, 4)? as usize, u16_at(record, 6)? as usize);
    let mark = u16_at(record, at)?;
    for i in 1..count {
        let end = i * 512 - 2;
        if u16_at(record, end)? != mark {
            return None;
        }
        let original = u16_at(record, at + i * 2)?;
        record[end..end + 2].copy_from_slice(&original.to_le_bytes());
    }
    Some(())
}

struct Attribute<'a> {
    kind: u32,
    named: bool,
    data: &'a [u8],
    /// The content, if it is in the record itself.
    value: Option<&'a [u8]>,
}

fn attributes(record: &[u8]) -> impl Iterator<Item = Attribute<'_>> {
    let mut at = u16_at(record, 0x14).unwrap_or(u16::MAX) as usize;
    std::iter::from_fn(move || {
        let kind = u32_at(record, at)?;
        let length = u32_at(record, at + 4)? as usize;
        if kind == END || length < 16 {
            return None;
        }
        let data = record.get(at..at + length)?;
        at += length;
        let value = (data[8] == 0).then(|| {
            let (size, start) = (u32_at(data, 16)? as usize, u16_at(data, 20)? as usize);
            data.get(start..start.checked_add(size)?)
        });
        Some(Attribute { kind, named: data[9] != 0, data, value: value.flatten() })
    })
}

fn parse(id: u32, record: &[u8]) -> Option<Parsed> {
    let flags = u16_at(record, 0x16)?;
    if !record.starts_with(b"FILE") || flags & 1 == 0 {
        return None; // deleted
    }
    let base = u64_at(record, 0x20)?;
    let mut p = Parsed { base: (base != 0).then(|| number(base)).flatten(), ..Default::default() };
    let r = &mut p.record;
    (r.id, r.folder) = (p.base.unwrap_or(id), flags & 2 != 0);
    for a in attributes(record) {
        match (a.kind, a.value) {
            // times and attributes
            (0x10, Some(v)) => {
                r.modified = u64_at(v, 8)?;
                r.attributes = u32_at(v, 32)?;
            }
            // where the other records are
            (0x20, value) => {
                p.listed = true;
                p.others = value.map(listed).unwrap_or_default();
            }
            // a name; those of the old 8.3 kind (2) stand next to a real one
            (0x30, Some(v)) if v.get(65) != Some(&2) => {
                let length = *v.get(64)? as usize * 2;
                let name: Vec<u16> =
                    v.get(66..66 + length)?.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
                r.names.push((number(u64_at(v, 0)?)?, String::from_utf16_lossy(&name)));
            }
            // the content; a named one is an extra stream, which only takes space
            (0x80, Some(v)) => {
                if !a.named {
                    r.size = v.len() as u64;
                }
            }
            (0x80, None) if u64_at(a.data, 16)? == 0 => {
                // compressed and sparse files say in another place what they really take
                let squeezed = u16_at(a.data, 34)? != 0;
                r.disk += u64_at(a.data, if squeezed { 64 } else { 40 })?;
                if !a.named {
                    r.size = u64_at(a.data, 48)?;
                }
            }
            _ => {}
        }
    }
    if r.folder {
        r.attributes |= FILE_ATTRIBUTE_DIRECTORY.0;
    }
    Some(p)
}

/// The records a list of attributes points to.
fn listed(mut list: &[u8]) -> Vec<u32> {
    let mut found = Vec::new();
    while let (Some(length), Some(reference)) = (u16_at(list, 4), u64_at(list, 16)) {
        found.extend(number(reference));
        let Some(rest) = list.get(length.max(1) as usize..) else { break };
        list = rest;
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// Adds what another record says about the same file.
fn merge(to: &mut Record, from: Record) {
    to.names.extend(from.names);
    to.size = to.size.max(from.size);
    to.disk += from.disk;
}

/// A piece of a file on the disk: first cluster and how many. `None`: a hole.
type Run = (Option<u64>, u64);

/// Where a file's content is.
fn runs(attribute: &[u8]) -> Option<Vec<Run>> {
    let mut at = u16_at(attribute, 32)? as usize;
    let (mut runs, mut cluster) = (Vec::new(), 0i64);
    loop {
        let sizes = *attribute.get(at)?;
        if sizes == 0 {
            return Some(runs);
        }
        let (length_size, offset_size) = ((sizes & 15) as usize, (sizes >> 4) as usize);
        if length_size > 8 || offset_size > 8 {
            return None;
        }
        let read = |from: usize, size: usize| {
            let mut bytes = [0; 8];
            bytes[..size].copy_from_slice(attribute.get(from..from + size)?);
            Some(bytes)
        };
        let length = u64::from_le_bytes(read(at + 1, length_size)?);
        let offset = i64::from_le_bytes(read(at + 1 + length_size, offset_size)?);
        let unused = 64 - offset_size as u32 * 8;
        if offset_size > 0 {
            cluster += offset << unused >> unused; // small numbers can be negative too
        }
        runs.push(((offset_size > 0).then_some(cluster as u64), length));
        at += 1 + length_size + offset_size;
    }
}

/// Memory as reading past Windows' cache needs it.
struct Aligned {
    data: *mut u8,
    size: usize,
}
unsafe impl Send for Aligned {}

impl Aligned {
    fn layout(size: usize) -> std::alloc::Layout {
        std::alloc::Layout::from_size_align(size, 4096).unwrap()
    }
    fn new(size: usize) -> Self {
        let data = unsafe { std::alloc::alloc_zeroed(Self::layout(size)) };
        assert!(!data.is_null());
        Aligned { data, size }
    }
    fn bytes(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.data, self.size) }
    }
}

impl Drop for Aligned {
    fn drop(&mut self) {
        unsafe { std::alloc::dealloc(self.data, Self::layout(self.size)) };
    }
}

/// An NTFS drive, opened as a whole.
pub struct Drive {
    /// "C:"
    name: String,
    file: File,
    cluster: u64,
    record: usize,
    mft_bytes: u64,
    journal: u64,
    /// Where in the journal to go on.
    next: i64,
}

fn control(file: &File, code: u32, input: &[u8], output: &mut [u8]) -> windows::core::Result<usize> {
    let mut size = 0;
    let given = (!input.is_empty()).then_some(input.as_ptr().cast::<c_void>());
    let (into, room) = (Some(output.as_mut_ptr().cast()), output.len() as u32);
    let handle = HANDLE(file.as_raw_handle());
    unsafe { DeviceIoControl(handle, code, given, input.len() as u32, into, room, Some(&mut size), None)? };
    Ok(size as usize)
}

fn bytes_of<T>(value: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts((value as *const T).cast(), size_of::<T>()) }
}

/// One of Windows' plain structures from the start of a buffer.
fn from_bytes<T: Default>(data: &[u8]) -> T {
    assert!(data.len() >= size_of::<T>());
    unsafe { data.as_ptr().cast::<T>().read_unaligned() }
}

fn open(name: &str) -> Res<File> {
    let mut options = OpenOptions::new();
    options.read(true).custom_flags(FILE_FLAG_NO_BUFFERING.0);
    options.open(format!(r"\\.\{name}")).map_err(|e| format!("{name} can’t be read as a whole: {e}"))
}

fn read_at(file: &File, at: u64, into: &mut [u8]) -> Res<()> {
    let mut done = 0;
    while done < into.len() {
        let read = file.seek_read(&mut into[done..], at + done as u64).map_err(|e| e.to_string())?;
        if read == 0 {
            return Err("The drive ends too early.".into());
        }
        done += read;
    }
    Ok(())
}

/// Where to begin in the journal: a little back, as the newest changes may not be in the MFT on the disk yet.
/// Windows refuses a place in the middle of an entry. No entry crosses a page, so the start of a page is always fine.
fn start(first: i64, next: i64) -> i64 {
    const PAGE: i64 = 4096;
    ((next - (4 << 20)) / PAGE * PAGE).max(first)
}

impl Drive {
    /// `name` as in "C:".
    pub fn open(name: &str) -> Res<Self> {
        let file = open(name)?;
        let mut data = [0; 256];
        control(&file, FSCTL_GET_NTFS_VOLUME_DATA, &[], &mut data).map_err(|e| e.message())?;
        let volume: NTFS_VOLUME_DATA_BUFFER = from_bytes(&data);
        let mut drive = Drive {
            name: name.into(),
            file,
            cluster: volume.BytesPerCluster as u64,
            record: volume.BytesPerFileRecordSegment as usize,
            mft_bytes: volume.MftValidDataLength as u64,
            journal: 0,
            next: 0,
        };
        if !(1024..=65536).contains(&drive.record) || drive.cluster == 0 {
            return Err(format!("{name} has records of an unknown size"));
        }
        drive.open_journal()?;
        Ok(drive)
    }

    /// Finds the end of the journal; everything after it is read as changes. A drive without a journal gets one.
    fn open_journal(&mut self) -> Res<()> {
        let mut data = [0; 128];
        if control(&self.file, FSCTL_QUERY_USN_JOURNAL, &[], &mut data).is_err() {
            let wanted = CREATE_USN_JOURNAL_DATA { MaximumSize: 32 << 20, AllocationDelta: 8 << 20 };
            control(&self.file, FSCTL_CREATE_USN_JOURNAL, bytes_of(&wanted), &mut []).map_err(|e| e.message())?;
            control(&self.file, FSCTL_QUERY_USN_JOURNAL, &[], &mut data).map_err(|e| e.message())?;
        }
        let journal: USN_JOURNAL_DATA_V0 = from_bytes(&data);
        self.journal = journal.UsnJournalID;
        self.next = start(journal.FirstUsn, journal.NextUsn);
        Ok(())
    }

    /// One record, from Windows' memory rather than the disk.
    fn raw(&self, id: u32) -> Option<Vec<u8>> {
        let input = NTFS_FILE_RECORD_INPUT_BUFFER { FileReferenceNumber: id as i64 };
        let mut out = vec![0; self.record + 16];
        let size = control(&self.file, FSCTL_GET_NTFS_FILE_RECORD, bytes_of(&input), &mut out).ok()?;
        // asked for an unused number Windows answers with the used one before it
        (size >= 12 && number(u64_at(&out, 0)?)? == id).then_some(())?;
        out.drain(..12);
        out.truncate(u32_at(&out, 0x18).map(|_| self.record)?);
        Some(out)
    }

    /// Everything about one file, as it is now. None if it is gone.
    pub fn file(&self, id: u32) -> Option<Record> {
        if id < OWN && id != ROOT {
            return None;
        }
        let mut found = parse(id, &self.raw(id)?)?;
        if found.base.is_some() {
            return None;
        }
        for other in found.others.iter().filter(|o| **o != id) {
            if let Some(p) = self.raw(*other).and_then(|r| parse(*other, &r)).filter(|p| p.base == Some(id)) {
                merge(&mut found.record, p.record);
            }
        }
        Some(found.record)
    }

    /// Where the MFT itself is. Its own first record says so, and on a much used drive some more of them.
    fn mft(&self) -> Res<Vec<(u64, u64)>> {
        let unclear = || "The drive’s list of files can’t be found.".to_string();
        let first = self.raw(0).ok_or_else(unclear)?;
        let mut records = Vec::new();
        for a in attributes(&first).filter(|a| a.kind == 0x20) {
            let list = match a.value {
                Some(v) => v.to_vec(),
                None => {
                    let mut list = Vec::new();
                    for (cluster, count) in runs(a.data).ok_or_else(unclear)? {
                        // Windows allows 256 KB for the whole list: more, or nothing, is a damaged drive
                        let size = count.checked_mul(self.cluster).filter(|s| (1..=16 << 20).contains(s));
                        let mut buffer = Aligned::new(size.ok_or_else(unclear)? as usize);
                        read_at(&self.file, cluster.ok_or_else(unclear)? * self.cluster, buffer.bytes())?;
                        list.extend_from_slice(buffer.bytes());
                    }
                    list.truncate(u64_at(a.data, 48).ok_or_else(unclear)? as usize);
                    list
                }
            };
            records.extend(listed(&list).into_iter().filter(|r| *r != 0).filter_map(|r| self.raw(r)));
        }
        records.insert(0, first);
        let mut pieces: Vec<(u64, Vec<Run>)> = Vec::new();
        for record in &records {
            for a in attributes(record).filter(|a| a.kind == 0x80 && !a.named && a.value.is_none()) {
                pieces.push((u64_at(a.data, 16).ok_or_else(unclear)?, runs(a.data).ok_or_else(unclear)?));
            }
        }
        pieces.sort_by_key(|p| p.0);
        let all: Option<Vec<_>> = pieces.into_iter().flat_map(|p| p.1).map(|(at, n)| Some((at?, n))).collect();
        let all = all.ok_or_else(unclear)?;
        if all.iter().map(|r| r.1).sum::<u64>() * self.cluster < self.mft_bytes {
            return Err(unclear());
        }
        Ok(all)
    }

    /// Several readers only help where no arm has to move over a disk.
    fn readers(&self) -> usize {
        let question = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceSeekPenaltyProperty,
            QueryType: PropertyStandardQuery,
            ..Default::default()
        };
        let mut out = [0; 12]; // version, size, and if it has one
        match control(&self.file, IOCTL_STORAGE_QUERY_PROPERTY, bytes_of(&question), &mut out) {
            Ok(size) if size >= 9 && out[8] == 0 => 4,
            _ => 1,
        }
    }

    /// Reads all files into an index. `done` counts up to `self.size()`.
    ///
    /// A few threads read pieces of the disk, each through a handle of its own, as Windows lets one handle do only one
    /// thing at a time. All cores take the pieces apart into small indexes, which are put together here.
    pub fn files(&self, index: &mut Index, done: &AtomicU64) -> Res<()> {
        const PIECE: u64 = 4 << 20;
        // where on the disk, how long, and the number of the first record
        let mut pieces = Vec::new();
        let mut before = 0; // bytes of the MFT
        for (cluster, count) in self.mft()? {
            let (start, length) = (cluster * self.cluster, count * self.cluster);
            let mut at = 0;
            while at < length && before < self.mft_bytes {
                let take = PIECE.min(length - at);
                pieces.push((start + at, take, before));
                (at, before) = (at + take, before + take);
            }
        }
        let readers = self.readers().min(pieces.len());
        let files: Vec<File> = (0..readers).map(|_| open(&self.name)).collect::<Res<_>>()?;
        let (size, cluster, next, pieces) = (self.record, self.cluster, AtomicUsize::new(0), &pieces);
        std::thread::scope(|scope| {
            let (send, read) = sync_channel::<Res<(u64, Aligned)>>(readers + 2);
            for file in files {
                let (send, next) = (send.clone(), &next);
                scope.spawn(move || {
                    while let Some((start, take, before)) = pieces.get(next.fetch_add(1, Relaxed)) {
                        let mut buffer = Aligned::new(*take as usize);
                        let result = read_at(&file, *start, buffer.bytes());
                        let failed = result.is_err();
                        if send.send(result.map(|_| (*before, buffer))).is_err() || failed {
                            return;
                        }
                    }
                });
            }
            drop(send);
            // files that have several records, until all of them were seen
            let mut parts: HashMap<u32, Record> = HashMap::new();
            let mut extra: Vec<Record> = Vec::new();
            for piece in read {
                let (before, mut buffer) = piece?;
                let used = (buffer.size as u64).min(self.mft_bytes - before) as usize;
                let first = (before / size as u64) as u32;
                let made: Vec<_> = buffer.bytes()[..used / size * size]
                    .par_chunks_mut(size * 256)
                    .enumerate()
                    .map(|(chunk, records)| {
                        let mut part = Index::new("", ROOT, cluster);
                        let (mut parts, mut extra) = (Vec::new(), Vec::new());
                        for (i, record) in records.chunks_exact_mut(size).enumerate() {
                            let id = first + (chunk * 256 + i) as u32;
                            let Some(p) = repair(record).and_then(|_| parse(id, record)) else { continue };
                            if p.record.id < OWN && p.record.id != ROOT {
                                continue;
                            }
                            if p.base.is_some() {
                                extra.push(p.record);
                            } else if p.listed {
                                parts.push(p.record);
                            } else {
                                part.put(&p.record);
                            }
                        }
                        (part, parts, extra)
                    })
                    .collect();
                for (part, listed, more) in made {
                    index.append(part);
                    parts.extend(listed.into_iter().map(|r| (r.id, r)));
                    extra.extend(more);
                }
                done.fetch_add(buffer.size as u64, Relaxed);
            }
            for e in extra {
                if let Some(record) = parts.get_mut(&e.id) {
                    merge(record, e);
                }
            }
            parts.values().for_each(|r| index.put(r));
            Ok(())
        })
    }

    pub fn cluster(&self) -> u64 {
        self.cluster
    }

    /// The bytes `files` reads.
    pub fn size(&self) -> u64 {
        self.mft_bytes
    }

    /// Waits for changes and says which files they were about.
    pub fn changes(&mut self) -> Res<HashSet<u32>> {
        let mut changed = HashSet::new();
        self.read_journal(true, &mut changed)?;
        // programs change files many times in a row: collect a moment
        std::thread::sleep(std::time::Duration::from_millis(100));
        while changed.len() < 100_000 && self.read_journal(false, &mut changed)? {}
        Ok(changed)
    }

    /// False if there was nothing new.
    fn read_journal(&mut self, wait: bool, changed: &mut HashSet<u32>) -> Res<bool> {
        let question = READ_USN_JOURNAL_DATA_V0 {
            StartUsn: self.next,
            ReasonMask: u32::MAX,
            ReturnOnlyOnClose: 0,
            Timeout: 0,
            BytesToWaitFor: wait as u64,
            UsnJournalID: self.journal,
        };
        let mut out = vec![0; 1 << 16];
        let size =
            control(&self.file, FSCTL_READ_USN_JOURNAL, bytes_of(&question), &mut out).map_err(|e| e.message())?;
        let next = u64_at(&out, 0).ok_or("An empty answer.")? as i64;
        if next == self.next {
            return Ok(false);
        }
        self.next = next;
        let mut rest = &out[8..size.max(8)];
        while let (Some(length), Some(reference)) = (u32_at(rest, 0), u64_at(rest, 8)) {
            changed.extend(number(reference));
            let Some(after) = rest.get(length.max(8) as usize..) else { break };
            rest = after;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resident(kind: u32, name: &str, value: &[u8]) -> Vec<u8> {
        let mut a = vec![0u8; 24 + name.len() * 2];
        a[..4].copy_from_slice(&kind.to_le_bytes());
        a[9] = name.len() as u8;
        a[10] = 24;
        a[16..20].copy_from_slice(&(value.len() as u32).to_le_bytes());
        let start = a.len() as u16;
        a[20..22].copy_from_slice(&start.to_le_bytes());
        a.extend(value);
        a.resize(a.len().next_multiple_of(8), 0);
        let length = a.len() as u32;
        a[4..8].copy_from_slice(&length.to_le_bytes());
        a
    }

    fn elsewhere(kind: u32, squeezed: Option<u64>, disk: u64, size: u64, runs: &[u8]) -> Vec<u8> {
        let mut a = vec![0u8; 72];
        a[..4].copy_from_slice(&kind.to_le_bytes());
        a[8] = 1;
        a[32] = 72;
        a[34] = squeezed.map_or(0, |_| 4);
        a[40..48].copy_from_slice(&disk.to_le_bytes());
        a[48..56].copy_from_slice(&size.to_le_bytes());
        a[64..72].copy_from_slice(&squeezed.unwrap_or(0).to_le_bytes());
        a.extend(runs);
        a.resize(a.len().next_multiple_of(8), 0);
        let length = a.len() as u32;
        a[4..8].copy_from_slice(&length.to_le_bytes());
        a
    }

    fn name(parent: u64, kind: u8, name: &str) -> Vec<u8> {
        let mut v = vec![0u8; 66];
        v[..8].copy_from_slice(&(parent | 7 << 48).to_le_bytes());
        let units: Vec<u16> = name.encode_utf16().collect();
        (v[64], v[65]) = (units.len() as u8, kind);
        v.extend(units.iter().flat_map(|u| u.to_le_bytes()));
        resident(0x30, "", &v)
    }

    /// A record as it is on the disk, with its sector ends replaced.
    fn record(flags: u16, base: u64, attributes: &[Vec<u8>]) -> Vec<u8> {
        let mut r = vec![0u8; 1024];
        r[..4].copy_from_slice(b"FILE");
        (r[4], r[6], r[0x14], r[0x16]) = (0x30, 3, 0x38, flags as u8);
        r[0x20..0x28].copy_from_slice(&base.to_le_bytes());
        let mut at = 0x38;
        for a in attributes {
            r[at..at + a.len()].copy_from_slice(a);
            at += a.len();
        }
        r[at..at + 4].copy_from_slice(&END.to_le_bytes());
        for (i, end) in [(1, 510), (2, 1022)] {
            let original = [r[end], r[end + 1]];
            r[0x30 + i * 2..0x32 + i * 2].copy_from_slice(&original);
            r[end..end + 2].copy_from_slice(&[9, 9]);
        }
        r[0x30..0x32].copy_from_slice(&[9, 9]);
        r
    }

    fn times(modified: u64, attributes: u32) -> Vec<u8> {
        let mut v = vec![0u8; 48];
        v[8..16].copy_from_slice(&modified.to_le_bytes());
        v[32..36].copy_from_slice(&attributes.to_le_bytes());
        resident(0x10, "", &v)
    }

    #[test]
    fn start_in_the_journal() {
        assert_eq!(start(0x8f5000000, 0x8f74426e8), 0x8f7042000);
        assert_eq!(start(0, 0x9a3ba8), 0x5a3000);
        // a new or a short one: from its beginning
        assert_eq!((start(0, 0), start(0, 0x128a8), start(0x800000, 0x900010)), (0, 0, 0x800000));
    }

    #[test]
    fn a_file() {
        let mut r = record(
            1,
            0,
            &[
                times(77, 0x20),
                name(40, 2, "HOLIDA~1.JPG"),
                name(40, 1, "Holiday ü.jpg"),
                elsewhere(0x80, None, 8192, 5000, &[0x11, 2, 9, 0]),
                resident(0x80, "Zone.Identifier", &[1; 26]),
            ],
        );
        repair(&mut r).unwrap();
        let p = parse(99, &r).unwrap();
        assert_eq!(p.record.names, [(40, "Holiday ü.jpg".to_string())]);
        assert_eq!((p.record.id, p.record.size, p.record.disk, p.record.modified), (99, 5000, 8192, 77));
        assert_eq!((p.record.attributes, p.record.folder, p.base), (0x20, false, None));
    }

    #[test]
    fn compressed_folder_deleted() {
        let mut r = record(1, 0, &[elsewhere(0x80, Some(4096), 1 << 20, 900_000, &[0])]);
        repair(&mut r).unwrap();
        let p = parse(30, &r).unwrap();
        assert_eq!((p.record.size, p.record.disk), (900_000, 4096));
        let folder = parse(30, &record(3, 0, &[name(5, 3, "x")])).unwrap().record;
        assert!(folder.folder && folder.attributes == 0x10);
        assert!(parse(30, &record(0, 0, &[])).is_none());
    }

    #[test]
    fn half_written_and_broken() {
        let mut r = record(1, 0, &[]);
        r[510] = 0;
        assert!(repair(&mut r).is_none());
        // whatever is in a record, reading it must end and stay inside of it
        let good = record(1, 0, &[times(1, 2), name(5, 1, "abc"), elsewhere(0x80, None, 1, 1, &[0x21, 1, 2, 3, 0])]);
        for at in 0..400 {
            for value in [0, 1, 0x7f, 0xff] {
                let mut bad = good.clone();
                bad[at] = value;
                let _ = repair(&mut bad);
                let _ = parse(1, &bad);
                attributes(&bad).for_each(|a| drop((runs(a.data), listed(a.data))));
            }
        }
    }

    #[test]
    fn pieces() {
        let a = elsewhere(0x80, None, 0, 0, &[0x21, 0x10, 0x00, 0x01, 0x11, 0x08, 0xf0, 0x01, 0x04, 0]);
        assert_eq!(runs(&a).unwrap(), [(Some(256), 16), (Some(240), 8), (None, 4)]);
    }

    #[test]
    fn several_records() {
        let entry = |id: u64| {
            let mut e = vec![0u8; 32];
            (e[0], e[4]) = (0x30, 32);
            e[16..24].copy_from_slice(&(id | 3 << 48).to_le_bytes());
            e
        };
        let list = [entry(50), entry(61), entry(50)].concat();
        let first = parse(50, &record(1, 0, &[resident(0x20, "", &list), name(5, 1, "a")])).unwrap();
        assert!(first.listed);
        assert_eq!(first.others, [50, 61]);
        let second = parse(61, &record(1, 50 | 3 << 48, &[name(6, 1, "b")])).unwrap();
        assert_eq!((second.base, second.record.id), (Some(50), 50));
        let mut whole = first.record;
        merge(&mut whole, second.record);
        assert_eq!(whole.names, [(5, "a".to_string()), (6, "b".to_string())]);
    }
}
