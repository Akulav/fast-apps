//! Partition tables and quick-scan filesystem parsers.
//!
//! [`QuickScanner`] is the extension point for more filesystems (ext4, APFS, HFS+ …).

pub mod exfat;
pub mod fat;
pub mod ntfs;
pub mod partition;

use crate::carve::Confidence;
use crate::device::{FsType, PartitionInfo};
use crate::error::Result;
use crate::io::BlockRead;

/// A deleted file found in filesystem metadata.
#[derive(Clone, Debug, Default)]
pub struct QuickFile {
    pub name: String,
    /// Folder path inside the partition, using `/` separators (no leading slash).
    pub path: String,
    pub size: u64,
    /// Absolute device extents `(offset, len)`. `offset == u64::MAX` is a sparse run (zeros).
    pub extents: Vec<(u64, u64)>,
    /// Small files stored inside metadata (NTFS resident data).
    pub inline: Option<Vec<u8>>,
    pub modified: Option<i64>,
    pub created: Option<i64>,
    pub confidence: Confidence,
}

/// Lets a scanner check for cancel / pause and report progress (0.0–1.0).
pub trait ScanControl {
    /// Waits while paused; returns true when the scan should stop.
    fn should_stop(&self) -> bool;
    fn progress(&self, fraction: f32);
}

pub trait QuickScanner {
    fn scan(
        &self,
        r: &dyn BlockRead,
        part: &PartitionInfo,
        ctl: &dyn ScanControl,
        out: &mut dyn FnMut(QuickFile),
    ) -> Result<()>;
}

pub fn scanner_for(fs: &FsType) -> Option<Box<dyn QuickScanner>> {
    match fs {
        FsType::Ntfs => Some(Box::new(ntfs::Ntfs)),
        FsType::Fat12 | FsType::Fat16 | FsType::Fat32 => Some(Box::new(fat::Fat)),
        FsType::ExFat => Some(Box::new(exfat::ExFat)),
        _ => None,
    }
}

/// Read `len` bytes at `off`: all of them, but zeros where a larger piece has bad sectors. None past the end of the
/// disk, before any memory is set aside for a length that is only nonsense.
pub(crate) fn read_vec(r: &dyn BlockRead, off: u64, len: usize) -> Option<Vec<u8>> {
    if off.checked_add(len as u64)? > r.size() {
        return None;
    }
    let mut v = vec![0u8; len];
    crate::io::read_patchy(r, off, &mut v).then_some(v)
}

/// Sanitize a name from disk for use in paths.
pub(crate) fn clean_name(s: &str) -> String {
    let t: String =
        s.chars()
            .map(|c| {
                if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                    '_'
                } else {
                    c
                }
            })
            .collect();
    let t = t.trim_start().trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    // a disk written by another system can have files with the names of Windows' devices: writing to "NUL" would
    // succeed, and the file would be nowhere
    let stem = t.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem.strip_prefix("COM").or(stem.strip_prefix("LPT")).is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']));
    if t.is_empty() || device { format!("_{t}") } else { t.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_windows_takes() {
        for (name, clean) in [
            ("a:b?.txt", "a_b_.txt"),
            (" a .", "a"),
            ("..", "_"),
            ("NUL", "_NUL"),
            ("com1.tar.gz", "_com1.tar.gz"),
            ("aux .txt", "_aux .txt"),
            ("com10", "com10"),
            ("console.log", "console.log"),
        ] {
            assert_eq!(clean_name(name), clean, "{name}");
        }
    }
}
