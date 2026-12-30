//! A part of the index: some documents, their words, and their text. A part is written once and never changed.
//!
//! ```text
//! texts      each document's text in blocks, compressed one by one
//! documents  for each: its blocks, where its pages begin, and where every 256th word stands
//! places     for each word: in which documents it is, and as the how-manieth word
//! words      all of them in order, one per line
//! lengths    how long each word's places are
//! end        where these begin
//! ```
//!
//! Only the words are kept in memory: a few MB for thousands of documents. The rest is read when it is asked for.

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::os::windows::fs::FileExt;
use std::path::Path;

use rustc_hash::FxHashMap;

use crate::bytes::{Bytes, put};
use crate::words;

const MAGIC: &[u8; 8] = b"FASTDOC1";
/// A block of text before it is compressed.
const BLOCK: usize = 32 << 10;
/// Every so many words it is noted where in the text they stand.
pub const STEP: u32 = 256;
/// For every so many words it is noted where their places begin.
const GROUP: usize = 64;

fn broken() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "This part of the index is damaged.")
}

/// The end of the block that starts at `from`: never in the middle of a letter.
fn block_end(text: &str, from: usize) -> usize {
    text.floor_char_boundary(from + BLOCK)
}

/// A document, ready to be written. Made on many threads at once.
pub struct Ready {
    /// (length before, compressed)
    blocks: Vec<(u32, Vec<u8>)>,
    /// The how-manieth word each page begins with. The first belongs to the text, after the name.
    pages: Vec<u32>,
    marks: Vec<u32>,
    pub words: u32,
    /// word → how often, and the places
    places: FxHashMap<Box<str>, (u32, u32, Vec<u8>)>,
}

impl Ready {
    /// `starts` are the places in the text at which its pages begin.
    pub fn new(text: &str, starts: &[usize]) -> Ready {
        let mut ready = Ready { blocks: vec![], pages: vec![], marks: vec![], words: 0, places: FxHashMap::default() };
        let mut starts = starts.iter().peekable();
        words::each(text, |word, from, _| {
            let at = ready.words;
            while starts.next_if(|s| **s <= from).is_some() {
                ready.pages.push(at);
            }
            if at.is_multiple_of(STEP) {
                ready.marks.push(from as u32);
            }
            if !ready.places.contains_key(word) {
                ready.places.insert(word.into(), (0, 0, Vec::with_capacity(4)));
            }
            let (count, last, places) = ready.places.get_mut(word).unwrap();
            put(places, (at - *last).into());
            (*count, *last) = (*count + 1, at);
            ready.words += 1;
            ready.words < u32::MAX
        });
        ready.pages.extend(starts.map(|_| ready.words));
        let mut from = 0;
        while from < text.len() {
            let end = block_end(text, from);
            ready.blocks.push(((end - from) as u32, lz4_flex::block::compress(&text.as_bytes()[from..end])));
            from = end;
        }
        ready
    }
}

/// One entry in a word's places: the document as a step from the last one, how often, how many bytes, the places.
pub fn put_entry(out: &mut Vec<u8>, step: u32, count: u32, places: &[u8]) {
    put(out, step.into());
    put(out, count.into());
    if count > 1 {
        put(out, places.len() as u64);
    }
    out.extend_from_slice(places);
}

/// Goes through the places of one word.
pub struct Entries<'a> {
    data: Bytes<'a>,
    document: u32,
}

pub struct Entry<'a> {
    pub document: u32,
    pub count: u32,
    places: &'a [u8],
}

impl<'a> Entries<'a> {
    /// What `places` returned for one word.
    pub fn new(data: &'a [u8]) -> Self {
        Entries { data: Bytes(data), document: 0 }
    }
}

impl<'a> Iterator for Entries<'a> {
    type Item = Entry<'a>;

    #[inline]
    fn next(&mut self) -> Option<Entry<'a>> {
        self.document = self.document.checked_add(self.data.small()?)?;
        let count = self.data.small()?;
        let places = if count > 1 {
            let length = self.data.number()? as usize;
            self.data.take(length)?
        } else {
            let before = self.data.0;
            self.data.number()?;
            &before[..before.len() - self.data.0.len()]
        };
        Some(Entry { document: self.document, count, places })
    }
}

