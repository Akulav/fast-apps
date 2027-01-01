//! What the keyboard and the mouse do in a text: moving carets, selecting, scrolling.

use std::time::Instant;

use fast_common::canvas::{Mono, Rect, inside};
use fast_common::scroll::{self, Wheel};
use fast_common::window::Key;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::cells;
use crate::doc::{Doc, Sel};
use crate::layout::{Layout, Row, TAB};

/// Alt and the mouse select no more lines than this at once.
const COLUMN: usize = 100_000;

/// What the next picture has to show.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Reveal {
    #[default]
    No,
    /// The caret, with as little scrolling as possible.
    Near,
    /// The caret, with some lines around it.
    Middle,
    /// The line at the top stays there, though everything is broken anew.
    Stay,
}

/// What the mouse selects while it is held.
enum Held {
    /// From this on: a letter, a word or a line.
    Parts(Sel, Unit),
    /// A box, from this row and cell on.
    Column(Row, f32),
    /// The line at the edge.
    Scroll,
}

#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Letter,
    Word,
    Line,
}

#[derive(Default)]
pub struct Editor {
    pub layout: Layout,
    /// The size of the letters at 96 dpi.
    pub size: u32,
    pub wrap: bool,
    pub numbers: bool,
    pub spaces: bool,
    pub reveal: Reveal,
    pub line: scroll::Line,
    pub notch: Wheel,
    wheel: Wheel,
    // as it was drawn last
    pub mono: Mono,
    /// Where the text is, the numbers left of it excluded.
    pub area: Rect,
    pub whole: Rect,
    /// How many rows and cells fit.
    pub fit: usize,
    pub cells: usize,
    /// How much lower everything still is than it will be, in pixels: it glides there.
    pub shift: f32,
    /// How far down it goes.
    pub end: Row,
    /// The widest row that was seen, in cells.
    pub widest: usize,
    held: Option<Held>,
    doubled: Option<Instant>,
}

fn is_down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0 as i32) < 0 }
}

impl Editor {
    /// Before anything is asked about where things are.
    pub fn prepare(&mut self, doc: &mut Doc) {
        self.layout.prepare(doc, self.cells.max(1), self.wrap);
    }

    // ---- scrolling ----

    /// So many rows further down.
    pub fn scroll(&mut self, doc: &mut Doc, by: isize) {
        self.prepare(doc);
        let top = self.layout.nearest(doc, doc.top);
        let (to, _) = self.layout.step(doc, top, by);
        self.glide(doc, top, to);
    }

    /// Puts another row at the top. From nearby the text glides there.
    fn glide(&mut self, doc: &mut Doc, from: Row, to: Row) {
        let to = to.min(self.end);
        doc.top = to;
        let most = self.fit as isize * 2;
        let way = if to > from { most } else { -most };
        // how many rows that is, if it isn't far
        let mut rows = 0;
        let mut at = from;
        while at != to && rows != way {
            let (next, moved) = self.layout.step(doc, at, way.signum());
            if moved == 0 {
                break;
            }
            (at, rows) = (next, rows + moved);
        }
        let limit = self.fit as f32 * self.mono.line;
        self.shift = if at == to { (self.shift + rows as f32 * self.mono.line).clamp(-limit, limit) } else { 0.0 };
    }

    pub fn wheel(&mut self, doc: &mut Doc, by: f32, sideways: bool) {
        let rows = self.wheel.rows(by);
        if sideways {
            doc.left = (doc.left + rows as f32 * 3.0 * self.mono.cell).max(0.0);
        } else if rows != 0 {
            self.scroll(doc, rows);
        }
    }

