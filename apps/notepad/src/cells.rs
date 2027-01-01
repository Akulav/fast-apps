//! Every letter stands in a cell of a grid, so where it is needs no drawing: letters take one cell, Chinese and the like
//! two, marks on letters none, and a tab goes on to the next stop. Lines that are too long are broken into rows.

/// A line without a break after this many cells would be too long to draw.
pub const LONGEST: usize = 10_000;

/// How many cells a character takes that begins at a cell.
pub fn width(c: char, at: usize, tab: usize) -> usize {
    match c as u32 {
        9 => tab - at % tab,
        0..0x300 => 1,
        0x300..=0x36f | 0x483..=0x489 | 0x591..=0x5bd | 0x610..=0x61a | 0x64b..=0x65f | 0xe31 | 0xe34..=0xe3a => 0,
        0xe47..=0xe4e | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x2064 => 0,
        0x20d0..=0x20ff | 0xfe00..=0xfe0f | 0xfe20..=0xfe2f | 0xfeff | 0x1f3fb..=0x1f3ff | 0xe0100..=0xe01ef => 0,
        0x1100..=0x115f | 0x2e80..=0x303e | 0x3041..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff => 2,
        0xfe30..=0xfe6f | 0xff00..=0xff60 | 0xffe0..=0xffe6 | 0x1f300..=0x1f64f | 0x1f680..=0x1f6ff => 2,
        0x1f900..=0x1f9ff | 0x1fa70..=0x1faff | 0x20000..=0x3fffd => 2,
        _ => 1,
    }
}

/// The characters of a row, where each is, and how many cells it takes. Pictures joined to one take the room of the first.
pub fn steps(row: &str, tab: usize) -> impl Iterator<Item = (usize, char, usize)> {
    let (mut cell, mut joined) = (0, false);
    row.char_indices().map(move |(at, c)| {
        let wide = if joined { 0 } else { width(c, cell, tab) };
        joined = c == '\u{200d}';
        cell += wide;
        (at, c, wide)
    })
}

/// Where the rows of a line begin, the first always at 0. With `words` it is broken between words, if there is room.
pub fn rows(line: &str, most: usize, tab: usize, words: bool) -> Vec<usize> {
    let mut starts = vec![0];
    if line.len() * if line.contains('\t') { tab } else { 1 } <= most {
        return starts; // no character takes more cells than bytes, but for a tab
    }
    // `gap`: after the last space, where the row can be broken
    let (mut cell, mut gap) = (0, None);
    let mut joined = false;
    for (at, c) in line.char_indices() {
        let wide = if joined { 0 } else { width(c, cell, tab) };
        joined = c == '\u{200d}';
        if cell + wide > most && at > *starts.last().unwrap() {
            let to = gap.filter(|_| words && !c.is_whitespace()).unwrap_or(at);
            starts.push(to);
            gap = None;
            cell = cell_of(&line[to..at], at - to, tab);
        }
        // a tab goes another way at the beginning of a row
        cell += if c == '\t' { width(c, cell, tab) } else { wide };
        if c.is_whitespace() {
            gap = Some(at + c.len_utf8());
        }
    }
    starts
}

/// The cell at which a place in a row is.
pub fn cell_of(row: &str, at: usize, tab: usize) -> usize {
    steps(&row[..at], tab).map(|s| s.2).sum()
}

/// The place in a row that is nearest to a cell.
pub fn place_at(row: &str, cell: f32, tab: usize) -> usize {
    let mut now = 0;
    for (at, _, wide) in steps(row, tab) {
        if wide > 0 && now as f32 + wide as f32 / 2.0 > cell {
            return at;
        }
        now += wide;
    }
    row.len()
}

/// The end of the character that begins here, with the marks and the parts of a picture that belong to it.
pub fn after(text: &str) -> usize {
    let mut chars = text.char_indices().peekable();
    let Some((_, first)) = chars.next() else { return 0 };
    if first == '\r' && text[1..].starts_with('\n') {
        return 2;
    }
    let mut joined = false;
    for (at, c) in chars {
        if !(joined || width(c, 0, 4) == 0) {
            return at;
        }
        joined = c == '\u{200d}';
    }
    text.len()
}

/// Where the last character of a text begins, in the same sense.
pub fn before(text: &str) -> usize {
    if text.ends_with("\r\n") {
        return text.len() - 2;
    }
    let mut at = text.len();
    for (from, c) in text.char_indices().rev() {
        at = from;
        if width(c, 0, 4) > 0 && !text[..from].ends_with('\u{200d}') {
            break;
        }
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid() {
        let line = "a\tb世c";
        assert_eq!(["a", "a\t", "a\tb", "a\tb世"].map(|t| cell_of(line, t.len(), 4)), [1, 4, 5, 7]);
        // four people in one picture
        let family = "👨\u{200d}👩\u{200d}👧\u{200d}👦x";
        assert_eq!((cell_of(family, family.len(), 4), place_at(family, 2.0, 4)), (3, family.len() - 1));
        for (cell, at) in [(0.2, 0), (0.8, 1), (2.0, 1), (3.0, 2), (5.5, 3), (6.5, 6), (50.0, 7)] {
            assert_eq!(place_at(line, cell, 4), at, "{cell}");
        }
    }

    #[test]
    fn breaking() {
        let parts = |line: &str, most, words| {
            let starts = rows(line, most, 4, words);
            let ends = starts[1..].iter().copied().chain([line.len()]);
            starts.iter().zip(ends).map(|(a, b)| line[*a..b].to_string()).collect::<Vec<_>>()
        };
        assert_eq!(parts("short", 10, true), ["short"]);
        assert_eq!(parts("", 10, true), [""]);
        assert_eq!(parts("one two three", 8, true), ["one two ", "three"]);
        assert_eq!(parts("one two three", 8, false), ["one two ", "three"]);
        assert_eq!(parts("one twothree", 8, true), ["one ", "twothree"]);
        assert_eq!(parts("abcdefghij", 4, true), ["abcd", "efgh", "ij"]);
        assert_eq!(parts("世世世", 4, true), ["世世", "世"]);
        assert_eq!(parts("a\tb\tc", 5, false), ["a\tb", "\tc"]);
        // wider than the window: still one in each row, and no end without one
        assert_eq!(parts("世世", 1, true), ["世", "世"]);
    }

    #[test]
    fn characters() {
        for (text, parts) in [("ab", 1), ("e\u{301}x", 3), ("\r\nx", 2), ("👨\u{200d}👩x", 11), ("", 0)] {
            assert_eq!(after(text), parts, "{text:?}");
            assert_eq!(before(&text[..parts]), 0, "{text:?}");
        }
    }
}
