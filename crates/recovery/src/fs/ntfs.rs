//! NTFS quick scan: `$MFT` records with the in-use flag clear. Names and parent folders come
//! from `$FILE_NAME`, data from `$DATA` runs (exact extents, also for fragmented files) or
//! resident bytes. `$Bitmap` tells whether a deleted file's clusters were reused.

use super::{QuickFile, QuickScanner, ScanControl, clean_name, read_vec};
use crate::carve::Confidence;
use crate::device::PartitionInfo;
use crate::error::{CoreError, Result};
use crate::io::BlockRead;
use crate::util::{filetime_to_unix, le16, le32, le64, utf16le};
use std::collections::HashMap;

pub struct Ntfs;

const ROOT: u64 = 5;

type Runs = Vec<(Option<u64>, u64)>;

fn apply_fixups(rec: &mut [u8]) -> bool {
    let (Some(off), Some(cnt)) = (le16(rec, 4), le16(rec, 6)) else {
        return false;
    };
    let (off, cnt) = (off as usize, cnt as usize);
    if cnt < 2 || off + cnt * 2 > rec.len() {
        return false;
    }
    let stride = rec.len() / (cnt - 1);
    if stride < 256 {
        return false;
    }
    let usn = [rec[off], rec[off + 1]];
    for i in 1..cnt {
        let end = i * stride - 2;
        if end + 2 > rec.len() || rec[end..end + 2] != usn {
            return false;
        }
        rec[end] = rec[off + 2 * i];
        rec[end + 1] = rec[off + 2 * i + 1];
    }
    true
}

pub(crate) fn decode_runs(data: &[u8]) -> Option<Runs> {
    let mut p = 0usize;
    let mut lcn: i64 = 0;
    let mut out = Vec::new();
    while p < data.len() {
        let h = data[p];
        if h == 0 {
            break;
        }
        let ls = (h & 0xF) as usize;
        let os = (h >> 4) as usize;
        p += 1;
        if ls == 0 || ls > 8 || os > 8 || p + ls + os > data.len() {
            return None;
        }
        let mut len = 0u64;
        for i in 0..ls {
            len |= (data[p + i] as u64) << (8 * i);
        }
        p += ls;
        if os == 0 {
            out.push((None, len));
        } else {
            let mut off: i64 = 0;
            for i in 0..os {
                off |= (data[p + i] as i64) << (8 * i);
            }
            if data[p + os - 1] & 0x80 != 0 && os < 8 {
                off -= 1i64 << (8 * os);
            }
            lcn = lcn.checked_add(off)?;
            if lcn < 0 {
                return None;
            }
            out.push((Some(lcn as u64), len));
        }
        p += os;
        if out.len() > 1_000_000 {
            return None;
        }
    }
    Some(out)
}

enum Data {
    Resident(Vec<u8>, usize),
    NonResident { runs: Runs, start_vcn: u64, size: u64, flags: u16 },
}

struct Rec {
    in_use: bool,
    is_dir: bool,
    /// The record (and its sequence number) that this one only holds more attributes of.
    base: Option<(u64, u16)>,
    seq: u16,
    name: Option<(u64, u16, String)>,
    data: Option<Data>,
    created: Option<i64>,
    modified: Option<i64>,
}

/// Record number and sequence number.
fn reference(r: u64) -> (u64, u16) {
    (r & 0xFFFF_FFFF_FFFF, (r >> 48) as u16)
}

/// Whether a record is still what a reference to it meant. NTFS counts the sequence number up when a record is let go,
/// so the one of a deleted folder is one ahead of what the files that were in it say.
fn is_meant(seq: u16, deleted: bool, wanted: u16) -> bool {
    let after = if wanted == u16::MAX { 1 } else { wanted + 1 };
    wanted == 0 || seq == wanted || (deleted && seq == after)
}

