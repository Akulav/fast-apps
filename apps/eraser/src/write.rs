//! Overwriting: what is written, how often, and how it gets past Windows' memory onto the disk.

use std::alloc::{Layout, alloc_zeroed, dealloc, handle_alloc_error};
use std::fs::{File, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::io::{Error, ErrorKind, Read, Result, Seek, SeekFrom, Write};
use std::ops::{Deref, DerefMut};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use windows::Win32::Storage::FileSystem::{FILE_FLAG_NO_BUFFERING, FILE_FLAG_WRITE_THROUGH};

/// What is written at once.
pub const PIECE: usize = 4 << 20;
/// Writing past Windows' memory only works in whole sectors. This fits all of them.
pub const SECTOR: usize = 4096;
/// Smaller files are done before a second thread for the random data has started.
const LARGE: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pattern {
    Byte(u8),
    Random,
}

/// How often everything is overwritten.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Passes {
    Once,
    Three,
    Seven,
}

impl Passes {
    /// The last one is always random: it is what stays.
    pub fn patterns(self) -> &'static [Pattern] {
        use Pattern::*;
        match self {
            Passes::Once => &[Random],
            Passes::Three => &[Byte(0), Byte(0xff), Random],
            Passes::Seven => &[Byte(0), Byte(0xff), Random, Random, Byte(0), Byte(0xff), Random],
        }
    }

    pub fn count(self) -> u64 {
        self.patterns().len() as u64
    }

    pub fn from_count(count: u32) -> Self {
        match count {
            3 => Passes::Three,
            7 => Passes::Seven,
            _ => Passes::Once,
        }
    }
}

/// How far it is, shared with the window.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub all: AtomicU64,
    /// What is going on, and with which file.
    pub what: Mutex<(&'static str, String)>,
    stop: AtomicBool,
}

impl Progress {
    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Relaxed)
    }

    pub fn say(&self, what: &'static str, which: impl Into<String>) {
        *self.what.lock().unwrap() = (what, which.into());
    }

    /// An error once the user wants to stop.
    pub fn go_on(&self) -> Result<()> {
        if self.stopped() { Err(Error::new(ErrorKind::Interrupted, "stopped")) } else { Ok(()) }
    }
}

/// Memory that starts at a whole sector.
pub struct Buffer {
    at: *mut u8,
    size: usize,
}

// SAFETY: it owns its memory, like a Vec.
unsafe impl Send for Buffer {}

impl Buffer {
    fn layout(size: usize) -> Layout {
        Layout::from_size_align(size, SECTOR).expect("a valid size")
    }

    pub fn new(size: usize) -> Self {
        let size = size.max(SECTOR);
        // SAFETY: the size is not zero.
        let at = unsafe { alloc_zeroed(Self::layout(size)) };
        if at.is_null() {
            handle_alloc_error(Self::layout(size));
        }
        Buffer { at, size }
    }
}

impl Deref for Buffer {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        // SAFETY: `size` initialised bytes that live as long as `self`.
        unsafe { std::slice::from_raw_parts(self.at, self.size) }
    }
}

impl DerefMut for Buffer {
    fn deref_mut(&mut self) -> &mut [u8] {
        // SAFETY: as above, and nobody else has it.
        unsafe { std::slice::from_raw_parts_mut(self.at, self.size) }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: made with the same layout.
        unsafe { dealloc(self.at, Self::layout(self.size)) }
    }
}

/// xoshiro256++: gigabytes a second. The data must not be secret, only unlike what was there. The same seed gives the
/// same data again, which is how it is checked.
pub struct Random([u64; 4]);

/// A number nobody chose: Windows' own random numbers, by way of the hash maps' keys.
pub fn seed() -> u64 {
    std::hash::RandomState::new().build_hasher().finish()
}

impl Random {
    pub fn new(seed: u64) -> Self {
        let mut x = seed;
        Random(std::array::from_fn(|_| {
            x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let z = (x ^ x >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ z >> 31
        }))
    }

    pub fn next(&mut self) -> u64 {
        let s = &mut self.0;
        let result = s[0].wrapping_add(s[3]).rotate_left(23).wrapping_add(s[0]);
        let t = s[1] << 17;
        s[2] ^= s[0];
        s[3] ^= s[1];
        s[1] ^= s[2];
        s[0] ^= s[3];
        s[2] ^= t;
        s[3] = s[3].rotate_left(45);
        result
    }

    pub fn fill(&mut self, data: &mut [u8]) {
        let (whole, rest) = data.as_chunks_mut::<8>();
        whole.iter_mut().for_each(|c| *c = self.next().to_le_bytes());
        let last = self.next().to_le_bytes();
        rest.copy_from_slice(&last[..rest.len()]);
    }

    /// A file name.
    pub fn name(&mut self, length: usize) -> String {
        const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
        (0..length).map(|_| LETTERS[(self.next() >> 59) as usize] as char).collect()
    }
}

/// Pieces of what is to be written. Random ones are made on a second thread while the one before is being written.
pub enum Data {
    Same(Buffer),
    Random { full: Receiver<Buffer>, empty: SyncSender<Buffer>, now: Option<Buffer> },
    Slow { random: Random, buffer: Buffer },
}

impl Data {
    /// `most` is how much is going to be written.
    pub fn new(pattern: Pattern, seed: u64, most: u64) -> Self {
        let size = most.clamp(1, PIECE as u64) as usize;
        match pattern {
            Pattern::Byte(byte) => {
                let mut buffer = Buffer::new(size);
                buffer.fill(byte);
                Data::Same(buffer)
            }
            Pattern::Random if most < LARGE => Data::Slow { random: Random::new(seed), buffer: Buffer::new(size) },
            Pattern::Random => {
                let (made, full) = sync_channel::<Buffer>(2);
                let (empty, used) = sync_channel(3);
                (0..3).for_each(|_| drop(empty.send(Buffer::new(PIECE))));
                std::thread::spawn(move || {
                    let mut random = Random::new(seed);
                    while let Ok(mut buffer) = used.recv() {
                        random.fill(&mut buffer);
                        if made.send(buffer).is_err() {
                            break;
                        }
                    }
                });
                Data::Random { full, empty, now: None }
            }
        }
    }