impl Entry<'_> {
    pub fn first(&self) -> u32 {
        self.places().next().unwrap_or(0)
    }

    /// The how-manieth words they are.
    pub fn places(&self) -> impl Iterator<Item = u32> {
        let (mut data, mut at) = (Bytes(self.places), 0u32);
        std::iter::from_fn(move || {
            at = at.checked_add(data.small()?)?;
            Some(at)
        })
    }
}

/// What is written at the end of either way of making a part.
struct Tail {
    file: BufWriter<File>,
    at: u64,
    /// Where each document's entry begins, and its number of words.
    documents: Vec<(u64, u32)>,
    places_at: u64,
    words: Vec<u8>,
    lengths: Vec<u8>,
}

impl Tail {
    fn new(path: &Path) -> io::Result<Tail> {
        let mut file = BufWriter::with_capacity(1 << 18, File::create(path)?);
        file.write_all(MAGIC)?;
        let at = MAGIC.len() as u64;
        Ok(Tail { file, at, documents: vec![], places_at: 0, words: vec![], lengths: vec![] })
    }

    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.at += data.len() as u64;
        self.file.write_all(data)
    }

    fn document(&mut self, words: u32, entry: &[u8]) -> io::Result<()> {
        self.documents.push((self.at, words));
        self.write(entry)
    }

    fn word(&mut self, word: &[u8], places: &[u8]) -> io::Result<()> {
        self.words.extend_from_slice(word);
        self.words.push(b'\n');
        put(&mut self.lengths, places.len() as u64);
        self.write(places)
    }

    fn finish(mut self) -> io::Result<()> {
        let words_at = self.at;
        let mut head = Vec::new();
        let (mut last, documents) = (0, std::mem::take(&mut self.documents));
        for (at, words) in &documents {
            put(&mut head, at - last);
            put(&mut head, (*words).into());
            last = *at;
        }
        let (words, lengths) = (std::mem::take(&mut self.words), std::mem::take(&mut self.lengths));
        self.write(&words)?;
        self.write(&lengths)?;
        self.write(&head)?;
        let mut end = Vec::new();
        for number in [self.places_at, words_at, words.len() as u64, lengths.len() as u64, documents.len() as u64] {
            end.extend(number.to_le_bytes());
        }
        end.extend(MAGIC);
        self.write(&end)?;
        let file = self.file.into_inner().map_err(|e| e.into_error())?;
        // a list must never name a part that a power cut took away
        file.sync_all()
    }
}

fn entry_of(blocks: &[(u64, u32, u32)], pages: &[u32], marks: &[u32]) -> Vec<u8> {
    let mut out = Vec::new();
    put(&mut out, blocks.len() as u64);
    if let Some(first) = blocks.first() {
        put(&mut out, first.0); // they lie one after the other
    }
    for (_, before, after) in blocks {
        put(&mut out, (*before).into());
        put(&mut out, (*after).into());
    }
    for list in [pages, marks] {
        put(&mut out, list.len() as u64);
        let mut last = 0;
        for n in list {
            put(&mut out, n.wrapping_sub(last).into());
            last = *n;
        }
    }
    out
}

/// Collects documents until they are a part of their own.
pub struct Writer {
    tail: Tail,
    entries: Vec<Vec<u8>>,
    counts: Vec<u32>,
    words: FxHashMap<Box<str>, (u32, Vec<u8>)>,
    /// About how much memory it holds.
    pub memory: usize,
}

impl Writer {
    pub fn new(path: &Path) -> io::Result<Writer> {
        let tail = Tail::new(path)?;
        Ok(Writer { tail, entries: vec![], counts: vec![], words: FxHashMap::default(), memory: 0 })
    }

