//! Where everything in a document is: its lines broken into rows, and their colours. Only for the lines that somebody
//! looks at, and kept until something changes.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::rc::Rc;

use crate::cells;
use crate::doc::Doc;
use crate::lang::{Spans, State};

/// Lines read at once.
const BLOCK: usize = 64;
/// Colours are found out from this far before what is shown, if what is before that isn't known.
const BACK: usize = 256 * 1024;
/// Longer lines have no colours.
const LONG: usize = 64 * 1024;
/// How many cells a tab goes.
pub const TAB: usize = 4;

pub struct Line {
    pub range: Range<usize>,
    pub words: String,
    /// Where each row begins in it.
    pub starts: Vec<usize>,
}

impl Line {
    pub fn row(&self, row: usize) -> Range<usize> {
        let row = row.min(self.starts.len() - 1);
        self.starts[row]..self.starts.get(row + 1).copied().unwrap_or(self.words.len())
    }

    /// The row a place in the line is in.
    pub fn row_of(&self, at: usize) -> usize {
        self.starts.partition_point(|s| *s <= at) - 1
    }
}

/// A line and the row in it.
pub type Row = (usize, usize);

#[derive(Default)]
pub struct Layout {
    /// The document, its version, and how many cells a row has.
    key: (u64, u64, usize),
    wrap: bool,
    lines: HashMap<usize, Rc<Line>>,
    /// For which document and language, and how each line begins.
    coloured: (u64, usize),
    states: BTreeMap<usize, State>,
}

impl Layout {
    /// Before anything else is asked: what is known may be about another document.
    pub fn prepare(&mut self, doc: &mut Doc, cells: usize, wrap: bool) {
        let cells = if wrap { cells.clamp(1, cells::LONGEST) } else { cells::LONGEST };
        if (self.key, self.wrap) != ((doc.id, doc.version, cells), wrap) {
            (self.key, self.wrap) = ((doc.id, doc.version, cells), wrap);
            self.lines.clear();
        }
        let coloured = (doc.id, std::ptr::from_ref(doc.lang) as usize);
        if self.coloured != coloured {
            self.coloured = coloured;
            self.states.clear();
        }
        let edited = std::mem::replace(&mut doc.edited, usize::MAX);
        if edited != usize::MAX {
            // the line that changed begins as it did, those after it may not
            self.states.split_off(&(doc.text.line_of(edited.min(doc.text.len())) + 1));
        }
    }

    pub fn line(&mut self, doc: &Doc, line: usize) -> Rc<Line> {
        if let Some(known) = self.lines.get(&line) {
            return known.clone();
        }
        if self.lines.len() > 4000 {
            self.lines.clear();
        }
        let (cells, wrap) = (self.key.2, self.wrap);
        let laid = |range: Range<usize>, words: String| {
            let starts = cells::rows(&words, cells, TAB, wrap);
            Rc::new(Line { range, words, starts })
        };
        // many at once: to find one, all pieces of the text are gone through
        let start = doc.text.line_start(line);
        let part = doc.text.bytes(start..(start + 32 * 1024).min(doc.text.len()));
        let mut from = 0;
        for (i, end) in memchr::memchr_iter(b'\n', &part).take(BLOCK).enumerate() {
            let to = end - (end > from && part[end - 1] == b'\r') as usize;
            let words = String::from_utf8_lossy(&part[from..to]).into_owned();
            self.lines.entry(line + i).or_insert_with(|| laid(start + from..start + to, words));
            from = end + 1;
        }
        self.lines
            .entry(line)
            .or_insert_with(|| {
                let range = doc.text.line(line);
                laid(range.clone(), doc.text.string(range))
            })
            .clone()
    }

    /// The row a place is in, and its cell there.
    pub fn place(&mut self, doc: &Doc, at: usize) -> (Row, usize) {
        let number = doc.text.line_of(at);
        let line = self.line(doc, number);
        let within = (at - line.range.start).min(line.words.len());
        let row = line.row_of(within);
        let start = line.starts[row];
        ((number, row), cells::cell_of(&line.words[start..], within - start, TAB))
    }

    /// The place in a row that is nearest to a cell. The end of a row is the beginning of the next, so the last letter of
    /// a broken one is as far as it goes.
    pub fn at(&mut self, doc: &Doc, (number, row): Row, cell: f32) -> usize {
        let line = self.line(doc, number);
        let range = line.row(row);
        let words = &line.words[range.clone()];
        let mut place = cells::place_at(words, cell, TAB);
        if place == words.len() && row + 1 < line.starts.len() {
            place = cells::before(words);
        }
        line.range.start + range.start + place
    }

