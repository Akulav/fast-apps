//! The text of a document, as a list of pieces that are never changed, only replaced. A file of a gigabyte is read once
//! and then shared: a letter typed into it copies one piece at most, undoing and saving copy nothing.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

use rayon::prelude::*;

/// How long a piece may be.
const MOST: usize = 64 * 1024;
/// What is cut out of a text and shorter than this gets memory of its own, so that it doesn't keep a whole file alive.
const SMALL: usize = 4 * 1024;

#[derive(Clone)]
struct Piece {
    data: Arc<Vec<u8>>,
    from: usize,
    to: usize,
    /// How many lines end in it.
    lines: usize,
}

impl Piece {
    fn new(data: Arc<Vec<u8>>, from: usize, to: usize) -> Piece {
        let lines = count(&data[from..to]);
        Piece { data, from, to, lines }
    }

    fn bytes(&self) -> &[u8] {
        &self.data[self.from..self.to]
    }

    fn len(&self) -> usize {
        self.to - self.from
    }

    fn part(&self, from: usize, to: usize) -> Piece {
        Piece::new(self.data.clone(), self.from + from, self.from + to)
    }
}

fn count(bytes: &[u8]) -> usize {
    memchr::memchr_iter(b'\n', bytes).count()
}

/// Always valid UTF-8. Places are counted in bytes, lines from 0.
#[derive(Clone, Default)]
pub struct Text {
    pieces: Vec<Piece>,
    len: usize,
    ends: usize,
}

impl From<&str> for Text {
    fn from(text: &str) -> Text {
        Text::new(text.to_string())
    }
}

impl Text {
    pub fn new(text: String) -> Text {
        let (data, len) = (Arc::new(text.into_bytes()), 0);
        let starts: Vec<usize> = (len..data.len()).step_by(MOST).collect();
        let piece = |from: &usize| Piece::new(data.clone(), *from, (from + MOST).min(data.len()));
        // counting lines is quick, but not in a gigabyte
        let pieces: Vec<Piece> =
            if starts.len() > 64 { starts.par_iter().map(piece).collect() } else { starts.iter().map(piece).collect() };
        Text::of(pieces)
    }

    fn of(pieces: Vec<Piece>) -> Text {
        let (len, ends) = pieces.iter().fold((0, 0), |sum, p| (sum.0 + p.len(), sum.1 + p.lines));
        Text { pieces, len, ends }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn lines(&self) -> usize {
        self.ends + 1
    }

    /// The bytes, one piece after the other.
    pub fn parts(&self) -> impl Iterator<Item = &[u8]> {
        self.pieces.iter().map(Piece::bytes)
    }

    /// The piece a place is in, and where that begins. At the border between two it is the later one.
    fn find(&self, at: usize) -> (usize, usize) {
        let mut start = 0;
        for (i, piece) in self.pieces.iter().enumerate() {
            if at < start + piece.len() {
                return (i, start);
            }
            start += piece.len();
        }
        (self.pieces.len(), start)
    }

    fn within(&self, range: &Range<usize>, mut with: impl FnMut(&Piece, usize, usize)) {
        let (first, mut start) = self.find(range.start);
        for piece in &self.pieces[first.min(self.pieces.len())..] {
            if start >= range.end {
                break;
            }
            let (from, to) = (range.start.saturating_sub(start), (range.end - start).min(piece.len()));
            if from < to {
                with(piece, from, to);
            }
            start += piece.len();
        }
    }

    pub fn bytes(&self, range: Range<usize>) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(range.len());
        self.within(&range, |piece, from, to| bytes.extend_from_slice(&piece.bytes()[from..to]));
        bytes
    }

    pub fn string(&self, range: Range<usize>) -> String {
        String::from_utf8_lossy(&self.bytes(range)).into_owned()
    }