fn parse_record(rec: &[u8]) -> Option<Rec> {
    if &rec[0..4] != b"FILE" {
        return None;
    }
    let flags = le16(rec, 22)?;
    let used = (le32(rec, 24)? as usize).min(rec.len());
    let mut r = Rec {
        in_use: flags & 1 != 0,
        is_dir: flags & 2 != 0,
        base: le64(rec, 32).filter(|b| *b != 0).map(reference),
        seq: le16(rec, 16)?,
        name: None,
        data: None,
        created: None,
        modified: None,
    };
    let mut best_ns = u8::MAX;
    let mut p = le16(rec, 20)? as usize;
    for _ in 0..256 {
        let Some(ty) = le32(rec, p) else { break };
        if ty == 0xFFFF_FFFF {
            break;
        }
        let len = le32(rec, p + 4)? as usize;
        if len < 16 || p + len > used {
            break;
        }
        let a = &rec[p..p + len];
        let nonres = a[8] != 0;
        let name_len = a[9];
        let aflags = le16(a, 12)?;
        match (ty, nonres) {
            (0x10, false) => {
                let vo = le16(a, 20)? as usize;
                r.created = le64(a, vo).and_then(filetime_to_unix);
                r.modified = le64(a, vo + 8).and_then(filetime_to_unix);
            }
            (0x30, false) => {
                let vo = le16(a, 20)? as usize;
                let v = a.get(vo..)?;
                let parent = le64(v, 0)?;
                let nlen = *v.get(64)? as usize;
                let ns = *v.get(65)?;
                // Prefer Win32/POSIX names over DOS 8.3 ones (namespace 2).
                let rank = if ns == 2 { 1 } else { 0 };
                if rank < best_ns {
                    best_ns = rank;
                    let name = utf16le(v.get(66..66 + nlen * 2)?);
                    let (parent, seq) = reference(parent);
                    r.name = Some((parent, seq, name));
                }
            }
            (0x80, _) if name_len == 0 => {
                if nonres {
                    let start_vcn = le64(a, 16)?;
                    let ro = le16(a, 32)? as usize;
                    let size = le64(a, 48)?;
                    if let Some(runs) = a.get(ro..).and_then(decode_runs) {
                        r.data = Some(Data::NonResident { runs, start_vcn, size, flags: aflags });
                    }
                } else {
                    let vl = le32(a, 16)? as usize;
                    let vo = le16(a, 20)? as usize;
                    let v = a.get(vo..vo + vl)?;
                    r.data = Some(Data::Resident(v.to_vec(), p + vo));
                }
            }
            _ => {}
        }
        p += len;
    }
    Some(r)
}

struct DirNode {
    parent: u64,
    parent_seq: u16,
    seq: u16,
    deleted: bool,
    name: String,
}

/// One part of a file's runs. The size is only right in the first.
struct Part {
    start_vcn: u64,
    runs: Runs,
    size: u64,
    flags: u16,
}

struct Deleted {
    rec: u64,
    seq: u16,
    rec_disk: u64,
    parent: u64,
    parent_seq: u16,
    name: String,
    data: Option<Data>,
    created: Option<i64>,
    modified: Option<i64>,
}

/// Whether any of `count` clusters from `start` is in use.
fn any_used(bitmap: &[u8], start: u64, count: u64) -> bool {
    let all = bitmap.len() as u64 * 8;
    let end = start.saturating_add(count).min(all);
    let bit = |c: u64| bitmap[(c / 8) as usize] & (1 << (c % 8)) != 0;
    if start >= end {
        return false;
    }
    let (first, last) = (start.next_multiple_of(8).min(end), end / 8 * 8);
    if first >= last {
        return (start..end).any(bit);
    }
    (start..first).any(bit)
        || (last..end).any(bit)
        || bitmap[(first / 8) as usize..(last / 8) as usize].iter().any(|b| *b != 0)
}

