//! A line of text that can be edited, and how sizes and dates are written.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Graphics::DirectWrite::{DWRITE_HIT_TEST_METRICS, IDWriteTextLayout};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime, TzSpecificLocalTimeToSystemTime,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

use crate::canvas::{Canvas, Rect, rect};
use crate::shell;
use crate::window::{Item, Key};

/// The text, its caret and its selection. Positions count characters.
#[derive(Clone, Default, Debug)]
pub struct Field {
    text: Vec<char>,
    caret: usize,
    /// The selection's other end.
    anchor: usize,
    /// A password: only dots are shown.
    pub secret: bool,
    /// What the mouse went down on, while it selects.
    held: Option<(usize, usize)>,
    /// When a word was taken with two clicks. A third one takes everything.
    doubled: Option<Instant>,
    /// How far the text is moved left, because it is longer than its field.
    moved: Cell<f32>,
    /// How it was drawn last: the mouse asks where the letters are.
    seen: RefCell<Option<Seen>>,
}

#[derive(Clone, Debug)]
struct Seen {
    text: String,
    /// In pixels.
    size: f32,
    /// Where the text begins in the window.
    left: f32,
    layout: IDWriteTextLayout,
}

#[derive(Debug, PartialEq)]
pub enum Edited {
    Text,
    Caret,
    /// Not a key for the field.
    No,
}

impl Field {
    /// A field with everything selected.
    pub fn new(text: &str) -> Self {
        let text: Vec<char> = text.chars().collect();
        Field { caret: text.len(), text, ..Default::default() }
    }