    /// Takes a document. Returns its number in this part.
    pub fn add(&mut self, ready: Ready) -> io::Result<u32> {
        let document = self.entries.len() as u32;
        let mut blocks = Vec::with_capacity(ready.blocks.len());
        for (before, data) in &ready.blocks {
            blocks.push((self.tail.at, *before, data.len() as u32));
            self.tail.write(data)?;
        }
        self.entries.push(entry_of(&blocks, &ready.pages, &ready.marks));
        self.counts.push(ready.words);
        self.memory += self.entries.last().map_or(0, Vec::len) + 32;
        for (word, (count, _, places)) in ready.places {
            let length = word.len();
            let list = self.words.entry(word).or_insert_with(|| {
                self.memory += length + 80;
                (0, Vec::new())
            });
            let before = list.1.capacity();
            put_entry(&mut list.1, document - list.0, count, &places);
            list.0 = document;
            self.memory += list.1.capacity() - before;
        }
        Ok(document)
    }

    pub fn documents(&self) -> u32 {
        self.entries.len() as u32
    }

    pub fn finish(mut self) -> io::Result<()> {
        for (entry, words) in self.entries.iter().zip(&self.counts) {
            self.tail.document(*words, entry)?;
        }
        self.tail.places_at = self.tail.at;
        let mut words: Vec<_> = self.words.into_iter().collect();
        words.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for (word, (_, places)) in words {
            self.tail.word(word.as_bytes(), &places)?;
        }
        self.tail.finish()
    }
}

/// What is known of a document in a part.
pub struct Document {
    /// (where, length before, compressed)
    blocks: Vec<(u64, u32, u32)>,
    pub pages: Vec<u32>,
    pub marks: Vec<u32>,
}

pub struct Segment {
    file: File,
    places_at: u64,
    /// All words in order, each with a line end.
    words: Vec<u8>,
    lengths: Vec<u8>,
    /// For every 64th word: where it is in `words` and in `lengths`, and where its places are.
    groups: Vec<(u32, u32, u64)>,
    pub documents: Vec<(u64, u32)>,
    documents_end: u64,
    pub count: usize,
}

fn read_at(file: &File, at: u64, length: usize) -> io::Result<Vec<u8>> {
    let mut data = vec![0; length];
    let mut done = 0;
    while done < length {
        match file.seek_read(&mut data[done..], at + done as u64)? {
            0 => return Err(broken()),
            n => done += n,
        }
    }
    Ok(data)
}

/// A block of text that was read last.
#[derive(Default)]
pub struct Block {
    at: u64,
    text: Vec<u8>,
}

/// A word and where its places are.
#[derive(Clone, Copy, Debug)]
pub struct Found {
    pub at: u64,
    pub length: u32,
}