    /// All of it in one piece of memory: without a copy as long as nothing was changed.
    pub fn flat(&self) -> Cow<'_, [u8]> {
        let Some(first) = self.pieces.first() else { return Cow::Borrowed(&[]) };
        let whole = self.pieces.windows(2).all(|p| Arc::ptr_eq(&p[0].data, &p[1].data) && p[0].to == p[1].from);
        if whole {
            Cow::Borrowed(&first.data[first.from..first.from + self.len])
        } else {
            Cow::Owned(self.bytes(0..self.len))
        }
    }

    pub fn byte(&self, at: usize) -> Option<u8> {
        let (i, start) = self.find(at);
        self.pieces.get(i).map(|p| p.bytes()[at - start])
    }

    pub fn slice(&self, range: Range<usize>) -> Text {
        if range.len() <= SMALL {
            let data = Arc::new(self.bytes(range));
            let len = data.len();
            return Text::of(if len == 0 { Vec::new() } else { vec![Piece::new(data, 0, len)] });
        }
        let mut pieces = Vec::new();
        self.within(&range, |piece, from, to| pieces.push(piece.part(from, to)));
        Text::of(pieces)
    }

    /// Puts something in the place of a part. Both ends have to be between two characters.
    pub fn splice(&mut self, range: Range<usize>, new: &Text) {
        debug_assert!(range.start <= range.end && range.end <= self.len);
        let ((first, start), (last, end)) = (self.find(range.start), self.find(range.end));
        // the pieces beside it too: otherwise many small ones would be left behind
        let from = first.saturating_sub(1);
        let mut parts = self.pieces[from..first].to_vec();
        if range.start > start {
            parts.push(self.pieces[first].part(0, range.start - start));
        }
        parts.extend(new.pieces.iter().cloned());
        let mut next = last;
        if let Some(piece) = self.pieces.get(last) {
            parts.push(piece.part(range.end - end, piece.len()));
            next += 1;
        }
        if let Some(piece) = self.pieces.get(next) {
            parts.push(piece.clone());
            next += 1;
        }
        self.pieces.splice(from..next, join(parts));
        self.len = self.len - range.len() + new.len;
        self.ends = self.pieces.iter().map(|p| p.lines).sum();
    }

    /// Where a line begins. After the last one: the end of the text.
    pub fn line_start(&self, line: usize) -> usize {
        if line == 0 {
            return 0;
        }
        let (mut before, mut start) = (0, 0);
        for piece in &self.pieces {
            if before + piece.lines >= line {
                let at = memchr::memchr_iter(b'\n', piece.bytes()).nth(line - before - 1);
                return start + at.map_or(piece.len(), |at| at + 1);
            }
            before += piece.lines;
            start += piece.len();
        }
        self.len
    }

    /// From its first letter to its last, without what ends it.
    pub fn line(&self, line: usize) -> Range<usize> {
        let (start, next) = (self.line_start(line), self.line_start(line + 1));
        if line >= self.ends {
            return start..self.len;
        }
        let end = next - 1;
        let cr = end > start && self.byte(end - 1) == Some(b'\r');
        start..end - cr as usize
    }

    pub fn line_of(&self, at: usize) -> usize {
        let (i, start) = self.find(at);
        let before: usize = self.pieces[..i].iter().map(|p| p.lines).sum();
        before + self.pieces.get(i).map_or(0, |p| count(&p.bytes()[..at - start]))
    }

    /// The character that begins here.
    pub fn char_at(&self, at: usize) -> Option<char> {
        let bytes = self.bytes(at..(at + 4).min(self.len));
        let long = match bytes.first()? {
            0..0x80 => 1,
            0..0xe0 => 2,
            0..0xf0 => 3,
            _ => 4,
        };
        std::str::from_utf8(bytes.get(..long)?).ok()?.chars().next()
    }

    /// The character that ends here.
    pub fn char_before(&self, at: usize) -> Option<char> {
        let bytes = self.bytes(at.saturating_sub(4)..at);
        let from = bytes.iter().rposition(|b| b & 0xc0 != 0x80)?;
        std::str::from_utf8(&bytes[from..]).ok()?.chars().next()
    }

    /// The nearest place at or before this one that is between two characters.
    pub fn round(&self, at: usize) -> usize {
        let mut at = at.min(self.len);
        while at > 0 && self.byte(at).is_some_and(|b| b & 0xc0 == 0x80) {
            at -= 1;
        }
        if at > 0 && self.byte(at) == Some(b'\n') && self.byte(at - 1) == Some(b'\r') { at - 1 } else { at }
    }
}

