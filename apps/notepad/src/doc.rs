//! A document that is being written: its text, where the carets are, and everything that was done to it.

use std::ops::Range;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::cells;
use crate::file::{Encoding, Ends, Stamp};
use crate::find::Found;
use crate::lang::{self, Lang};
use crate::text::Text;

/// How many changes can be undone.
const STEPS: usize = 100_000;
/// Typing goes on as one change if the next letter comes this soon.
const PAUSE: Duration = Duration::from_millis(1500);

/// A caret, and the other end of what is selected with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sel {
    pub anchor: usize,
    pub head: usize,
    /// The cell it wants to be in when it goes up and down through shorter lines.
    pub goal: Option<usize>,
}

impl Sel {
    pub fn at(at: usize) -> Sel {
        Sel { anchor: at, head: at, goal: None }
    }
    pub fn new(anchor: usize, head: usize) -> Sel {
        Sel { anchor, head, goal: None }
    }
    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

/// `new` is where `old` was.
#[derive(Clone)]
struct Edit {
    at: usize,
    old: Text,
    new: Text,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Typed,
    Erased,
    Other,
}

struct Step {
    /// From the front to the back, each where it was before all of them.
    edits: Vec<Edit>,
    before: Vec<Sel>,
    after: Vec<Sel>,
    kind: Kind,
    when: Instant,
    /// Belongs to the one before: both are undone together.
    joined: bool,
    /// Which states of the document it leads from and to.
    from: u64,
    state: u64,
}

pub struct Doc {
    /// The same as long as the program runs.
    pub id: u64,
    pub text: Text,
    pub path: Option<PathBuf>,
    /// How the file was when it was read or written last.
    pub stamp: Option<Stamp>,
    /// The name of one without a file.
    pub name: String,
    pub encoding: Encoding,
    pub ends: Ends,
    pub lang: &'static Lang,
    /// In order, and none touches the next. Never empty.
    pub sels: Vec<Sel>,
    /// The line at the top of the window, and the row of it.
    pub top: (usize, usize),
    /// How far it is scrolled to the right, in pixels.
    pub left: f32,
    /// Goes up with every change, back and forth.
    pub version: u64,
    steps: Vec<Step>,
    undone: Vec<Step>,
    state: u64,
    saved: Option<u64>,
    last_state: u64,
    pub found: Option<Found>,
    /// It is still being read, or nobody asked for it yet (`waiting`). Until then it can't be changed.
    pub loading: bool,
    pub waiting: bool,
    /// It is being written into its file.
    pub saving: bool,
    /// And then once more, as it changed meanwhile.
    pub again: bool,
    /// The first place that changed since somebody asked.
    pub edited: usize,
    /// What the lines of the file are indented with.
    pub unit: Option<&'static str>,
    /// The file changed while there are changes here too.
    pub outside: bool,
    /// Some of it could not be read as text: saved, it would not be the same.
    pub damaged: bool,
}

impl Doc {
    pub fn new(id: u64, name: String) -> Doc {
        Doc {
            id,
            text: Text::default(),
            path: None,
            stamp: None,
            name,
            encoding: Encoding::Utf8,
            ends: Ends::CrLf,
            lang: lang::plain(),
            sels: vec![Sel::at(0)],
            top: (0, 0),
            left: 0.0,
            version: 0,
            steps: Vec::new(),
            undone: Vec::new(),
            state: 0,
            saved: Some(0),
            last_state: 0,
            found: None,
            loading: false,
            waiting: false,
            saving: false,
            again: false,
            edited: 0,
            unit: None,
            outside: false,
            damaged: false,
        }
    }

    pub fn title(&self) -> String {
        let name = self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        name.unwrap_or_else(|| self.name.clone())
    }

    /// Is there something that is not in the file?
    pub fn changed(&self) -> bool {
        self.saved != Some(self.state)
    }

    /// Nothing was ever written into it.
    pub fn untouched(&self) -> bool {
        self.path.is_none() && self.text.is_empty() && !self.loading
    }

    pub fn state(&self) -> u64 {
        self.state
    }

    pub fn saved_as(&mut self, state: u64) {
        self.saved = Some(state);
    }

    /// What it says is in no file.
    pub fn unsaved(&mut self) {
        self.saved = None;
    }