    pub fn text(&self) -> String {
        self.text.iter().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn select(&mut self, from: usize, to: usize) {
        (self.anchor, self.caret) = (from.min(self.text.len()), to.min(self.text.len()));
    }

    pub fn select_all(&mut self) {
        self.select(0, usize::MAX);
    }

    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    /// The first letters, as they are shown.
    fn shown(&self, to: usize) -> String {
        if self.secret { "•".repeat(to) } else { self.text[..to].iter().collect() }
    }

    fn selected(&self) -> String {
        if self.secret {
            return String::new();
        }
        let (from, to) = self.selection();
        self.text[from..to].iter().collect()
    }

    pub fn insert(&mut self, text: &str) {
        let (from, to) = self.selection();
        let new: Vec<char> = text.chars().filter(|c| !c.is_control()).collect();
        let caret = from + new.len();
        self.text.splice(from..to, new);
        self.select(caret, caret);
    }

    /// A typed character. False if it is not text.
    pub fn typed(&mut self, c: char) -> bool {
        if c.is_control() {
            return false;
        }
        self.insert(c.encode_utf8(&mut [0; 4]));
        true
    }

    /// The start of the word before the caret, or the end of the one after it.
    fn word(&self, forward: bool) -> usize {
        let mut at = self.caret;
        let step = |at: usize| if forward { self.text.get(at) } else { at.checked_sub(1).map(|i| &self.text[i]) };
        let mut in_word = false;
        while let Some(c) = step(at) {
            if c.is_alphanumeric() {
                in_word = true;
            } else if in_word {
                break;
            }
            at = if forward { at + 1 } else { at - 1 };
        }
        at
    }

    /// Nothing comes after the caret, and nothing is marked.
    pub fn at_end(&self) -> bool {
        self.caret == self.text.len() && self.anchor == self.caret
    }

    pub fn key(&mut self, key: &Key) -> Edited {
        let target = match key.code {
            VK_LEFT if key.ctrl => self.word(false),
            VK_RIGHT if key.ctrl => self.word(true),
            // an arrow without Shift leaves a selection at its edge
            VK_LEFT if !key.shift && self.caret != self.anchor => self.selection().0,
            VK_RIGHT if !key.shift && self.caret != self.anchor => self.selection().1,
            VK_LEFT => self.caret.saturating_sub(1),
            VK_RIGHT => (self.caret + 1).min(self.text.len()),
            VK_HOME => 0,
            VK_END => self.text.len(),
            VK_BACK | VK_DELETE => {
                if self.caret == self.anchor {
                    self.anchor = match (key.code == VK_DELETE, key.ctrl) {
                        (forward, true) => self.word(forward),
                        (true, _) => (self.caret + 1).min(self.text.len()),
                        (false, _) => self.caret.saturating_sub(1),
                    };
                }
                if self.caret == self.anchor {
                    return Edited::Caret; // nothing there
                }
                self.insert("");
                return Edited::Text;
            }
            VK_A if key.ctrl => {
                self.select_all();
                return Edited::Caret;
            }
            VK_C | VK_X if key.ctrl => {
                if self.caret != self.anchor {
                    shell::copy_text(&self.selected());
                    if key.code == VK_X {
                        self.insert("");
                        return Edited::Text;
                    }
                }
                return Edited::Caret;
            }
            VK_V if key.ctrl => {
                if let Some(text) = shell::clipboard_text() {
                    // the first line with something in it
                    if let Some(line) = text.lines().find(|l| !l.trim().is_empty()) {
                        self.insert(line);
                        return Edited::Text;
                    }
                }
                return Edited::Caret;
            }
            _ => return Edited::No,
        };
        self.caret = target;
        if !key.shift {
            self.anchor = target;
        }
        Edited::Caret
    }

    /// The text as it is drawn, laid out anew only if it changed.
    fn lay_out(&self, c: &Canvas, size: f32) -> Result<IDWriteTextLayout> {
        let (shown, size_now) = (self.shown(self.text.len()), size * c.dpi);
        if let Some(seen) = self.seen.borrow().as_ref().filter(|s| s.text == shown && s.size == size_now) {
            return Ok(seen.layout.clone());
        }
        let layout = c.layout(&shown, size, false, 100_000.0)?;
        *self.seen.borrow_mut() = Some(Seen { text: shown, size: size_now, left: 0.0, layout: layout.clone() });
        Ok(layout)
    }

    /// Where the caret stands before this character, from the start of the text.
    fn place(&self, layout: &IDWriteTextLayout, at: usize) -> Result<f32> {
        let (mut x, mut y, mut letter) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
        let at = self.shown(at).encode_utf16().count() as u32;
        unsafe { layout.HitTestTextPosition(at, false, &mut x, &mut y, &mut letter)? };
        Ok(x)
    }

    pub fn draw(&self, c: &Canvas, area: Rect, size: f32, focused: bool, hint: &str) -> Result<()> {
        let t = c.theme;
        let height = c.measure_height("X", size, 1000.0)?;
        let y = ((area.top + area.bottom - height) / 2.0).round();
        let layout = self.lay_out(c, size)?;
        let caret = self.place(&layout, self.caret)?;
        let room = area.right - area.left - 2.0 * c.dpi;
        let whole = self.place(&layout, self.text.len())?;
        self.moved.set(if focused { follow(self.moved.get(), caret, whole, room) } else { 0.0 });
        let x = (area.left - self.moved.get()).round();
        if let Some(seen) = self.seen.borrow_mut().as_mut() {
            seen.left = x;
        }
        c.writable(area);
        c.clipped(area, || {
            if self.text.is_empty() {
                // beside the caret, not under it
                let beside = if focused { 3.0 * c.dpi } else { 0.0 };
                c.text(hint, x + beside, y, 10_000.0, size, false, t.dim)?;
            }
            let (from, to) = self.selection();
            if focused && from != to {
                let (from, to) = (self.place(&layout, from)?, self.place(&layout, to)?);
                c.fill(rect(x + from, y, x + to, y + height), t.accent, 0.4);
            }
            c.draw_layout(&layout, x, y, t.text);
            if focused && c.caret((&self.text, self.caret, self.anchor)) {
                let at = (x + caret).round();
                c.fill(rect(at, y, at + c.dpi.round().max(1.0), y + height), t.text, 1.0);
            }
            Ok(())
        })
    }

    /// The character under the mouse, and the gap between two that is nearest to it.
    fn under(&self, x: f32) -> Option<(usize, usize)> {
        let seen = self.seen.borrow();
        let seen = seen.as_ref()?;
        let (mut after, mut on, mut letter) = Default::default();
        unsafe { seen.layout.HitTestPoint(x - seen.left, 1.0, &mut after, &mut on, &mut letter) }.ok()?;
        // Windows counts in units of UTF-16
        let character = |unit: u32| {
            let mut units = 0;
            let mut before = |c: &char| {
                units += if self.secret { 1 } else { c.len_utf16() as u32 };
                units <= unit
            };
            self.text.iter().copied().take_while(|c| before(c)).count()
        };
        let next = letter.textPosition + if after.as_bool() { letter.length } else { 0 };
        Some((character(letter.textPosition), character(next)))
    }

    /// The word around a character, or the gap between two words.
    fn word_at(&self, at: usize) -> (usize, usize) {
        if self.secret {
            return (0, self.text.len());
        }
        let at = at.min(self.text.len().saturating_sub(1));
        let Some(kind) = self.text.get(at).map(|c| c.is_alphanumeric()) else { return (0, 0) };
        let same = |c: &&char| c.is_alphanumeric() == kind;
        let before = self.text[..at].iter().rev().take_while(same).count();
        (at - before, at + self.text[at..].iter().take_while(same).count())
    }

    /// The mouse button went down at `x`: the caret goes there. `extend` keeps the selection's other end. The second
    /// click takes the word, the third everything. Until `let_go`, `drag` selects.
    pub fn press(&mut self, x: f32, double: bool, extend: bool) {
        let Some((on, near)) = self.under(x) else { return };
        let third = !double
            && self.doubled.take().is_some_and(|d| d.elapsed().as_millis() < unsafe { GetDoubleClickTime() } as u128);
        self.doubled = double.then(Instant::now);
        let (from, to) = match (double, third) {
            (true, _) => self.word_at(on),
            (_, true) => (0, self.text.len()),
            _ if extend => (self.anchor, self.anchor),
            _ => (near, near),
        };
        self.held = Some((from, to));
        if extend && !double && !third { self.stretch(near) } else { self.select(from, to) }
    }

    /// Selects from what was pressed to here.
    fn stretch(&mut self, at: usize) {
        let Some((from, to)) = self.held else { return };
        if at < from {
            self.select(to, at);
        } else {
            self.select(from, at.max(to));
        }
    }

    /// The mouse moved. True if it is selecting.
    pub fn drag(&mut self, x: f32) -> bool {
        if self.held.is_some()
            && let Some((_, near)) = self.under(x)
        {
            self.stretch(near);
        }
        self.held.is_some()
    }

    /// The button is up, or something took the mouse away. True if it was selecting.
    pub fn let_go(&mut self) -> bool {
        self.held.take().is_some()
    }

    /// The right-click menu of a text. What is chosen goes to `edit`.
    pub fn menu<T>(&self, choice: impl Fn(VIRTUAL_KEY) -> T) -> Vec<Item<T>> {
        let some = self.caret != self.anchor;
        vec![
            Item::new("Cut\tCtrl+X", choice(VK_X)).symbol("\u{E8C6}").when(some && !self.secret),
            Item::new("Copy\tCtrl+C", choice(VK_C)).symbol("\u{E8C8}").when(some && !self.secret),
            Item::new("Paste\tCtrl+V", choice(VK_V)).symbol("\u{E77F}").when(shell::has_clipboard_text()),
            Item::line(),
            Item::new("Select all\tCtrl+A", choice(VK_A)).symbol("\u{E8B3}").when(!self.is_empty()),
        ]
    }

    /// Ctrl and this key.
    pub fn edit(&mut self, code: VIRTUAL_KEY) -> Edited {
        self.key(&Key { code, ctrl: true, shift: false, alt: false })
    }
}

/// How far a text is moved left in its field: only as much as needed for the caret to be seen, so that nothing moves
/// under the mouse while one selects.
fn follow(moved: f32, caret: f32, whole: f32, room: f32) -> f32 {
    moved.min(caret).max(caret - room).min((whole - room).max(0.0)).max(0.0)
}

/// "1.4 MB". Counts in 1024s, as Explorer does.
pub fn size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let (mut value, mut unit) = (bytes as f64, 0);
    while value >= 999.5 && unit < 5 {
        value /= 1024.0;
        unit += 1;
    }
    let digits = if value < 9.95 { 1 } else { 0 };
    format!("{value:.digits$} {}", ["B", "KB", "MB", "GB", "TB", "PB"][unit])
}