    /// The next piece. All but the last one are asked for in the same size, or checking would not find the same data.
    pub fn next(&mut self, size: usize) -> Result<&[u8]> {
        match self {
            Data::Same(buffer) => Ok(&buffer[..size]),
            Data::Slow { random, buffer } => {
                random.fill(&mut buffer[..]);
                Ok(&buffer[..size])
            }
            Data::Random { full, empty, now } => {
                if let Some(used) = now.take() {
                    let _ = empty.send(used);
                }
                let next = full.recv().map_err(|_| Error::other("the random data ran out"))?;
                Ok(&now.insert(next)[..size])
            }
        }
    }
}

/// Opens a file that nobody else may have open meanwhile. `direct`: past Windows' memory, straight to the disk.
pub fn open(path: &Path, new: bool, direct: bool) -> Result<File> {
    let flags = if direct { FILE_FLAG_NO_BUFFERING.0 | FILE_FLAG_WRITE_THROUGH.0 } else { FILE_FLAG_WRITE_THROUGH.0 };
    OpenOptions::new().read(true).write(true).create_new(new).share_mode(0).custom_flags(flags).open(path)
}

/// Overwrites the first `size` bytes once, and returns when they are on the disk.
pub fn overwrite(file: &mut File, size: u64, pattern: Pattern, seed: u64, progress: &Progress) -> Result<()> {
    file.seek(SeekFrom::Start(0))?;
    let mut data = Data::new(pattern, seed, size);
    let mut left = size;
    while left > 0 {
        progress.go_on()?;
        let piece = left.min(PIECE as u64);
        file.write_all(data.next(piece as usize)?)?;
        progress.done.fetch_add(piece, Relaxed);
        left -= piece;
    }
    file.sync_all()
}

/// Reads it back from the disk and compares. The file must be open `direct`, or it would only be Windows' memory.
pub fn check(file: &mut File, size: u64, pattern: Pattern, seed: u64, progress: &Progress) -> Result<()> {
    file.seek(SeekFrom::Start(0))?;
    let mut data = Data::new(pattern, seed, size);
    let mut read = Buffer::new(PIECE);
    let mut left = size;
    while left > 0 {
        progress.go_on()?;
        let piece = left.min(PIECE as u64) as usize;
        let mut have = 0;
        while have < piece {
            // whole sectors, also at the end of the file
            match file.read(&mut read[have..piece.next_multiple_of(SECTOR)])? {
                0 => return Err(ErrorKind::UnexpectedEof.into()),
                more => have += more,
            }
        }
        if read[..piece] != *data.next(piece)? {
            return Err(Error::other("the disk did not keep what was written over it"));
        }
        progress.done.fetch_add(piece as u64, Relaxed);
        left -= piece as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random() {
        let (mut a, mut b) = (vec![0; 1003], vec![0; 1003]);
        Random::new(42).fill(&mut a);
        Random::new(42).fill(&mut b);
        assert_eq!(a, b);
        assert_ne!(seed(), seed());
        let name = Random::new(seed()).name(20);
        assert!(name.len() == 20 && name.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn written_is_what_is_checked() {
        let folder = crate::scratch("write");
        let (path, progress) = (folder.join("x"), Progress::default());
        for size in [1, 700, 4096, PIECE as u64 + 4096, 2 * PIECE as u64] {
            for pattern in [Pattern::Random, Pattern::Byte(0xff)] {
                std::fs::write(&path, vec![1; size as usize]).unwrap();
                overwrite(&mut open(&path, false, size % 4096 == 0).unwrap(), size, pattern, 9, &progress).unwrap();
                let mut file = open(&path, false, true).unwrap();
                check(&mut file, size, pattern, 9, &progress).unwrap();
                assert!(check(&mut file, size, Pattern::Byte(7), 9, &progress).is_err());
                assert_eq!(file.metadata().unwrap().len(), size);
            }
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
}
