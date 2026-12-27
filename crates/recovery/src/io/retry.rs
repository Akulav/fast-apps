use super::BlockRead;
use std::io;
use std::ops::Range;
use std::time::Duration;

#[derive(Clone, Copy, Debug)]
pub struct BadSectorPolicy {
    /// Extra attempts per sector-sized piece before it is declared bad.
    pub retries: u32,
    /// Base delay between attempts; grows linearly with the attempt number.
    pub delay: Duration,
}

impl Default for BadSectorPolicy {
    fn default() -> Self {
        Self { retries: 2, delay: Duration::from_millis(20) }
    }
}

/// Read until `buf` is full or the source ends. Returns bytes read.
pub fn read_full(src: &dyn BlockRead, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
    let mut done = 0;
    while done < buf.len() {
        match src.read_at(offset + done as u64, &mut buf[done..]) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}

/// Read all of `buf` at `offset`, with zeros where the disk can't be read. For what is only looked at (file system
/// records, the inside of a file), where one bad sector must not hide everything around it. False if there is nothing
/// to read, or too little of it.
pub fn read_patchy(src: &dyn BlockRead, offset: u64, buf: &mut [u8]) -> bool {
    const PIECE: usize = 64 << 10;
    const SMALL: usize = 4 << 10;
    /// Each can take the disk seconds.
    const MOST_BAD: u32 = 32;
    if offset.checked_add(buf.len() as u64).is_none_or(|end| end > src.size()) {
        return false;
    }
    let whole = |at: u64, part: &mut [u8]| read_full(src, at, part).map(|n| n == part.len());
    match whole(offset, buf) {
        Ok(all) => return all,
        Err(_) if buf.len() <= SMALL => return false,
        Err(_) => {}
    }
    let (mut bad, mut good) = (0, false);
    for (i, piece) in buf.chunks_mut(PIECE).enumerate() {
        let at = offset + (i * PIECE) as u64;
        if whole(at, piece).unwrap_or(false) {
            good = true;
            continue;
        }
        for (k, small) in piece.chunks_mut(SMALL).enumerate() {
            if whole(at + (k * SMALL) as u64, small).unwrap_or(false) {
                good = true;
                continue;
            }
            small.fill(0);
            bad += 1;
            if bad > MOST_BAD {
                return false;
            }
        }
    }
    good
}

/// Read `buf` at `offset`, never failing. If a read fails, the range is split in half
/// recursively down to one block, each piece retried `policy.retries` times with a growing
/// delay (only once in the middle of a long unreadable stretch). Unreadable blocks are zero-filled
/// and appended to `bad`.
///
/// `stop` is asked along the way, because a dying disk can take many minutes for one buffer. What was
/// not read by then is zero and not in `bad`: the caller asks again and throws it away.
///
/// Returns the number of bytes covered (short only at the end of the source).
pub fn read_with_retry(
    src: &dyn BlockRead,
    offset: u64,
    buf: &mut [u8],
    policy: BadSectorPolicy,
    bad: &mut Vec<Range<u64>>,
    stop: &dyn Fn() -> bool,
) -> usize {
    let size = src.size();
    if offset >= size {
        return 0;
    }
    let want = buf.len().min((size - offset) as usize);
    let buf = &mut buf[..want];
    if let Ok(n) = read_full(src, offset, buf)
        && n == want
    {
        return n;
    }
    let block = src.block_size().max(512) as usize;
    Split { src, block, policy, bad, stop, in_a_row: 0 }.read(offset, buf);
    want
}

struct Split<'a> {
    src: &'a dyn BlockRead,
    block: usize,
    policy: BadSectorPolicy,
    bad: &'a mut Vec<Range<u64>>,
    stop: &'a dyn Fn() -> bool,
    /// Unreadable blocks since the last readable one.
    in_a_row: u32,
}