/// "1 file", "1 204 files"
pub fn plural(number: u64, one: &str) -> String {
    format!("{} {one}{}", count(number), if number == 1 { "" } else { "s" })
}

/// How long something took or will take: "3 min 20 s".
pub fn spell(time: Duration) -> String {
    match time.as_secs() {
        0 => "less than a second".into(),
        s @ 1..60 => format!("{s} s"),
        s @ 60..3600 => format!("{} min {} s", s / 60, s % 60),
        s => format!("{} h {} min", s / 3600, s / 60 % 60),
    }
}

/// 1234567 as "1 234 567".
pub fn count(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{a0}');
        }
        out.push(c);
    }
    out
}

fn local(ticks: u64) -> Option<SYSTEMTIME> {
    let time = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        FileTimeToSystemTime(&time, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut here).ok()?;
    }
    Some(here)
}

const EPOCH: u64 = 116_444_736_000_000_000;

/// Year, month, day, hour, minute and second on the clock here.
pub fn to_local(time: SystemTime) -> Option<[u16; 6]> {
    let since = time.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    let t = local(since.as_nanos() as u64 / 100 + EPOCH)?;
    Some([t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond])
}

pub fn from_local([year, month, day, hour, minute, second]: [u16; 6]) -> Option<SystemTime> {
    let here = SYSTEMTIME {
        wYear: year,
        wMonth: month,
        wDay: day,
        wHour: hour,
        wMinute: minute,
        wSecond: second,
        ..Default::default()
    };
    let (mut utc, mut time) = (SYSTEMTIME::default(), FILETIME::default());
    unsafe {
        TzSpecificLocalTimeToSystemTime(None, &here, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut time).ok()?;
    }
    let ticks = (time.dwHighDateTime as u64) << 32 | time.dwLowDateTime as u64;
    Some(SystemTime::UNIX_EPOCH + Duration::from_nanos(ticks.checked_sub(EPOCH)? * 100))
}