    /// Another text, from the file. What was done before can't be undone anymore.
    pub fn replace_all(&mut self, text: Text) {
        self.text = text;
        self.version += 1;
        self.steps.clear();
        self.undone.clear();
        self.last_state += 1;
        self.state = self.last_state;
        self.saved = Some(self.state);
        self.found = None;
        self.edited = 0;
        self.unit = unit_of(&self.text);
        self.keep_inside();
    }

    fn keep_inside(&mut self) {
        for sel in &mut self.sels {
            (sel.anchor, sel.head) = (self.text.round(sel.anchor), self.text.round(sel.head));
        }
        self.tidy();
        self.top.0 = self.top.0.min(self.text.lines() - 1);
    }

    pub fn main(&self) -> Sel {
        *self.sels.last().unwrap()
    }

    pub fn select(&mut self, sels: Vec<Sel>) {
        if !sels.is_empty() {
            self.sels = sels;
            self.tidy();
        }
    }

    /// Puts the carets in order; those that meet become one.
    fn tidy(&mut self) {
        if self.sels.len() < 2 {
            return;
        }
        self.sels.sort_by_key(|s| (s.range().start, s.range().end));
        let mut tidy: Vec<Sel> = Vec::with_capacity(self.sels.len());
        for sel in self.sels.drain(..) {
            match tidy.last_mut() {
                Some(last)
                    if sel.range().start < last.range().end
                        || sel.range().start == last.range().end && (sel.is_empty() || last.is_empty()) =>
                {
                    let range = last.range().start..last.range().end.max(sel.range().end);
                    let back = if last.is_empty() { sel.head < sel.anchor } else { last.head < last.anchor };
                    *last = if back { Sel::new(range.end, range.start) } else { Sel::new(range.start, range.end) };
                }
                _ => tidy.push(sel),
            }
        }
        self.sels = tidy;
    }

    // ---- changing ----