    /// Finds out how far down it goes, and scrolls to where the caret is if that is wanted.
    pub fn settle(&mut self, doc: &mut Doc) {
        self.prepare(doc);
        let last = doc.text.lines() - 1;
        let bottom = (last, self.layout.line(doc, last).starts.len() - 1);
        self.end = self.layout.step(doc, bottom, 1 - self.fit as isize).0;
        doc.top = self.layout.nearest(doc, doc.top).min(self.end);
        let reveal = std::mem::take(&mut self.reveal);
        if !matches!(reveal, Reveal::Near | Reveal::Middle) || self.fit == 0 {
            return;
        }
        let (caret, cell) = self.layout.place(doc, doc.main().head);
        let lowest = self.layout.step(doc, doc.top, self.fit as isize - 1).0;
        if caret < doc.top || caret > lowest {
            let back = match reveal {
                Reveal::Middle => self.fit as isize / 2,
                _ if caret < doc.top => 0,
                _ => self.fit as isize - 1,
            };
            let (to, top) = (self.layout.step(doc, caret, -back).0, doc.top);
            self.glide(doc, top, to);
        }
        if !self.wrap {
            let (x, room) = (cell as f32 * self.mono.cell, self.area.right - self.area.left);
            let beside = (6.0 * self.mono.cell).min(room / 4.0);
            if x < doc.left {
                doc.left = (x - beside).max(0.0);
            } else if x > doc.left + room - beside {
                doc.left = x - room + beside;
            }
        }
    }

    /// How far down it is scrolled, between 0 and 1, and how much of it is shown.
    pub fn part(&mut self, doc: &Doc) -> (f32, f32) {
        if self.end == (0, 0) {
            return (0.0, 1.0);
        }
        let (top, end) = (self.far(doc, doc.top), self.far(doc, self.end));
        let lines = doc.text.lines() as f64;
        let shown = if self.by_line(doc) { self.fit as f64 / (lines + 1.0) } else { 1.0 - end / doc.text.len() as f64 };
        ((top / end) as f32, shown.clamp(0.0, 0.99) as f32)
    }

    /// Few lines that are very long are measured in letters.
    fn by_line(&self, doc: &Doc) -> bool {
        doc.text.lines() >= self.fit
    }

    fn far(&mut self, doc: &Doc, (number, row): Row) -> f64 {
        let line = self.layout.line(doc, number);
        if self.by_line(doc) {
            number as f64 + row as f64 / line.starts.len() as f64
        } else {
            (line.range.start + line.starts[row.min(line.starts.len() - 1)]) as f64
        }
    }

    fn scroll_to(&mut self, doc: &mut Doc, part: f32) {
        self.prepare(doc);
        let to = self.far(doc, self.end) * part as f64;
        doc.top = if part >= 1.0 {
            self.end
        } else if self.by_line(doc) {
            let line = to as usize;
            let rows = self.layout.line(doc, line).starts.len();
            (line, (to.fract() * rows as f64) as usize)
        } else {
            self.layout.place(doc, doc.text.round(to as usize)).0
        };
        self.shift = 0.0;
    }

    // ---- the keyboard ----

    /// Moves every caret.
    fn go(&mut self, doc: &mut Doc, select: bool, to: impl Fn(&mut Layout, &Doc, &Sel) -> (usize, Option<usize>)) {
        self.prepare(doc);
        let sels = doc.sels.clone();
        let moved = sels.iter().map(|sel| {
            let (head, goal) = to(&mut self.layout, doc, sel);
            Sel { anchor: if select { sel.anchor } else { head }, head, goal }
        });
        let moved = moved.collect();
        doc.select(moved);
        self.reveal = Reveal::Near;
    }

    /// So many rows up or down from a place, and the cell it wants to be in.
    fn row(layout: &mut Layout, doc: &Doc, sel: &Sel, by: isize) -> (usize, Option<usize>) {
        let (row, cell) = layout.place(doc, sel.head);
        let goal = sel.goal.unwrap_or(cell);
        let (to, moved) = layout.step(doc, row, by);
        let head = match moved {
            // no row there: to the beginning or the end
            0 if by < 0 => 0,
            0 => doc.text.len(),
            _ => layout.at(doc, to, goal as f32),
        };
        (head, Some(goal))
    }