impl Split<'_> {
    /// So many in a row are not a passing trouble.
    const HOPELESS: u32 = 8;

    fn whole(&mut self, offset: u64, buf: &mut [u8]) -> bool {
        let good = read_full(self.src, offset, buf).is_ok_and(|n| n == buf.len());
        if good {
            self.in_a_row = 0;
        }
        good
    }

    /// `buf` could not be read in one go.
    fn read(&mut self, offset: u64, buf: &mut [u8]) {
        if (self.stop)() {
            buf.fill(0);
            return;
        }
        if buf.len() <= self.block {
            let retries = if self.in_a_row < Self::HOPELESS { self.policy.retries } else { 0 };
            for attempt in 0..=retries {
                if attempt > 0 {
                    std::thread::sleep(self.policy.delay * attempt);
                }
                if self.whole(offset, buf) {
                    return;
                }
            }
            buf.fill(0);
            self.in_a_row += 1;
            push_bad(self.bad, offset..offset + buf.len() as u64);
            return;
        }
        // Split on a block boundary.
        let half = ((buf.len() / 2).div_ceil(self.block) * self.block).min(buf.len());
        let (a, b) = buf.split_at_mut(half);
        for (at, part) in [(offset, a), (offset + half as u64, b)] {
            // a single block is read by the attempts themselves
            if part.len() <= self.block || !self.whole(at, part) {
                self.read(at, part);
            }
        }
    }
}

fn push_bad(bad: &mut Vec<Range<u64>>, r: Range<u64>) {
    if let Some(last) = bad.last_mut()
        && last.end == r.start
    {
        last.end = r.end;
        return;
    }
    bad.push(r);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::{FaultyReader, MemSource};

    #[test]
    fn bad_sectors_are_zero_filled_and_recorded() {
        let data: Vec<u8> = (0..64 * 1024).map(|i| (i % 251) as u8 + 1).collect();
        let r = FaultyReader { inner: MemSource::new(data.clone()), bad: vec![5000..5100, 40_000..41_000] };
        let mut buf = vec![0u8; data.len()];
        let mut bad = Vec::new();
        let policy = BadSectorPolicy { retries: 1, delay: Duration::from_millis(0) };
        let n = read_with_retry(&r, 0, &mut buf, policy, &mut bad, &|| false);
        assert_eq!(n, data.len());
        assert_eq!(bad, vec![4608..5120, 39_936..41_472]);
        for (i, (&got, &want)) in buf.iter().zip(&data).enumerate() {
            let in_bad = bad.iter().any(|r| r.contains(&(i as u64)));
            assert_eq!(got, if in_bad { 0 } else { want }, "byte {i}");
        }
    }

    /// Counts the reads, and says that every one of them failed.
    struct Dead(std::sync::atomic::AtomicU32);
    impl BlockRead for Dead {
        fn read_at(&self, _: u64, _: &mut [u8]) -> io::Result<usize> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Err(io::Error::other("dead"))
        }
        fn size(&self) -> u64 {
            1 << 30
        }
        fn sector_size(&self) -> u32 {
            512
        }
        fn block_size(&self) -> u32 {
            4096
        }
    }

    #[test]
    fn a_dead_disk_is_given_up_quickly() {
        use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
        let policy = BadSectorPolicy { retries: 2, delay: Duration::ZERO };
        let (disk, mut buf, mut bad) = (Dead(AtomicU32::new(0)), vec![1u8; 4 << 20], Vec::new());
        assert_eq!(read_with_retry(&disk, 0, &mut buf, policy, &mut bad, &|| false), 4 << 20);
        assert_eq!(bad, vec![0..4 << 20]);
        assert!(buf.iter().all(|b| *b == 0));
        // 1024 blocks: each once, the first few again, and the halves on the way there
        assert!(disk.0.load(Relaxed) < 2100, "{} reads", disk.0.load(Relaxed));
        // stopping is noticed at once, and calls nothing bad that wasn't tried
        let (asked, mut bad) = (AtomicU32::new(0), Vec::new());
        disk.0.store(0, Relaxed);
        read_with_retry(&disk, 0, &mut buf, policy, &mut bad, &|| asked.fetch_add(1, Relaxed) > 20);
        assert!(disk.0.load(Relaxed) < 60 && bad.iter().map(|r| r.end).max() < Some(1 << 20));
        assert!(!read_patchy(&disk, 0, &mut buf));
    }

    #[test]
    fn one_bad_sector_does_not_hide_the_rest() {
        let data: Vec<u8> = (0..1 << 20).map(|i| (i % 251) as u8 + 1).collect();
        let r = FaultyReader { inner: MemSource::new(data.clone()), bad: std::iter::once(70_000..70_010).collect() };
        let mut buf = vec![0u8; 200_000];
        assert!(read_patchy(&r, 0, &mut buf));
        let zeros: Vec<usize> = (0..buf.len()).filter(|&i| buf[i] != data[i]).collect();
        assert_eq!((zeros.first(), zeros.last(), zeros.len()), (Some(&69_632), Some(&73_727), 4096));
        assert!(!read_patchy(&r, (1 << 20) - 10, &mut [0u8; 11]));
    }
}