    /// Puts new texts in the places of old ones, as one change. The carets go behind what is new, or to `after`.
    pub fn change(&mut self, mut edits: Vec<(Range<usize>, Text)>, kind: Kind, after: Option<Vec<Sel>>) {
        edits.retain(|(range, new)| !range.is_empty() || !new.is_empty());
        if edits.is_empty() || self.loading {
            return;
        }
        edits.sort_by_key(|e| e.0.start);
        self.edited = self.edited.min(edits[0].0.start);
        let before = self.sels.clone();
        let edits: Vec<Edit> =
            edits.into_iter().map(|(r, new)| Edit { at: r.start, old: self.text.slice(r), new }).collect();
        for edit in edits.iter().rev() {
            self.text.splice(edit.at..edit.at + edit.old.len(), &edit.new);
        }
        let sels = after.unwrap_or_else(|| {
            let mut moved = 0;
            let behind = |e: &Edit| {
                let at = (e.at + e.new.len()) as isize + moved;
                moved += e.new.len() as isize - e.old.len() as isize;
                Sel::at(at as usize)
            };
            edits.iter().map(behind).collect()
        });
        let now = Instant::now();
        let joined = self.steps.last().is_some_and(|last| {
            kind != Kind::Other
                && kind == last.kind
                && last.after == before
                && last.edits.len() == edits.len()
                && now - last.when < PAUSE
                && self.saved != Some(self.state)
                && !starts_a_word(&last.edits[0], &edits[0])
        });
        let from = self.state;
        self.version += 1;
        self.last_state += 1;
        self.state = self.last_state;
        self.undone.clear();
        self.sels = sels;
        self.tidy();
        let after = self.sels.clone();
        self.steps.push(Step { edits, before, after, kind, when: now, joined, from, state: self.state });
        if self.steps.len() > STEPS {
            self.steps.drain(..STEPS / 10);
            self.steps[0].joined = false;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.steps.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let any = !self.steps.is_empty();
        while let Some(step) = self.steps.pop() {
            self.edited = self.edited.min(step.edits[0].at);
            for edit in &step.edits {
                self.text.splice(edit.at..edit.at + edit.new.len(), &edit.old);
            }
            self.sels = step.before.clone();
            self.version += 1;
            self.state = step.from;
            let more = step.joined;
            self.undone.push(step);
            if !more {
                break;
            }
        }
        any
    }

    pub fn redo(&mut self) -> bool {
        let any = !self.undone.is_empty();
        while let Some(step) = self.undone.pop() {
            self.edited = self.edited.min(step.edits[0].at);
            for edit in step.edits.iter().rev() {
                self.text.splice(edit.at..edit.at + edit.old.len(), &edit.new);
            }
            self.sels = step.after.clone();
            self.version += 1;
            self.state = step.state;
            self.steps.push(step);
            if !self.undone.last().is_some_and(|s| s.joined) {
                break;
            }
        }
        any
    }

    /// Writes a text at every caret, in the place of what is selected.
    pub fn write(&mut self, text: &str, kind: Kind) {
        let new = Text::new(self.ends.apply(text));
        let edits = self.sels.iter().map(|s| (s.range(), new.clone())).collect();
        self.change(edits, kind, None);
    }

    /// As many lines as there are carets: each gets its own.
    pub fn paste(&mut self, text: &str) {
        let lines: Vec<&str> = text.lines().collect();
        if self.sels.len() < 2 || lines.len() != self.sels.len() {
            return self.write(text, Kind::Other);
        }
        let edits = self.sels.iter().zip(lines).map(|(s, line)| (s.range(), Text::from(line))).collect();
        self.change(edits, Kind::Other, None);
    }

    /// What is selected; without that the line of the caret.
    pub fn copied(&self) -> String {
        if self.sels.iter().all(Sel::is_empty) {
            let line = self.text.line_of(self.main().head);
            return self.text.string(self.text.line(line)) + "\r\n";
        }
        let parts: Vec<String> =
            self.sels.iter().filter(|s| !s.is_empty()).map(|s| self.text.string(s.range())).collect();
        // what other programs take for a line
        let all = parts.join("\n");
        if all.contains('\n') { Ends::CrLf.apply(&all) } else { all }
    }

    pub fn has_selection(&self) -> bool {
        self.sels.iter().any(|s| !s.is_empty())
    }

    pub fn next(&self, at: usize) -> usize {
        // a picture of several people is long, and nothing is longer
        let end = self.text.round((at + 64).min(self.text.len())).max(at);
        let part = self.text.string(at..end);
        if part.is_empty() { self.text.len().min(at + 1) } else { at + cells::after(&part) }
    }

    pub fn previous(&self, at: usize) -> usize {
        let start = self.text.round(at.saturating_sub(64));
        let part = self.text.string(start..at);
        start + cells::before(&part)
    }

    /// To the next word, or to the one before.
    pub fn word(&self, mut at: usize, forward: bool) -> usize {
        let ahead = |at| if forward { self.text.char_at(at) } else { self.text.char_before(at) };
        let step = |at| if forward { self.next(at) } else { self.previous(at) };
        let skip = |at: &mut usize, what: Class| {
            let mut any = false;
            while ahead(*at).is_some_and(|c| class(c) == what) {
                *at = step(*at);
                any = true;
            }
            any
        };
        if let Some(Class::End) = ahead(at).map(class) {
            return step(at);
        }
        if forward {
            let _ = skip(&mut at, Class::Letter) || skip(&mut at, Class::Sign);
            skip(&mut at, Class::Space);
        } else {
            skip(&mut at, Class::Space);
            let _ = skip(&mut at, Class::Letter) || skip(&mut at, Class::Sign);
        }
        at
    }

    /// The word around a place.
    pub fn word_at(&self, at: usize) -> Range<usize> {
        let (after, before) = (self.text.char_at(at).map(class), self.text.char_before(at).map(class));
        let what = match (before, after) {
            (_, Some(Class::Letter)) | (Some(Class::Letter), _) => Class::Letter,
            (_, Some(what)) if what != Class::End => what,
            (Some(what), _) if what != Class::End => what,
            _ => return at..at,
        };
        let (mut from, mut to) = (at, at);
        while self.text.char_before(from).is_some_and(|c| class(c) == what) {
            from = self.previous(from);
        }
        while self.text.char_at(to).is_some_and(|c| class(c) == what) {
            to = self.next(to);
        }
        from..to
    }

    /// Takes away what is selected, or what lies between each caret and where `to` says.
    pub fn erase(&mut self, to: impl Fn(&Doc, usize) -> usize) {
        let part = |s: &Sel| if s.is_empty() { Sel::new(s.head, to(self, s.head)).range() } else { s.range() };
        let mut ranges: Vec<Range<usize>> = self.sels.iter().map(part).collect();
        ranges.sort_by_key(|r| r.start);
        // two carets in one word
        ranges.dedup_by(|b, a| {
            let meet = b.start < a.end;
            if meet {
                a.end = a.end.max(b.end);
            }
            meet
        });
        let kind = if self.has_selection() { Kind::Other } else { Kind::Erased };
        self.change(ranges.into_iter().map(|r| (r, Text::default())).collect(), kind, None);
    }

    /// Spaces and tabs at the beginning of a line.
    pub fn indent(&self, line: usize) -> String {
        let range = self.text.line(line);
        let start = self.text.string(range.start..self.text.round(range.end.min(range.start + 1000)).max(range.start));
        start.chars().take_while(|c| [' ', '\t'].contains(c)).collect()
    }

    /// A new line that begins where this one does.
    pub fn enter(&mut self) {
        let edit = |s: &Sel| {
            let range = s.range();
            let line = self.text.line_of(range.start);
            let mut indent = self.indent(line);
            indent.truncate(range.start - self.text.line_start(line));
            (range, Text::new(format!("{}{indent}", self.ends.mark())))
        };
        self.change(self.sels.iter().map(edit).collect(), Kind::Other, None);
    }

    /// The first and the last of the lines that something is selected in. A line of which only the beginning is reached
    /// doesn't count.
    pub fn lines_of(&self, sel: &Sel) -> (usize, usize) {
        let range = sel.range();
        let (first, last) = (self.text.line_of(range.start), self.text.line_of(range.end));
        let nothing = last > first && self.text.line_start(last) == range.end;
        (first, last - nothing as usize)
    }

    /// All lines that something is selected in, each once.
    pub fn selected_lines(&self) -> Vec<(usize, usize)> {
        let mut lines: Vec<(usize, usize)> = Vec::new();
        for (first, last) in self.sels.iter().map(|s| self.lines_of(s)) {
            match lines.last_mut() {
                Some(before) if first <= before.1 => before.1 = before.1.max(last),
                _ => lines.push((first, last)),
            }
        }
        lines
    }

    /// Changes the beginning of every selected line: `edit` gets its indent and says how much of it goes, and what comes.
    fn each_line(&mut self, edit: impl Fn(&str, &str) -> Option<(Range<usize>, String)>) {
        let mut edits = Vec::new();
        for (first, last) in self.selected_lines() {
            for line in first..=last {
                let range = self.text.line(line);
                let words =
                    self.text.string(range.start..self.text.round(range.end.min(range.start + 1000)).max(range.start));
                let blank = words.len() - words.trim_start_matches([' ', '\t']).len();
                if let Some((part, new)) = edit(&words[..blank], &words[blank..]) {
                    edits.push((range.start + part.start..range.start + part.end, Text::new(new)));
                }
            }
        }
        // what is selected stays selected, and grows or shrinks with it
        let moved = |at: usize, before: bool| {
            edits.iter().fold(at as isize, |to, (r, new)| {
                if r.end < at || r.end == at && !(before && r.is_empty()) {
                    to + new.len() as isize - r.len() as isize
                } else if r.start < at {
                    to - (at - r.start) as isize
                } else {
                    to
                }
            }) as usize
        };
        let sels = self.sels.iter().map(|s| {
            let (range, back) = (s.range(), s.head < s.anchor);
            let (from, to) = (moved(range.start, !s.is_empty()), moved(range.end, false));
            if back { Sel::new(to, from) } else { Sel::new(from, to) }
        });
        let sels = sels.collect();
        self.change(edits, Kind::Other, Some(sels));
    }

    /// Tab: indents what is selected over more than one line, otherwise goes on to the next stop.
    pub fn tab(&mut self, unit: &str) {
        if self.sels.iter().any(|s| self.lines_of(s).0 != self.lines_of(s).1) {
            return self.each_line(|_, rest| (!rest.is_empty()).then(|| (0..0, unit.to_string())));
        }
        if unit == "\t" {
            return self.write(unit, Kind::Typed);
        }
        let spaces = |s: &Sel| {
            let at = s.range().start;
            let start = self.text.line_start(self.text.line_of(at)).max(at.saturating_sub(4000));
            let cell =
                cells::cell_of(&self.text.string(self.text.round(start)..at), at - self.text.round(start), unit.len());
            (s.range(), Text::new(" ".repeat(unit.len() - cell % unit.len())))
        };
        self.change(self.sels.iter().map(spaces).collect(), Kind::Typed, None);
    }

    /// Shift and Tab.
    pub fn untab(&mut self, wide: usize) {
        self.each_line(|indent, _| {
            let gone = if indent.starts_with('\t') { 1 } else { indent.len().min(wide) };
            let gone = indent[..gone].find('\t').filter(|at| *at > 0).unwrap_or(gone);
            (gone > 0).then(|| (0..gone, String::new()))
        });
    }

    /// Makes the selected lines comments, or what they were before.
    pub fn comment(&mut self) -> bool {
        let Some(mark) = self.lang.line.first() else { return false };
        let all = self.selected_lines().iter().all(|(first, last)| {
            (*first..=*last).all(|line| {
                let words = self.text.string(self.text.line(line));
                words.trim().is_empty() || words.trim_start().starts_with(mark)
            })
        });
        self.each_line(|indent, rest| {
            let at = indent.len();
            match rest.strip_prefix(mark) {
                _ if rest.trim().is_empty() => None,
                Some(rest) if all => Some((at..at + mark.len() + rest.starts_with(' ') as usize, String::new())),
                _ => Some((at..at, format!("{mark} "))),
            }
        });
        true
    }

    /// Writes what is selected once more behind it, or the line once more below it.
    pub fn duplicate(&mut self) {
        let mark = self.ends.mark();
        if self.has_selection() {
            let edits = self.sels.iter().map(|s| (s.range().end..s.range().end, self.text.slice(s.range())));
            return self.change(edits.collect(), Kind::Other, None);
        }
        let (mut edits, mut sels, mut moved) = (Vec::new(), Vec::new(), 0);
        for (first, last) in self.selected_lines() {
            for line in first..=last {
                let range = self.text.line(line);
                let words = self.text.string(range.clone());
                let long = mark.len() + words.len();
                let here = self.sels.iter().filter(|s| self.text.line_of(s.head) == line);
                sels.extend(here.map(|s| Sel::at(s.head + moved + long)));
                moved += long;
                edits.push((range.end..range.end, Text::new(format!("{mark}{words}"))));
            }
        }
        self.change(edits, Kind::Other, Some(sels));
    }

    /// A block of whole lines, with what ends them. The last line of a text has no end.
    fn block(&self, first: usize, last: usize) -> Range<usize> {
        self.text.line_start(first)..self.text.line_start(last + 1)
    }

    pub fn delete_lines(&mut self) {
        let edits = self.selected_lines().into_iter().map(|(first, last)| {
            let mut range = self.block(first, last);
            // the last line goes with the end of the one before
            if last + 1 >= self.text.lines() && first > 0 {
                range.start = self.text.line(first - 1).end;
            }
            (range, Text::default())
        });
        self.change(edits.collect(), Kind::Other, None);
    }

    /// Moves the lines with the first caret's selection up or down by one.
    pub fn move_lines(&mut self, down: bool) -> bool {
        let sel = self.main();
        let (first, last) = self.lines_of(&sel);
        if if down { last + 1 >= self.text.lines() } else { first == 0 } {
            return false;
        }
        let (a, b) = if down { (first, last + 1) } else { (first - 1, last) };
        let cut = if down { last + 1 } else { first };
        let words = |from: usize, to: usize| self.text.string(self.text.line_start(from)..self.text.line(to).end);
        let between = self.text.string(self.text.line(cut - 1).end..self.text.line_start(cut));
        let (upper, lower) = (words(a, cut - 1), words(cut, b));
        let range = self.text.line_start(a)..self.text.line(b).end;
        let by = if down { lower.len() + between.len() } else { upper.len() + between.len() };
        let to = |at: usize| if down { at + by } else { at - by };
        let end = range.end;
        // with the end of the line selected, the last line has none to give
        let sels = vec![Sel::new(to(sel.anchor).min(end), to(sel.head).min(end))];
        self.change(vec![(range, Text::new(format!("{lower}{between}{upper}")))], Kind::Other, Some(sels));
        true
    }

    /// One line out of the selected ones, or out of this and the next.
    pub fn join(&mut self) {
        let mut edits = Vec::new();
        for (first, last) in self.selected_lines() {
            for line in first..last.max(first + 1).min(self.text.lines() - 1) {
                let next = self.text.line_start(line + 1);
                let blank = self.indent(line + 1).len();
                let here = self.text.line(line);
                let gap = if here.is_empty() || self.text.line(line + 1).len() == blank { "" } else { " " };
                edits.push((here.end..next + blank, Text::from(gap)));
            }
        }
        self.change(edits, Kind::Other, None);
    }

    /// The next place that says the same as what is selected gets a caret too. Without a selection, the word is taken.
    pub fn add_next(&mut self) -> bool {
        let last = self.main();
        if last.is_empty() {
            let word = self.word_at(last.head);
            let any = !word.is_empty();
            if any {
                *self.sels.last_mut().unwrap() = Sel::new(word.start, word.end);
                self.tidy();
            }
            return any;
        }
        let (what, text) = (self.text.bytes(last.range()), self.text.flat());
        let taken = |at: usize| self.sels.iter().any(|s| s.range().start < at + what.len() && at < s.range().end);
        let from = last.range().end;
        let first =
            |part: &[u8], start| memchr::memmem::find_iter(part, &what).map(|at| at + start).find(|at| !taken(*at));
        let found = first(&text[from..], from).or_else(|| first(&text[..from], 0));
        let Some(at) = found else { return false };
        let new = Sel::new(at, at + what.len());
        self.sels.push(new);
        self.tidy();
        true
    }
}

/// What the beginning of a text is indented with, if it is.
fn unit_of(text: &Text) -> Option<&'static str> {
    let part = text.bytes(0..text.len().min(64 * 1024));
    let (mut tabs, mut spaces, mut least) = (0, 0, usize::MAX);
    for line in part.split(|b| *b == b'\n') {
        let blank = line.iter().take_while(|b| **b == b' ').count();
        match line.get(blank) {
            Some(b'\t') if blank == 0 => tabs += 1,
            // the middle of a comment, such as " * this"
            Some(b) if blank > 1 && !b.is_ascii_whitespace() => {
                spaces += 1;
                least = least.min(blank);
            }
            _ => {}
        }
    }
    match (tabs, spaces) {
        (0, 0) => None,
        _ if tabs >= spaces => Some("\t"),
        _ => Some(if least < 4 { "  " } else { "    " }),
    }
}

/// So that undoing takes back a word, not a whole paragraph.
fn starts_a_word(last: &Edit, new: &Edit) -> bool {
    let blank = |t: &Text| t.byte(0).is_some_and(|b| b.is_ascii_whitespace());
    !new.new.is_empty() && blank(&last.new) && !blank(&new.new)
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Letter,
    Space,
    Sign,
    End,
}

fn class(c: char) -> Class {
    match c {
        '\n' | '\r' => Class::End,
        '_' => Class::Letter,
        c if c.is_alphanumeric() || cells::width(c, 0, 4) == 0 => Class::Letter,
        c if c.is_whitespace() => Class::Space,
        _ => Class::Sign,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(words: &str) -> Doc {
        let mut doc = Doc::new(1, "New 1".into());
        doc.replace_all(Text::from(words));
        doc.ends = Ends::Lf;
        doc
    }

    fn says(doc: &Doc) -> String {
        doc.text.string(0..doc.text.len())
    }

    #[test]
    fn typing_and_undoing() {
        let mut d = doc("");
        for c in ["h", "i", " ", "y", "o", "u"] {
            d.write(c, Kind::Typed);
        }
        assert!(d.changed());
        assert!(d.undo());
        assert_eq!(says(&d), "hi ");
        d.undo();
        assert_eq!((says(&d).as_str(), d.changed(), d.undo()), ("", false, false));
        d.redo();
        d.redo();
        assert_eq!((says(&d).as_str(), d.main()), ("hi you", Sel::at(6)));
        d.saved_as(d.state());
        d.erase(Doc::previous);
        assert!(d.changed());
        d.undo();
        assert!(!d.changed());
    }

    #[test]
    fn many_carets() {
        let mut d = doc("aa bb aa\naa");
        d.select(vec![Sel::new(0, 2)]);
        assert!(d.add_next() && d.add_next() && !d.add_next());
        d.write("longer", Kind::Typed);
        assert_eq!(says(&d), "longer bb longer\nlonger");
        assert_eq!(d.sels, [Sel::at(6), Sel::at(16), Sel::at(23)]);
        d.write("", Kind::Typed);
        d.erase(Doc::previous);
        assert_eq!(says(&d), "longe bb longe\nlonge");
        d.paste("1\n2\n3");
        assert_eq!(says(&d), "longe1 bb longe2\nlonge3");
        while d.undo() {}
        assert_eq!(says(&d), "aa bb aa\naa");
        d.select(vec![Sel::new(3, 8), Sel::new(5, 0), Sel::at(4)]);
        assert_eq!(d.sels, [Sel::new(8, 0)]);
    }

    #[test]
    fn units() {
        for (text, unit) in
            [("a\nb", None), ("a\n\tb", Some("\t")), ("a\n  b\n    c", Some("  ")), ("    a", Some("    "))]
        {
            assert_eq!(unit_of(&Text::from(text)), unit, "{text:?}");
        }
    }

    #[test]
    fn whole_lines() {
        let mut d = doc("  one\ntwo\nthree");
        d.select(vec![Sel::at(7)]);
        d.duplicate();
        assert_eq!((says(&d).as_str(), d.main()), ("  one\ntwo\ntwo\nthree", Sel::at(11)));
        d.delete_lines();
        assert_eq!(says(&d), "  one\ntwo\nthree");
        d.select(vec![Sel::at(12)]);
        assert!(d.move_lines(false) && d.move_lines(false) && !d.move_lines(false));
        assert_eq!((says(&d).as_str(), d.main()), ("three\n  one\ntwo", Sel::at(2)));
        assert!(d.move_lines(true));
        assert_eq!(says(&d), "  one\nthree\ntwo");
        d.select(vec![Sel::new(0, 15)]);
        d.join();
        assert_eq!(says(&d), "  one three two");
        d.select(vec![Sel::at(0)]);
        d.delete_lines();
        assert_eq!(says(&d), "");
        let mut d = doc("a\nb");
        d.select(vec![Sel::at(3)]);
        d.delete_lines();
        assert_eq!((says(&d).as_str(), d.main()), ("a", Sel::at(1)));
    }

    #[test]
    fn indenting() {
        let mut d = doc("if x\n  y\n\nz");
        d.select(vec![Sel::new(0, 8)]);
        d.tab("    ");
        assert_eq!((says(&d).as_str(), d.main()), ("    if x\n      y\n\nz", Sel::new(0, 16)));
        d.untab(4);
        assert_eq!((says(&d).as_str(), d.main()), ("if x\n  y\n\nz", Sel::new(0, 8)));
        d.untab(4);
        assert_eq!(says(&d), "if x\ny\n\nz");
        d.undo();
        d.select(vec![Sel::at(8)]);
        d.enter();
        assert_eq!(says(&d), "if x\n  y\n  \n\nz");
        d.tab("    ");
        assert_eq!(says(&d), "if x\n  y\n    \n\nz");
        let mut d = doc("  a\n\nb");
        d.lang = lang::of_name("x.rs");
        d.select(vec![Sel::new(0, 6)]);
        assert!(d.comment());
        assert_eq!(says(&d), "  // a\n\n// b");
        d.comment();
        assert_eq!(says(&d), "  a\n\nb");
    }

    #[test]
    fn words() {
        let d = doc("one, two_3  (x)\r\nä́b");
        let mut stops = vec![0];
        while *stops.last().unwrap() < d.text.len() {
            stops.push(d.word(*stops.last().unwrap(), true));
        }
        assert_eq!(stops, [0, 3, 5, 12, 13, 14, 15, 17, d.text.len()]);
        assert_eq!([8, 12, 17, 3].map(|at| d.word(at, false)), [5, 5, 15, 0]);
        assert_eq!((d.word_at(7), d.word_at(10), d.word_at(15)), (5..10, 5..10, 14..15));
        assert_eq!((d.next(15), d.previous(17), d.next(17)), (17, 15, d.text.len() - 1));
    }
}
