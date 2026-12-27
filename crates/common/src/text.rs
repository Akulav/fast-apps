//! A line of text that can be edited, and how sizes and dates are written.

use std::time::{Duration, SystemTime};

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime, TzSpecificLocalTimeToSystemTime,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

use crate::canvas::{Canvas, Rect, rect};
use crate::shell;
use crate::window::Key;

/// The text, its caret and its selection. Positions count characters.
#[derive(Clone, Default, Debug)]
pub struct Field {
    text: Vec<char>,
    caret: usize,
    /// The selection's other end.
    anchor: usize,
    /// A password: only dots are shown.
    pub secret: bool,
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
        Field { caret: text.len(), anchor: 0, text, secret: false }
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
                    self.insert(text.lines().next().unwrap_or_default());
                    return Edited::Text;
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

    /// How far the text is moved left so that the caret can be seen.
    fn shift(&self, c: &Canvas, size: f32, width: f32) -> Result<f32> {
        Ok((c.measure(&self.shown(self.caret), size, false)? - width + 2.0 * c.dpi).max(0.0))
    }

    pub fn draw(&self, c: &Canvas, area: Rect, size: f32, focused: bool, hint: &str) -> Result<()> {
        let t = c.theme;
        let height = c.measure_height("X", size, 1000.0)?;
        let y = ((area.top + area.bottom - height) / 2.0).round();
        let shift = if focused { self.shift(c, size, area.right - area.left)? } else { 0.0 };
        let x = (area.left - shift).round();
        c.clipped(area, || {
            if self.text.is_empty() {
                // beside the caret, not under it
                let beside = if focused { 3.0 * c.dpi } else { 0.0 };
                c.text(hint, x + beside, y, 10_000.0, size, false, t.dim)?;
            }
            let width = |to: usize| c.measure(&self.shown(to), size, false);
            let (from, to) = self.selection();
            if focused && from != to {
                c.fill(rect(x + width(from)?, y, x + width(to)?, y + height), t.accent, 0.4);
            }
            c.text(&self.shown(self.text.len()), x, y, 100_000.0, size, false, t.text)?;
            if focused {
                let at = (x + width(self.caret)?).round();
                c.fill(rect(at, y, at + c.dpi.round().max(1.0), y + height), t.text, 1.0);
            }
            Ok(())
        })
    }

    /// Puts the caret where the mouse is; `extend` keeps the selection's other end.
    pub fn click(&mut self, c: &Canvas, area: Rect, size: f32, x: f32, extend: bool) -> Result<()> {
        let x = x - area.left + self.shift(c, size, area.right - area.left)?;
        let (mut at, mut left) = (0, 0.0);
        while at < self.text.len() {
            let right = c.measure(&self.shown(at + 1), size, false)?;
            if x < (left + right) / 2.0 {
                break;
            }
            (at, left) = (at + 1, right);
        }
        self.caret = at;
        if !extend {
            self.anchor = at;
        }
        Ok(())
    }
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