impl Segment {
    pub fn open(path: &Path) -> io::Result<Segment> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        let end = read_at(&file, size.checked_sub(48).ok_or_else(broken)?, 48)?;
        if &end[40..] != MAGIC {
            return Err(broken());
        }
        let number = |i: usize| u64::from_le_bytes(end[i * 8..i * 8 + 8].try_into().unwrap());
        let [places_at, words_at, words, lengths, documents] = std::array::from_fn(number);
        let documents_at = words_at.checked_add(words).and_then(|n| n.checked_add(lengths)).ok_or_else(broken)?;
        let rest = (size - 48).checked_sub(documents_at).ok_or_else(broken)?;
        if places_at > words_at || documents > rest || words > u32::MAX.into() {
            return Err(broken());
        }
        let words = read_at(&file, words_at, words as usize)?;
        let lengths = read_at(&file, words_at + words.len() as u64, lengths as usize)?;
        let head = read_at(&file, documents_at, rest as usize)?;
        let mut head = Bytes(&head);
        let mut last = 0u64;
        let mut list = Vec::with_capacity(documents as usize);
        for _ in 0..documents {
            last = head.number().and_then(|n| last.checked_add(n)).ok_or_else(broken)?;
            list.push((last, head.small().ok_or_else(broken)?));
        }
        let (mut groups, mut at, mut place, mut count) = (Vec::new(), 0, places_at, 0);
        let mut sizes = Bytes(&lengths);
        for end in memchr::memchr_iter(b'\n', &words) {
            if count % GROUP == 0 {
                groups.push((at as u32, (lengths.len() - sizes.0.len()) as u32, place));
            }
            place = sizes.number().and_then(|n| place.checked_add(n)).ok_or_else(broken)?;
            at = end + 1;
            count += 1;
        }
        if place != words_at || at != words.len() {
            return Err(broken());
        }
        Ok(Segment { file, places_at, words, lengths, groups, documents: list, documents_end: places_at, count })
    }

    pub fn memory(&self) -> usize {
        self.words.len() + self.lengths.len() + self.groups.len() * 16 + self.documents.len() * 16
    }

    fn word_from(&self, at: usize) -> &[u8] {
        let rest = &self.words[at..];
        &rest[..memchr::memchr(b'\n', rest).unwrap_or(rest.len())]
    }

    /// Goes through the words from the one that begins at `at`, which is in this group.
    fn walk(&self, group: usize) -> impl Iterator<Item = (&[u8], usize, Found)> {
        let (mut at, sizes, mut place) = self
            .groups
            .get(group)
            .map_or((self.words.len(), self.lengths.len(), 0), |g| (g.0 as usize, g.1 as usize, g.2));
        let mut sizes = Bytes(&self.lengths[sizes..]);
        std::iter::from_fn(move || {
            if at >= self.words.len() {
                return None;
            }
            let (word, start) = (self.word_from(at), at);
            let length = sizes.small()?;
            let found = Found { at: place, length };
            at += word.len() + 1;
            place += u64::from(length);
            Some((word, start, found))
        })
    }

    /// Calls `each` for every word that begins like this, the exact one first if it is there.
    pub fn beginning(&self, start: &str, mut each: impl FnMut(&[u8], Found)) {
        let start = start.as_bytes();
        let group = self.groups.partition_point(|g| self.word_from(g.0 as usize) < start).saturating_sub(1);
        for (word, _, found) in self.walk(group) {
            if word.starts_with(start) {
                each(word, found);
            } else if word > start {
                break;
            }
        }
    }

    pub fn exact(&self, wanted: &str) -> Option<Found> {
        let wanted = wanted.as_bytes();
        let group = self.groups.partition_point(|g| self.word_from(g.0 as usize) <= wanted).checked_sub(1)?;
        self.walk(group).take(GROUP).find(|w| w.0 == wanted).map(|w| w.2)
    }

    /// Every word that has this somewhere after its beginning.
    pub fn inside(&self, part: &str, mut each: impl FnMut(&[u8], Found)) {
        let mut done = 0;
        for hit in memchr::memmem::find_iter(&self.words, part.as_bytes()) {
            if hit < done {
                continue; // twice in one word
            }
            let start = memchr::memrchr(b'\n', &self.words[..hit]).map_or(0, |i| i + 1);
            done = start + self.word_from(start).len();
            if start == hit {
                continue;
            }
            let group = self.groups.partition_point(|g| g.0 as usize <= start) - 1;
            if let Some((word, _, found)) = self.walk(group).find(|w| w.1 == start) {
                each(word, found);
            }
        }
    }

    pub fn words(&self) -> impl Iterator<Item = (&[u8], Found)> {
        self.walk(0).map(|(word, _, found)| (word, found))
    }

    /// The places of some words that stand one after the other.
    pub fn places(&self, at: u64, length: usize) -> io::Result<Vec<u8>> {
        read_at(&self.file, at, length)
    }

    pub fn document(&self, number: u32) -> io::Result<Document> {
        let i = number as usize;
        let at = self.documents.get(i).ok_or_else(broken)?.0;
        let end = self.documents.get(i + 1).map_or(self.documents_end, |d| d.0);
        let data = read_at(&self.file, at, end.checked_sub(at).ok_or_else(broken)? as usize)?;
        Self::parse(&data, self.places_at).ok_or_else(broken)
    }

    fn parse(data: &[u8], limit: u64) -> Option<Document> {
        let mut data = Bytes(data);
        let count = data.number()? as usize;
        let mut at = if count > 0 { data.number()? } else { 0 };
        let mut blocks = Vec::new();
        for _ in 0..count {
            let (before, after) = (data.small()?, data.small()?);
            if before as usize > BLOCK {
                return None;
            }
            blocks.push((at, before, after));
            at = at.checked_add(after.into()).filter(|a| *a <= limit)?;
        }
        let mut list = || {
            let (count, mut last, mut list) = (data.number()?, 0u32, Vec::new());
            for _ in 0..count {
                last = last.checked_add(data.small()?)?;
                list.push(last);
            }
            Some(list)
        };
        Some(Document { blocks, pages: list()?, marks: list()? })
    }

    /// A part of a document's text. `from` must be where a word begins, the end is where it fits.
    #[cfg(test)]
    pub fn text(&self, document: &Document, from: usize, length: usize) -> io::Result<String> {
        self.text_with(document, from, length, &mut Block::default())
    }

    /// The same for many places that are near each other: the last block is kept.
    pub fn text_with(&self, document: &Document, from: usize, length: usize, kept: &mut Block) -> io::Result<String> {
        let (mut start, mut out, end) = (0, Vec::new(), from.saturating_add(length));
        for (at, before, after) in &document.blocks {
            let stop = start + *before as usize;
            if stop > from && start < end {
                if kept.at != *at {
                    let data = read_at(&self.file, *at, *after as usize)?;
                    kept.text = lz4_flex::block::decompress(&data, *before as usize).map_err(|_| broken())?;
                    kept.at = *at;
                }
                let block = &kept.text;
                let (a, b) = (from.saturating_sub(start).min(block.len()), (end - start).min(block.len()));
                out.extend_from_slice(&block[a..b]);
            }
            start = stop;
        }
        // the end may be in the middle of a letter
        while std::str::from_utf8(&out).is_err_and(|e| e.error_len().is_none()) {
            out.pop();
        }
        String::from_utf8(out).map_err(|_| broken())
    }
}