    pub fn key(&mut self, doc: &mut Doc, key: Key) {
        let (ctrl, shift) = (key.ctrl, key.shift);
        let page = self.fit.saturating_sub(1).max(1) as isize;
        match key.code {
            VK_UP | VK_DOWN if key.alt => {
                let by = if key.code == VK_DOWN { 1 } else { -1 };
                if shift {
                    self.one_more(doc, by);
                }
            }
            _ if key.alt => {}
            VK_UP if ctrl => self.scroll(doc, -1),
            VK_DOWN if ctrl => self.scroll(doc, 1),
            VK_LEFT => self.go(doc, shift, |_, d, s| {
                let to = match ctrl {
                    true => d.word(s.head, false),
                    _ if !s.is_empty() && !shift => s.range().start,
                    _ => d.previous(s.head),
                };
                (to, None)
            }),
            VK_RIGHT => self.go(doc, shift, |_, d, s| {
                let to = match ctrl {
                    true => d.word(s.head, true),
                    _ if !s.is_empty() && !shift => s.range().end,
                    _ => d.next(s.head),
                };
                (to, None)
            }),
            VK_UP => self.go(doc, shift, |l, d, s| Self::row(l, d, s, -1)),
            VK_DOWN => self.go(doc, shift, |l, d, s| Self::row(l, d, s, 1)),
            VK_PRIOR | VK_NEXT => {
                let by = if key.code == VK_NEXT { page } else { -page };
                self.scroll(doc, by);
                self.go(doc, shift, |l, d, s| Self::row(l, d, s, by));
            }
            VK_HOME if ctrl => self.go(doc, shift, |_, _, _| (0, None)),
            VK_END if ctrl => self.go(doc, shift, |_, d, _| (d.text.len(), None)),
            // to the first letter, and from there to the very beginning
            VK_HOME => self.go(doc, shift, |l, d, s| {
                let ((number, row), _) = l.place(d, s.head);
                let line = l.line(d, number);
                let start = line.range.start + line.row(row).start;
                let first = line.range.start + d.indent(number).len();
                (if row == 0 && s.head != first { first } else { start }, None)
            }),
            VK_END => self.go(doc, shift, |l, d, s| {
                let ((number, row), _) = l.place(d, s.head);
                let line = l.line(d, number);
                let end = l.at(d, (number, row), f32::MAX);
                // a second time: to the end of the line, not only of the row
                (if s.head == end { line.range.end } else { end }, None)
            }),
            _ => {}
        }
    }

    /// Another caret above the first or below the last.
    fn one_more(&mut self, doc: &mut Doc, by: isize) {
        self.prepare(doc);
        let edge = if by > 0 { *doc.sels.last().unwrap() } else { doc.sels[0] };
        let (row, cell) = self.layout.place(doc, edge.head);
        let goal = edge.goal.unwrap_or(cell);
        let (to, moved) = self.layout.step(doc, row, by);
        if moved != 0 {
            let at = self.layout.at(doc, to, goal as f32);
            let mut sels = doc.sels.clone();
            sels.push(Sel { anchor: at, head: at, goal: Some(goal) });
            doc.select(sels);
            self.reveal = Reveal::Near;
        }
    }

    // ---- the mouse ----

    /// The row and the cell under the mouse. Above and below the window it goes on.
    fn under(&mut self, doc: &mut Doc, x: f32, y: f32) -> (Row, f32) {
        self.prepare(doc);
        let down = ((y - self.area.top) / self.mono.line.max(1.0)).floor().clamp(-3.0, self.fit as f32 + 3.0);
        let top = self.layout.nearest(doc, doc.top);
        let row = self.layout.step(doc, top, down as isize).0;
        (row, ((x - self.area.left + doc.left) / self.mono.cell.max(1.0)).max(0.0))
    }

    /// The left button went down. False if that wasn't in the text.
    pub fn down(&mut self, doc: &mut Doc, x: f32, y: f32, double: bool) -> bool {
        if let Some(part) = self.line.grab(x, y) {
            self.scroll_to(doc, part);
            self.held = Some(Held::Scroll);
            return true;
        }
        if !inside(&self.whole, x, y) || doc.loading {
            return false;
        }
        let (row, cell) = self.under(doc, x, y);
        let at = self.layout.at(doc, row, cell);
        let third = !double
            && self.doubled.take().is_some_and(|d| d.elapsed().as_millis() < unsafe { GetDoubleClickTime() } as u128);
        self.doubled = double.then(Instant::now);
        if is_down(VK_MENU) {
            self.held = Some(Held::Column(row, cell));
            doc.select(vec![Sel::at(at)]);
            return true;
        }
        let unit = match (double, third || x < self.area.left) {
            (_, true) => Unit::Line,
            (true, _) => Unit::Word,
            _ => Unit::Letter,
        };
        if is_down(VK_CONTROL) && unit == Unit::Letter {
            // one caret more, or one less where there is one
            let mut sels = doc.sels.clone();
            match sels.iter().position(|s| s.is_empty() && s.head == at || s.range().contains(&at)) {
                Some(there) if sels.len() > 1 => {
                    sels.remove(there);
                }
                _ => sels.push(Sel::at(at)),
            }
            doc.select(sels);
            return true;
        }
        let from =
            if is_down(VK_SHIFT) && unit == Unit::Letter { Sel::at(doc.main().anchor) } else { unit.around(doc, at) };
        self.held = Some(Held::Parts(from, unit));
        self.stretch(doc, at);
        true
    }