/// A file's time (100 ns since 1601) as "Today 14:05" or "2026-12-26 14:05".
pub fn date(ticks: u64) -> String {
    if ticks == 0 {
        return String::new();
    }
    let Some(t) = local(ticks) else { return String::new() };
    let now = unsafe { GetLocalTime() };
    if (t.wYear, t.wMonth, t.wDay) == (now.wYear, now.wMonth, now.wDay) {
        format!("Today {:02}:{:02}", t.wHour, t.wMinute)
    } else {
        format!("{}-{:02}-{:02} {:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: VIRTUAL_KEY, ctrl: bool, shift: bool) -> Key {
        Key { code, ctrl, shift, alt: false }
    }

    #[test]
    fn editing() {
        let mut f = Field::new("holiday photo.jpg");
        f.select(8, 13);
        f.typed('ü');
        assert_eq!(f.text(), "holiday ü.jpg");
        assert_eq!(f.key(&key(VK_BACK, false, false)), Edited::Text);
        assert_eq!(f.key(&key(VK_BACK, true, false)), Edited::Text);
        assert_eq!(f.text(), ".jpg");
        assert_eq!(f.key(&key(VK_BACK, false, false)), Edited::Caret);
        f.key(&key(VK_END, false, true));
        f.typed('x');
        assert_eq!(f.text(), "x");
        assert!(!f.typed('\r'));
        assert_eq!(f.key(&key(VK_F2, false, false)), Edited::No);
    }

    #[test]
    fn words_and_dragging() {
        let mut f = Field::new("holiday photo.jpg");
        assert_eq!((f.word_at(0), f.word_at(9), f.word_at(7), f.word_at(99)), ((0, 7), (8, 13), (7, 8), (14, 17)));
        assert_eq!(Field::default().word_at(0), (0, 0));
        // from a word to both sides: it stays selected
        f.held = Some((8, 13));
        for (to, selected) in [(10, "photo"), (17, "photo.jpg"), (3, "iday photo")] {
            f.stretch(to);
            assert_eq!(f.selected(), selected);
        }
        assert!(f.let_go() && !f.let_go() && !f.drag(1.0));
        f.secret = true;
        assert_eq!(f.word_at(9), (0, 17));
    }

    #[test]
    fn long_texts() {
        // everything fits, the end is written, and the caret goes back without moving the text
        assert_eq!(follow(0.0, 50.0, 50.0, 100.0), 0.0);
        assert_eq!(follow(0.0, 300.0, 300.0, 100.0), 200.0);
        assert_eq!(follow(200.0, 250.0, 300.0, 100.0), 200.0);
        assert_eq!(follow(200.0, 20.0, 300.0, 100.0), 20.0);
        // much was deleted
        assert_eq!(follow(200.0, 80.0, 80.0, 100.0), 0.0);
    }

    #[test]
    fn sizes() {
        let cases = [(0, "0 B"), (1023, "1023 B"), (1024, "1.0 KB"), (1536, "1.5 KB"), (10 << 20, "10 MB")];
        for (bytes, text) in cases {
            assert_eq!(size(bytes), text);
        }
        assert_eq!(size(1023 * 1024), "1.0 MB");
        assert_eq!(size(u64::MAX), "16384 PB");
        assert_eq!(count(1234567), "1\u{a0}234\u{a0}567");
        assert_eq!(count(12), "12");
    }
}