    /// So many rows further down, or up, and how many of them there were.
    pub fn step(&mut self, doc: &Doc, from: Row, by: isize) -> (Row, isize) {
        let (mut line, mut row, mut left) = (from.0, from.1, by);
        while left != 0 {
            if left > 0 {
                let rest = self.line(doc, line).starts.len() - 1 - row.min(self.line(doc, line).starts.len() - 1);
                if rest as isize >= left {
                    return ((line, row + left as usize), by);
                }
                if line + 1 >= doc.text.lines() {
                    return ((line, row + rest), by - left + rest as isize);
                }
                left -= rest as isize + 1;
                (line, row) = (line + 1, 0);
            } else {
                if row as isize >= -left {
                    return ((line, row - -left as usize), by);
                }
                if line == 0 {
                    return ((0, 0), by - left - row as isize);
                }
                left += row as isize + 1;
                line -= 1;
                row = self.line(doc, line).starts.len() - 1;
            }
        }
        ((line, row), by)
    }

    /// The same row in a text that may have been broken anew since.
    pub fn nearest(&mut self, doc: &Doc, (line, row): Row) -> Row {
        let line = line.min(doc.text.lines() - 1);
        (line, row.min(self.line(doc, line).starts.len() - 1))
    }

    /// The colours of a line.
    pub fn colours(&mut self, doc: &Doc, number: usize) -> Spans {
        let mut spans = Spans::new();
        if doc.lang.is_plain() {
            return spans;
        }
        if self.states.len() > 200_000 {
            self.states.clear();
        }
        let known = self.states.range(..=number).next_back().map(|(line, state)| (*line, *state));
        let start = doc.text.line_start(number);
        let (mut line, mut state) = known.unwrap_or((0, State::Normal));
        // far away, nobody knows; to begin anew is nearly always right
        if start - doc.text.line_start(line) > BACK {
            (line, state) = (doc.text.line_of(start - BACK) + 1, State::Normal);
        }
        while line <= number {
            self.states.insert(line, state);
            let words = self.line(doc, line);
            spans.clear();
            if words.words.len() <= LONG {
                state = doc.lang.colour(&words.words, state, &mut spans);
            }
            line += 1;
        }
        self.states.insert(line, state);
        spans
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{Kind, Sel};
    use crate::lang;
    use crate::text::Text;

    fn doc(words: &str) -> Doc {
        let mut doc = Doc::new(1, "New 1".into());
        doc.replace_all(Text::from(words));
        doc
    }

    #[test]
    fn rows() {
        let mut d = doc("one two three\r\n\r\nfour five");
        let mut l = Layout::default();
        l.prepare(&mut d, 8, true);
        // "one two |three", "", "four |five"
        assert_eq!(
            [0, 7, 8, 13, 15, 17, 22, 26].map(|at| l.place(&d, at)),
            [((0, 0), 0), ((0, 0), 7), ((0, 1), 0), ((0, 1), 5), ((1, 0), 0), ((2, 0), 0), ((2, 1), 0), ((2, 1), 4)]
        );
        assert_eq!(l.at(&d, (0, 0), 90.0), 7);
        assert_eq!((l.at(&d, (0, 1), 90.0), l.at(&d, (2, 1), 1.0)), (13, 23));
        assert_eq!(l.step(&d, (0, 0), 3), ((2, 0), 3));
        assert_eq!(l.step(&d, (0, 1), 9), ((2, 1), 3));
        assert_eq!(l.step(&d, (2, 1), -3), ((0, 1), -3));
        assert_eq!(l.step(&d, (2, 0), -9), ((0, 0), -3));
        l.prepare(&mut d, 8, false);
        assert_eq!(l.place(&d, 13), ((0, 0), 13));
        assert_eq!(l.nearest(&d, (9, 9)), (2, 0));
    }

    /// The colours after a change are those that reading it all anew would give.
    #[test]
    fn colours() {
        let mut d = doc(&"let a = 1;\n".repeat(200));
        d.lang = lang::of_name("a.rs");
        let mut l = Layout::default();
        l.prepare(&mut d, 80, true);
        let plain = l.colours(&d, 150);
        assert!(!plain.is_empty());
        let middle = d.text.line_start(100);
        d.select(vec![Sel::at(middle)]);
        d.write("/*", Kind::Typed);
        l.prepare(&mut d, 80, true);
        assert_eq!(l.colours(&d, 99), plain);
        assert_eq!(l.colours(&d, 150), [(0, 10, lang::Kind::Comment)]);
        d.undo();
        l.prepare(&mut d, 80, true);
        assert_eq!(l.colours(&d, 150), plain);
    }

    /// A line of some megabytes, and a text of many lines: nothing takes long.
    #[test]
    fn large() {
        let mut d = doc(&"word ".repeat(1_000_000));
        let mut l = Layout::default();
        l.prepare(&mut d, 100, true);
        assert_eq!(l.place(&d, 4_999_999).0.0, 0);
        assert_eq!(l.step(&d, (0, 0), isize::MAX / 2).0, (0, 49_999));
    }
}