    /// Selects from what was pressed to here.
    fn stretch(&mut self, doc: &mut Doc, at: usize) {
        let Some(Held::Parts(from, unit)) = &self.held else { return };
        let (from, to) = (from.range(), unit.around(doc, at).range());
        let sel = if to.start < from.start {
            Sel::new(from.end, to.start)
        } else {
            Sel::new(from.start, to.end.max(from.end))
        };
        doc.select(vec![sel]);
    }

    /// The mouse moved. True if it is held.
    pub fn drag(&mut self, doc: &mut Doc, x: f32, y: f32) -> bool {
        match self.held {
            None => return false,
            Some(Held::Scroll) => {
                if let Some(part) = self.line.drag(y) {
                    self.scroll_to(doc, part);
                }
            }
            Some(Held::Parts(..)) => {
                let (row, cell) = self.under(doc, x, y);
                let at = self.layout.at(doc, row, cell);
                self.stretch(doc, at);
            }
            Some(Held::Column(from, start)) => {
                let (to, cell) = self.under(doc, x, y);
                self.column(doc, from.min(to), from.max(to), start, cell);
            }
        }
        true
    }

    /// A box: the same cells in every row.
    fn column(&mut self, doc: &mut Doc, first: Row, last: Row, from: f32, to: f32) {
        let (mut sels, mut row) = (Vec::new(), first);
        let edge = from.min(to).round() as usize;
        while row <= last && sels.len() < COLUMN {
            let line = self.layout.line(doc, row.0);
            let range = line.row(row.1);
            let words = &line.words[range.clone()];
            // rows that end before the box begins have no part in it
            if cells::cell_of(words, words.len(), TAB) >= edge {
                sels.push(Sel::new(self.layout.at(doc, row, from), self.layout.at(doc, row, to)));
            }
            let (next, moved) = self.layout.step(doc, row, 1);
            if moved == 0 {
                break;
            }
            row = next;
        }
        doc.select(sels);
    }

    /// Goes on selecting while the mouse is held above or below the window. True if something moved.
    pub fn beyond(&mut self, doc: &mut Doc, (x, y): (f32, f32)) -> bool {
        if !matches!(self.held, Some(Held::Parts(..) | Held::Column(..))) {
            return false;
        }
        let line = self.mono.line.max(1.0);
        let far = if y < self.area.top {
            ((y - self.area.top) / line).floor()
        } else if y > self.area.bottom {
            ((y - self.area.bottom) / line).ceil()
        } else {
            0.0
        };
        if !self.wrap && (x > self.area.right || x < self.area.left && doc.left > 0.0) {
            let by = if x > self.area.right { 2.0 } else { -2.0 };
            doc.left = (doc.left + by * self.mono.cell).max(0.0);
        } else if far == 0.0 {
            return false;
        }
        if far != 0.0 {
            self.scroll(doc, far as isize);
            self.shift = 0.0;
        }
        self.drag(doc, x, y)
    }

    /// The button is up. True if it was held.
    pub fn let_go(&mut self) -> bool {
        self.line.let_go();
        self.held.take().is_some()
    }

    /// What is selected stays so if the mouse is on it. False if it wasn't in the text.
    pub fn right_click(&mut self, doc: &mut Doc, x: f32, y: f32) -> bool {
        if !inside(&self.whole, x, y) || doc.loading {
            return false;
        }
        let (row, cell) = self.under(doc, x, y);
        let at = self.layout.at(doc, row, cell);
        if !doc.sels.iter().any(|s| !s.is_empty() && s.range().start <= at && at <= s.range().end) {
            doc.select(vec![Sel::at(at)]);
        }
        true
    }
}