impl QuickScanner for Ntfs {
    fn scan(
        &self,
        r: &dyn BlockRead,
        part: &PartitionInfo,
        ctl: &dyn ScanControl,
        out: &mut dyn FnMut(QuickFile),
    ) -> Result<()> {
        let bad = || CoreError::Invalid("The NTFS boot sector is damaged.".into());
        let b = read_vec(r, part.offset, 512).ok_or_else(bad)?;
        let bps = le16(&b, 11).ok_or_else(bad)? as u64;
        let spc_raw = b[13];
        let power = |n: u32| 1u64.checked_shl(n).unwrap_or(0);
        let spc = if spc_raw > 0x80 { power(256 - spc_raw as u32) } else { spc_raw as u64 };
        let cluster = bps.saturating_mul(spc);
        let mft_lcn = le64(&b, 48).ok_or_else(bad)?;
        let mirror_lcn = le64(&b, 56).ok_or_else(bad)?;
        let cpr = b[64] as i8;
        let rec_size = if cpr > 0 { (cpr as u64).saturating_mul(cluster) } else { power(cpr.unsigned_abs() as u32) };
        if !matches!(bps, 512 | 1024 | 2048 | 4096)
            || !cluster.is_power_of_two()
            || cluster > 2 << 20
            || !(512..=65_536).contains(&rec_size)
            || !rec_size.is_power_of_two()
        {
            return Err(bad());
        }
        // Where some clusters are on the disk. None if that is outside the partition.
        let place = |lcn: u64, bytes: u64| -> Option<u64> {
            let at = lcn.checked_mul(cluster)?;
            (at.checked_add(bytes)? <= part.len).then(|| part.offset + at)
        };
        let read_rec = |off: u64| -> Option<Vec<u8>> {
            let mut v = read_vec(r, off, rec_size as usize)?;
            apply_fixups(&mut v).then_some(v)
        };
        let to_extents = |runs: &Runs| -> Vec<(u64, u64)> {
            runs.iter()
                .map(|(lcn, len)| {
                    let bytes = len.saturating_mul(cluster);
                    (lcn.and_then(|l| place(l, bytes)).unwrap_or(u64::MAX), bytes)
                })
                .collect()
        };
        // The first records are there twice, in case the first place can't be read.
        let start = [mft_lcn, mirror_lcn].into_iter().filter_map(|lcn| place(lcn, 4 * rec_size));
        let table = start.filter_map(|at| match parse_record(&read_rec(at)?)?.data? {
            Data::NonResident { runs, start_vcn: 0, size, .. } => Some((to_extents(&runs), size)),
            _ => None,
        });
        let (mut mft_ext, mft_size) = table.into_iter().next().ok_or_else(bad)?;
        // $Bitmap (record 6) for reuse checks.
        let first = mft_ext.first().map(|e| e.0).filter(|at| *at != u64::MAX);
        let bitmap: Vec<u8> = first
            .and_then(|at| parse_record(&read_rec(at + 6 * rec_size)?)?.data)
            .and_then(|data| match data {
                Data::NonResident { runs, size, .. } if size < 512 << 20 => {
                    let mut v = Vec::new();
                    for (off, len) in to_extents(&runs) {
                        let len = len.min(size - v.len() as u64) as usize;
                        if off == u64::MAX {
                            v.resize(v.len() + len, 0);
                        } else {
                            v.extend(read_vec(r, off, len)?);
                        }
                    }
                    Some(v)
                }
                _ => None,
            })
            .unwrap_or_default();

        let total_recs = mft_size / rec_size;
        let mut dirs: HashMap<u64, DirNode> = HashMap::new();
        let mut deleted: Vec<Deleted> = Vec::new();
        // Parts of deleted files, with the sequence number of the record they belong to.
        let mut parts: HashMap<u64, Vec<(u16, Part)>> = HashMap::new();
        let mut recno: u64 = 0;
        const BATCH: u64 = 4 << 20;
        // A table in many pieces is itself described by further records in it: the list grows along the way.
        let mut more: Vec<(u64, Runs)> = Vec::new();
        let mut next = 0;
        while let Some(&(eoff, elen)) = mft_ext.get(next) {
            next += 1;
            if eoff == u64::MAX {
                recno = recno.saturating_add(elen / rec_size);
                continue;
            }
            let mut done = 0u64;
            while done < elen && recno < total_recs {
                if ctl.should_stop() {
                    return Err(CoreError::Cancelled);
                }
                ctl.progress(recno as f32 / total_recs.max(1) as f32);
                let n = (elen - done).min(BATCH);
                let Some(mut batch) = read_vec(r, eoff + done, n as usize) else {
                    recno += n / rec_size;
                    done += n;
                    continue;
                };
                for (k, rec) in batch.chunks_exact_mut(rec_size as usize).enumerate() {
                    let this = recno;
                    recno += 1;
                    if this >= total_recs {
                        break;
                    }
                    // Most records are files that are still there.
                    let flags = u16::from_le_bytes([rec[22], rec[23]]);
                    if flags & 3 == 1 && rec[32..40] == [0; 8] {
                        continue;
                    }
                    if !apply_fixups(rec) {
                        continue;
                    }
                    let Some(p) = parse_record(rec) else {
                        continue;
                    };
                    if let Some((base, seq)) = p.base {
                        if let Some(Data::NonResident { runs, start_vcn, size, flags }) = p.data {
                            if base == 0 && p.in_use {
                                more.push((start_vcn, runs));
                            } else if !p.in_use {
                                parts.entry(base).or_default().push((seq, Part { start_vcn, runs, size, flags }));
                            }
                        }
                        continue;
                    }
                    let Some((parent, parent_seq, name)) = p.name else {
                        continue;
                    };
                    if p.is_dir {
                        dirs.insert(this, DirNode { parent, parent_seq, seq: p.seq, deleted: !p.in_use, name });
                    } else if !p.in_use && this >= 24 {
                        deleted.push(Deleted {
                            rec: this,
                            seq: p.seq,
                            rec_disk: eoff + done + k as u64 * rec_size,
                            parent,
                            parent_seq,
                            name,
                            data: p.data,
                            created: p.created,
                            modified: p.modified,
                        });
                    }
                }
                done += n;
                let known: u64 = mft_ext.iter().map(|e| e.1 / cluster).sum();
                if let Some(i) = more.iter().position(|m| m.0 == known) {
                    mft_ext.extend(to_extents(&more.swap_remove(i).1));
                }
            }
        }

        let mut path_cache: HashMap<(u64, u16), String> = HashMap::new();
        let mut path_of = |mut rec: u64, mut seq: u16| -> String {
            let start = (rec, seq);
            if let Some(p) = path_cache.get(&start) {
                return p.clone();
            }
            let mut names: Vec<String> = Vec::new();
            for _ in 0..64 {
                if rec == ROOT {
                    break;
                }
                match dirs.get(&rec) {
                    Some(d) if is_meant(d.seq, d.deleted, seq) => {
                        names.push(clean_name(&d.name));
                        rec = d.parent;
                        seq = d.parent_seq;
                    }
                    _ => {
                        names.push("$Orphaned".into());
                        break;
                    }
                }
            }
            names.reverse();
            let p = names.join("/");
            path_cache.insert(start, p.clone());
            p
        };

        for d in deleted {
            let path = path_of(d.parent, d.parent_seq);
            let name = clean_name(&d.name);
            let file = match d.data {
                Some(Data::Resident(bytes, vo)) => {
                    if bytes.is_empty() {
                        continue;
                    }
                    QuickFile {
                        name,
                        path,
                        size: bytes.len() as u64,
                        extents: vec![(d.rec_disk + vo as u64, bytes.len() as u64)],
                        inline: Some(bytes),
                        modified: d.modified,
                        created: d.created,
                        confidence: Confidence::High,
                    }
                }
                data => {
                    let mut all: Vec<Part> = parts
                        .remove(&d.rec)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|(seq, _)| is_meant(d.seq, true, *seq))
                        .map(|(_, part)| part)
                        .collect();
                    if let Some(Data::NonResident { runs, start_vcn, size, flags }) = data {
                        all.push(Part { start_vcn, runs, size, flags });
                    }
                    all.sort_by_key(|p| p.start_vcn);
                    let Some((size, flags)) = all.first().map(|p| (p.size, p.flags)) else { continue };
                    let mut reused = false;
                    let mut extents: Vec<(u64, u64)> = Vec::new();
                    let (mut left, mut vcn) = (size, 0u64);
                    'parts: for part in &all {
                        if part.start_vcn != vcn {
                            break; // a piece is missing: what follows would be in the wrong place
                        }
                        for (lcn, len) in &part.runs {
                            if left == 0 {
                                break 'parts;
                            }
                            let bytes = len.saturating_mul(cluster).min(left);
                            left -= bytes;
                            vcn = vcn.saturating_add(*len);
                            match lcn {
                                Some(l) => {
                                    let Some(at) = place(*l, bytes) else {
                                        left = u64::MAX;
                                        break 'parts;
                                    };
                                    reused |= any_used(&bitmap, *l, bytes.div_ceil(cluster));
                                    extents.push((at, bytes));
                                }
                                None => extents.push((u64::MAX, bytes)),
                            }
                        }
                    }
                    if size == 0 || left > 0 || extents.iter().all(|e| e.0 == u64::MAX) {
                        continue;
                    }
                    let confidence = if reused || flags & 0x4001 != 0 { Confidence::Low } else { Confidence::High };
                    QuickFile {
                        name,
                        path,
                        size,
                        extents,
                        inline: None,
                        modified: d.modified,
                        created: d.created,
                        confidence,
                    }
                }
            };
            out(file);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runlists() {
        // 0x21: len 1 byte, offset 2 bytes. len=0x18, lcn=0x5634; then sparse run len 0x10;
        // then a negative relative offset (-0x10).
        let data = [0x21, 0x18, 0x34, 0x56, 0x01, 0x10, 0x11, 0x08, 0xF0, 0x00];
        let r = decode_runs(&data).unwrap();
        assert_eq!(r, vec![(Some(0x5634), 0x18), (None, 0x10), (Some(0x5624), 0x08)]);
    }

    #[test]
    fn fixups() {
        let mut rec = vec![0u8; 1024];
        rec[4..6].copy_from_slice(&48u16.to_le_bytes());
        rec[6..8].copy_from_slice(&3u16.to_le_bytes());
        rec[48..50].copy_from_slice(&[0xAB, 0xCD]);
        rec[50..52].copy_from_slice(&[1, 2]);
        rec[52..54].copy_from_slice(&[3, 4]);
        rec[510..512].copy_from_slice(&[0xAB, 0xCD]);
        rec[1022..1024].copy_from_slice(&[0xAB, 0xCD]);
        assert!(apply_fixups(&mut rec));
        assert_eq!(&rec[510..512], &[1, 2]);
        assert_eq!(&rec[1022..1024], &[3, 4]);
    }
}