/// Puts small neighbours together.
fn join(parts: Vec<Piece>) -> Vec<Piece> {
    let mut joined: Vec<Piece> = Vec::with_capacity(parts.len());
    for piece in parts.into_iter().filter(|p| p.len() > 0) {
        match joined.last_mut() {
            Some(last)
                if Arc::ptr_eq(&last.data, &piece.data)
                    && last.to == piece.from
                    && last.len() + piece.len() <= MOST =>
            {
                last.to = piece.to;
                last.lines += piece.lines;
            }
            Some(last) if last.len() + piece.len() <= MOST => {
                let data = [last.bytes(), piece.bytes()].concat();
                let len = data.len();
                *last = Piece { data: Arc::new(data), from: 0, to: len, lines: last.lines + piece.lines };
            }
            _ => joined.push(piece),
        }
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same changes to a text and to a plain `String`: both have to say the same about everything.
    #[test]
    fn like_a_string() {
        let mut seed = 7u64;
        let mut random = |below: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % below.max(1)
        };
        let mut plain: String = (0..30_000).map(|i| format!("line {i} ä\u{1F600}\r\n")).collect();
        let mut text = Text::new(plain.clone());
        assert!(matches!(text.flat(), Cow::Borrowed(_)));
        let kept = (text.clone(), plain.clone());
        for step in 0..600 {
            let near = |at: usize, plain: &str| (0..=at).rev().find(|a| plain.is_char_boundary(*a)).unwrap();
            let from = near(random(plain.len() + 1), &plain);
            let long = if step % 50 == 0 { random(200_000) } else { random(30) };
            let to = near((from + long).min(plain.len()), &plain).max(from);
            let long = "long ".repeat(random(40_000) * (step % 40 == 0) as usize);
            let new = ["", "x", "\n", "two\nlines é", &long][random(5)];
            text.splice(from..to, &Text::from(new));
            plain.replace_range(from..to, new);
            assert_eq!((text.len(), text.lines()), (plain.len(), plain.matches('\n').count() + 1));
            let at = near(random(plain.len() + 1), &plain);
            assert_eq!(text.line_of(at), plain[..at].matches('\n').count());
            assert_eq!(text.char_at(at), plain[at..].chars().next());
            assert_eq!(text.char_before(at), plain[..at].chars().next_back());
            let line = random(text.lines() + 2);
            let start = if line == 0 { Some(0) } else { plain.match_indices('\n').nth(line - 1).map(|m| m.0 + 1) };
            assert_eq!(text.line_start(line), start.unwrap_or(plain.len()));
        }
        assert_eq!(text.flat(), plain.as_bytes());
        assert_eq!(&*text.slice(10..text.len() - 9).flat(), &plain.as_bytes()[10..plain.len() - 9]);
        // small pieces don't pile up, and what was there before is still whole
        assert!(text.pieces.len() < 4 * plain.len() / MOST + 8, "{} pieces", text.pieces.len());
        assert_eq!(kept.0.flat(), kept.1.as_bytes());
    }

    #[test]
    fn lines() {
        let text = Text::from("one\r\ntwo\n\nfour");
        let all: Vec<String> = (0..text.lines()).map(|l| text.string(text.line(l))).collect();
        assert_eq!(all, ["one", "two", "", "four"]);
        assert_eq!((text.round(4), text.round(3), text.round(99)), (3, 3, 14));
        let empty = Text::default();
        assert_eq!((empty.lines(), empty.line(0), empty.line_of(0), empty.char_before(0)), (1, 0..0, 0, None));
        assert!(empty.flat().is_empty());
    }
}