impl Unit {
    /// What belongs to a place: nothing, its word or its line with what ends it.
    fn around(self, doc: &Doc, at: usize) -> Sel {
        let range = match self {
            Unit::Letter => at..at,
            Unit::Word => doc.word_at(at),
            Unit::Line => {
                let line = doc.text.line_of(at);
                doc.text.line_start(line)..doc.text.line_start(line + 1)
            }
        };
        Sel::new(range.start, range.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::Text;
    use fast_common::canvas::rect;

    fn new(words: &str) -> (Editor, Doc) {
        let mut doc = Doc::new(1, "New 1".into());
        doc.replace_all(Text::from(words));
        let area = rect(0.0, 0.0, 100.0, 50.0);
        let mono = Mono { cell: 10.0, line: 10.0 };
        (Editor { mono, area, whole: area, fit: 5, cells: 10, wrap: true, ..Editor::default() }, doc)
    }

    fn press(e: &mut Editor, d: &mut Doc, code: VIRTUAL_KEY, keys: &str) -> Sel {
        let has = |c| keys.contains(c);
        e.key(d, Key { code, ctrl: has('c'), shift: has('s'), alt: has('a') });
        d.main()
    }

    #[test]
    fn carets() {
        let (mut e, mut d) = new("  long words here\r\nab\r\n\r\nlast line");
        // rows: "  long ", "words here", "ab", "", "last line"
        assert_eq!(press(&mut e, &mut d, VK_END, "").head, 6);
        assert_eq!(press(&mut e, &mut d, VK_END, "").head, 17);
        assert_eq!(press(&mut e, &mut d, VK_HOME, "").head, 7);
        assert_eq!(press(&mut e, &mut d, VK_UP, "").head, 0);
        assert_eq!(press(&mut e, &mut d, VK_HOME, "").head, 2);
        assert_eq!(press(&mut e, &mut d, VK_HOME, "").head, 0);
        // through shorter rows, and back to the same cell
        d.select(vec![Sel::at(12)]);
        assert_eq!([(); 3].map(|_| press(&mut e, &mut d, VK_DOWN, "").head), [21, 23, 30]);
        assert_eq!(press(&mut e, &mut d, VK_DOWN, "").head, d.text.len());
        assert_eq!(press(&mut e, &mut d, VK_HOME, "cs"), Sel::new(d.text.len(), 0));
        d.select(vec![Sel::at(19)]);
        press(&mut e, &mut d, VK_DOWN, "as");
        press(&mut e, &mut d, VK_DOWN, "as");
        assert_eq!(d.sels.iter().map(|s| s.head).collect::<Vec<_>>(), [19, 23, 25]);
    }

    #[test]
    fn scrolling() {
        let (mut e, mut d) = new(&"line\n".repeat(100));
        e.settle(&mut d);
        assert_eq!((e.end, e.part(&d).0), ((96, 0), 0.0));
        e.scroll(&mut d, 3);
        assert_eq!((d.top, e.shift), ((3, 0), 30.0));
        press(&mut e, &mut d, VK_END, "c");
        e.settle(&mut d);
        assert_eq!((d.top, e.part(&d).0), ((96, 0), 1.0));
        e.scroll_to(&mut d, 0.5);
        assert_eq!(d.top, (48, 0));
        d.select(vec![Sel::at(0)]);
        e.reveal = Reveal::Near;
        e.settle(&mut d);
        assert_eq!(d.top, (0, 0));
        // one line that is long enough for many rows
        let (mut e, mut d) = new(&"x".repeat(1000));
        e.settle(&mut d);
        assert_eq!(e.end, (0, 95));
        e.scroll_to(&mut d, 0.5);
        assert_eq!(d.top, (0, 47));
    }

    #[test]
    fn mouse() {
        let (mut e, mut d) = new("one two\nthree\nx\nfour five");
        e.settle(&mut d);
        assert!(e.down(&mut d, 41.0, 5.0, true));
        assert_eq!(d.main(), Sel::new(4, 7));
        e.drag(&mut d, 1.0, 5.0);
        assert_eq!(d.main(), Sel::new(7, 0));
        assert!(e.let_go() && !e.drag(&mut d, 5.0, 5.0));
        // a box: the short line in between has no part in it
        e.column(&mut d, (0, 0), (3, 0), 2.0, 4.0);
        assert_eq!(d.sels, [Sel::new(2, 4), Sel::new(10, 12), Sel::new(18, 20)]);
        assert!(!e.down(&mut d, 500.0, 5.0, false));
    }
}