/// Goes through a part's words and their places, reading much at once.
struct Stream<'a> {
    from: &'a Segment,
    words: Box<dyn Iterator<Item = (&'a [u8], Found)> + 'a>,
    word: Option<(&'a [u8], Found)>,
    buffer: Vec<u8>,
    start: u64,
}

impl Stream<'_> {
    fn places(&mut self) -> io::Result<&[u8]> {
        const MUCH: u64 = 1 << 20;
        let Some((_, found)) = self.word else { return Err(broken()) };
        let end = found.at + u64::from(found.length);
        if found.at < self.start || end > self.start + self.buffer.len() as u64 {
            let left = self.from.places_at + self.from.places_length() - found.at;
            let length = u64::from(found.length).max(MUCH.min(left));
            self.buffer = read_at(&self.from.file, found.at, length as usize)?;
            self.start = found.at;
        }
        let at = (found.at - self.start) as usize;
        Ok(&self.buffer[at..at + found.length as usize])
    }
}

impl Segment {
    fn places_length(&self) -> u64 {
        self.walk(self.groups.len().saturating_sub(1))
            .last()
            .map_or(0, |w| w.2.at + u64::from(w.2.length) - self.places_at)
    }
}

/// Writes several parts as one. `keep` says for each part and document its new number, or nothing if it is gone. New
/// numbers grow with the parts and in each of them.
pub fn merge(parts: &[&Segment], keep: &[Vec<Option<u32>>], path: &Path) -> io::Result<()> {
    let mut tail = Tail::new(path)?;
    let mut entries = Vec::new();
    for (part, keep) in parts.iter().zip(keep) {
        for (i, _) in keep.iter().enumerate().filter(|k| k.1.is_some()) {
            let mut document = part.document(i as u32)?;
            for block in &mut document.blocks {
                let data = read_at(&part.file, block.0, block.2 as usize)?;
                block.0 = tail.at;
                tail.write(&data)?;
            }
            entries.push((part.documents[i].1, entry_of(&document.blocks, &document.pages, &document.marks)));
        }
    }
    for (words, entry) in &entries {
        tail.document(*words, entry)?;
    }
    drop(entries);
    tail.places_at = tail.at;
    let mut streams: Vec<Stream> = Vec::new();
    for &from in parts {
        let mut words: Box<dyn Iterator<Item = _>> = Box::new(from.words());
        let word = words.next();
        streams.push(Stream { from, words, word, buffer: Vec::new(), start: 0 });
    }
    let mut out = Vec::new();
    while let Some(word) = streams.iter().filter_map(|s| s.word.map(|w| w.0)).min() {
        out.clear();
        let mut last = 0;
        for (stream, keep) in streams.iter_mut().zip(keep) {
            if stream.word.is_none_or(|w| w.0 != word) {
                continue;
            }
            for entry in Entries::new(stream.places()?) {
                if let Some(Some(new)) = keep.get(entry.document as usize) {
                    put_entry(&mut out, new - last, entry.count, entry.places);
                    last = *new;
                }
            }
            stream.word = stream.words.next();
        }
        if !out.is_empty() {
            tail.word(word, &out)?;
        }
    }
    tail.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(segment: &Segment, word: &str) -> Vec<(u32, Vec<u32>)> {
        let Some(found) = segment.exact(word) else { return vec![] };
        let data = segment.places(found.at, found.length as usize).unwrap();
        Entries::new(&data).map(|e| (e.document, e.places().collect())).collect()
    }

    #[test]
    fn written_read_and_merged() {
        let folder = std::env::temp_dir().join(format!("fast-documents-segment-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let write = |name: &str, texts: &[&str]| {
            let mut writer = Writer::new(&folder.join(name)).unwrap();
            for text in texts {
                writer.add(Ready::new(text, &[0])).unwrap();
            }
            writer.finish().unwrap();
            Segment::open(&folder.join(name)).unwrap()
        };
        // enough words for several groups and blocks
        let long: String = (0..9000).map(|i| format!("word{i} żółw ")).collect();
        let one = write("1", &["the cat and the dog", &long, ""]);
        assert_eq!(all(&one, "the"), [(0, vec![0, 3])]);
        assert_eq!(all(&one, "word8999"), [(1, vec![17998])]);
        assert_eq!(all(&one, "zolw")[0].1.len(), 9000);
        for no in ["", "a", "zz", "word9000", "caт"] {
            assert!(all(&one, no).is_empty(), "{no}");
        }
        let mut found = Vec::new();
        one.beginning("word899", |w, _| found.push(String::from_utf8_lossy(w).into_owned()));
        assert_eq!(found.len(), 11, "word899 and word8990 to word8999");
        assert_eq!(found[0], "word899");
        found.clear();
        one.inside("o", |w, _| found.push(String::from_utf8_lossy(w).into_owned()));
        assert_eq!(found.len(), 9002, "all but those that begin with it");
        let document = one.document(1).unwrap();
        assert_eq!(one.text(&document, 0, usize::MAX).unwrap(), long);
        // at a mark, which is in the middle of a block, and across the end of one
        let mark = document.marks[20] as usize;
        assert_eq!(one.text(&document, mark, 40_000).unwrap(), long[mark..long.floor_char_boundary(mark + 40_000)]);
        let two = write("2", &["dog days", "gone the"]);
        merge(&[&one, &two], &[vec![Some(0), Some(1), None], vec![Some(2), None]], &folder.join("3")).unwrap();
        let both = Segment::open(&folder.join("3")).unwrap();
        assert_eq!(all(&both, "dog"), [(0, vec![4]), (2, vec![0])]);
        assert_eq!((all(&both, "the").len(), all(&both, "gone").len(), both.documents.len()), (1, 0, 3));
        assert_eq!(both.text(&both.document(1).unwrap(), 0, usize::MAX).unwrap(), long);
        assert_eq!(all(&both, "zolw"), all(&one, "zolw"));
        drop((one, two, both));
        // damaged anywhere, it says so or finds less, and never fails
        let data = std::fs::read(folder.join("2")).unwrap();
        for i in 0..data.len() {
            let mut bad = data.clone();
            bad[i] ^= 0x81;
            std::fs::write(folder.join("4"), &bad).unwrap();
            if let Ok(segment) = Segment::open(&folder.join("4")) {
                all(&segment, "dog");
                segment.inside("o", |_, f| drop(segment.places(f.at, f.length as usize)));
                if let Ok(d) = segment.document(0) {
                    let _ = segment.text(&d, 0, 100);
                }
            }
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
