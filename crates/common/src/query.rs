//! What can be typed into a search box. The words of a query must all be in a file's name, in any order; capital
//! letters don't matter. `docs/SEARCH.md` lists everything else.

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};

pub const DAY: u64 = 24 * 3600 * 10_000_000;

/// What is known about a file while searching. `name` and the result of `path` are folded.
pub struct Candidate<'a> {
    pub name: &'a str,
    pub folder: bool,
    pub size: u64,
    /// 100 ns since 1601, as everywhere in Windows.
    pub modified: u64,
}

#[derive(Debug, PartialEq)]
struct Word {
    text: String,
    /// Has * or ? in it: must fit the whole name.
    wild: bool,
    /// Has a \ in it: is looked for in the whole path.
    path: bool,
    not: bool,
}

#[derive(Debug, PartialEq)]
pub struct Query {
    words: Vec<Word>,
    extensions: Vec<String>,
    folders: Option<bool>,
    size: (u64, u64),
    modified: (u64, u64),
}

/// Small letters, never changing how many bytes a text has: positions in a folded text fit the original.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    fold_into(text, &mut out);
    out
}

pub fn fold_into(text: &str, out: &mut String) {
    if text.is_ascii() {
        let start = out.len();
        out.push_str(text);
        out[start..].make_ascii_lowercase();
        return;
    }
    for c in text.chars() {
        let mut lower = c.to_lowercase();
        match (lower.next(), lower.next()) {
            (Some(l), None) if l.len_utf8() == c.len_utf8() => out.push(l),
            _ => out.push(c),
        }
    }
}

/// Splits at spaces, except between quotation marks.
fn split(text: &str) -> Vec<String> {
    let (mut parts, mut part, mut quoted) = (Vec::new(), String::new(), false);
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !part.is_empty() {
                    parts.push(std::mem::take(&mut part));
                }
            }
            c => part.push(c),
        }
    }
    if !part.is_empty() {
        parts.push(part);
    }
    parts
}

impl Query {
    pub fn parse(text: &str) -> Query {
        let mut q = Query {
            words: Vec::new(),
            extensions: Vec::new(),
            folders: None,
            size: (0, u64::MAX),
            modified: (0, u64::MAX),
        };
        for part in split(text) {
            let part = fold(&part);
            if let Some((name, value)) = part.split_once(':')
                && q.filter(name, value)
            {
                continue;
            }
            let (not, text) = match part.strip_prefix('!') {
                Some(rest) if !rest.is_empty() => (true, rest.to_string()),
                _ => (false, part),
            };
            let text = text.replace('/', "\\");
            let wild = text.contains(['*', '?']);
            // "*.jpg" is by far the most common pattern, and an extension is quicker to look for
            if let Some(extension) = text.strip_prefix("*.")
                && !not
                && !extension.is_empty()
                && !extension.contains(['*', '?', '\\', '.'])
            {
                q.extensions.push(extension.into());
                continue;
            }
            q.words.push(Word { path: text.contains('\\'), text, wild, not });
        }
        q
    }

    /// `name:value`. False if it is none, but a name with a colon.
    fn filter(&mut self, name: &str, value: &str) -> bool {
        match (name, value) {
            ("folder" | "folders", "") => self.folders = Some(true),
            ("file" | "files", "") => self.folders = Some(false),
            ("ext", v) if !v.is_empty() => {
                self.extensions
                    .extend(v.split([',', ';']).filter(|e| !e.is_empty()).map(|e| e.trim_start_matches('.').into()));
                self.folders = Some(false);
            }
            ("size", v) => {
                let Some(range) = range(v, bytes) else { return false };
                self.size = range;
                self.folders = Some(false);
            }
            ("date" | "modified", v) => {
                let Some(range) = day_range(v) else { return false };
                self.modified = range;
            }
            _ => return false,
        }
        true
    }

    /// Nothing was asked.
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
            && self.extensions.is_empty()
            && self.folders.is_none()
            && self.size == (0, u64::MAX)
            && self.modified == (0, u64::MAX)
    }

    /// The longest piece of text every match has in its name: the quickest thing to look for first.
    pub fn needle(&self) -> Option<String> {
        let words = self.words.iter().filter(|w| !w.not && !w.path);
        let pieces = words.flat_map(|w| w.text.split(['*', '?'])).map(String::from);
        let extension = (self.extensions.len() == 1).then(|| format!(".{}", self.extensions[0]));
        pieces.chain(extension).filter(|p| !p.is_empty()).max_by_key(|p| p.len())
    }

    /// `path` is only asked for if the query needs it.
    pub fn matches(&self, c: &Candidate, path: impl FnOnce() -> Option<String>) -> bool {
        if self.folders.is_some_and(|f| f != c.folder)
            || !(self.size.0..=self.size.1).contains(&c.size)
            || !(self.modified.0..=self.modified.1).contains(&c.modified)
        {
            return false;
        }
        if !self.extensions.is_empty() {
            let Some((_, extension)) = c.name.rsplit_once('.') else { return false };
            if !self.extensions.iter().any(|e| e == extension) {
                return false;
            }
        }
        let found = |w: &Word, text: &str| if w.wild { fits(&w.text, text) } else { text.contains(&*w.text) };
        if !self.words.iter().filter(|w| !w.path).all(|w| found(w, c.name) != w.not) {
            return false;
        }
        if self.words.iter().any(|w| w.path) {
            let Some(path) = path() else { return false };
            return self.words.iter().filter(|w| w.path).all(|w| found(w, &path) != w.not);
        }
        true
    }

    /// How good a match a name is; smaller is better. The whole name, its beginning, the beginning of a word, the rest;
    /// then shorter names first.
    pub fn rank(&self, name: &str) -> u32 {
        let Some(word) = self.words.iter().find(|w| !w.not && !w.path && !w.wild) else {
            return name.len() as u32;
        };
        let stem = name.rsplit_once('.').map_or(name, |n| n.0);
        let kind = match name.find(&*word.text) {
            _ if name == word.text || stem == word.text => 0,
            Some(0) => 1,
            Some(_) => {
                let mut starts = name.match_indices(&*word.text);
                let at_word = |i: usize| name[..i].chars().next_back().is_some_and(|c| !c.is_alphanumeric());
                if starts.any(|(i, _)| at_word(i)) { 2 } else { 3 }
            }
            None => 4,
        };
        kind * 1000 + name.len().min(999) as u32
    }
}

/// `*` is any text, `?` one character.
fn fits(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < t.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            (i, j) = (i + 1, j + 1);
        } else if let Some((si, sj)) = star {
            // the star takes one character more
            star = Some((si, sj + 1));
            (i, j) = (si + 1, sj + 1);
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

/// ">10mb", "<1gb", "1mb..2mb" or "5kb" (at least that much).
fn range(text: &str, read: impl Fn(&str) -> Option<u64>) -> Option<(u64, u64)> {
    if let Some((from, to)) = text.split_once("..") {
        return Some((read(from)?, read(to)?));
    }
    if let Some(v) = text.strip_prefix('<') {
        return Some((0, read(v.trim_start_matches('='))?));
    }
    Some((read(text.trim_start_matches(['>', '=']))?, u64::MAX))
}

fn bytes(text: &str) -> Option<u64> {
    let digits = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let number: f64 = text[..digits].parse().ok()?;
    let unit = match &text[digits..] {
        "" | "b" => 0,
        "k" | "kb" => 10,
        "m" | "mb" => 20,
        "g" | "gb" => 30,
        "t" | "tb" => 40,
        _ => return None,
    };
    Some((number * (1u64 << unit) as f64) as u64)
}

/// "today", "yesterday", "week", "month", "year" (the last 7, 31, 365 days), "2026-12-24", or a range of days.
fn day_range(text: &str) -> Option<(u64, u64)> {
    let now = unsafe { GetLocalTime() };
    let ago = |n: i64| midnight(now.wYear, now.wMonth, now.wDay, -n);
    let days = |n| Some((ago(n)?, u64::MAX));
    match text {
        "today" => return days(0),
        "yesterday" => return Some((ago(1)?, ago(0)? - 1)),
        "week" => return days(7),
        "month" => return days(31),
        "year" => return days(365),
        _ => {}
    }
    // the first moment of a day, month or year, and of the one after it
    let span = |t: &str| {
        let mut parts = t.split('-').map(|p| p.parse::<u16>().ok());
        let (year, month, day) = (parts.next()??, parts.next(), parts.next());
        if parts.next().is_some() {
            return None;
        }
        let (first_month, first_day) = (month.unwrap_or(Some(1))?, day.unwrap_or(Some(1))?);
        let start = midnight(year, first_month, first_day, 0)?;
        let end = match (month, day) {
            (Some(_), Some(_)) => midnight(year, first_month, first_day, 1)?,
            (Some(Some(m)), None) if m < 12 => midnight(year, m + 1, 1, 0)?,
            _ => midnight(year + 1, 1, 1, 0)?,
        };
        Some((start, end))
    };
    if let Some((from, to)) = text.split_once("..") {
        return Some((span(from)?.0, span(to)?.1 - 1));
    }
    if let Some(t) = text.strip_prefix('<') {
        return Some((0, span(t)?.0.checked_sub(1)?));
    }
    if let Some(t) = text.strip_prefix('>') {
        return Some((span(t)?.0, u64::MAX));
    }
    span(text).map(|(start, end)| (start, end - 1))
}

/// The start of a day here, some days later, as a file's time. The days are counted on the calendar: one on which the
/// clocks change has 23 or 25 hours.
fn midnight(year: u16, month: u16, day: u16, later: i64) -> Option<u64> {
    let ticks = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    let mut here = SYSTEMTIME { wYear: year, wMonth: month, wDay: day, ..Default::default() };
    let (mut utc, mut time) = (SYSTEMTIME::default(), FILETIME::default());
    unsafe {
        SystemTimeToFileTime(&here, &mut time).ok()?;
        let day = ticks(time).checked_add_signed(later * DAY as i64)?;
        time = FILETIME { dwLowDateTime: day as u32, dwHighDateTime: (day >> 32) as u32 };
        FileTimeToSystemTime(&time, &mut here).ok()?;
        TzSpecificLocalTimeToSystemTime(None, &here, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut time).ok()?;
    }
    Some(ticks(time))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(query: &str, path: &str, size: u64) -> bool {
        let path = fold(path);
        let name = path.rsplit('\\').next().unwrap();
        let c = Candidate { name, folder: false, size, modified: 0 };
        Query::parse(query).matches(&c, || Some(path.clone()))
    }

    #[test]
    fn words() {
        let path = "C:\\Users\\Me\\Photos\\Holiday in ROME 2024.JPG";
        for yes in [
            "rome",
            "2024 holi",
            "\"in rome\"",
            "*.jpg",
            "holiday*",
            "*rome?2024*",
            "ext:png,jpg",
            "photos\\ rome",
            "photos/holiday",
            "rome !paris",
            "file: rome",
            "size:>1kb",
            "size:1kb..3kb",
            "",
        ] {
            assert!(found(yes, path, 2048), "{yes}");
        }
        for no in ["paris", "\"rome in\"", "*.png", "rome*", "!rome", "folder: rome", "size:<1kb", "me\\rome", "ext:jp"]
        {
            assert!(!found(no, path, 2048), "{no}");
        }
    }

    #[test]
    fn colons_that_are_no_filter() {
        assert!(found("c:\\users", "C:\\Users\\x", 0));
        assert!(!found("size:big", "C:\\Users\\x", 0));
    }

    #[test]
    fn folding_keeps_positions() {
        for text in ["ÄÖÜ", "İstanbul", "K", "ẞ", "Привет", "日本", "ǅ"] {
            assert_eq!(fold(text).len(), text.len(), "{text}");
        }
        assert_eq!(fold("ÄbC Привет"), "äbc привет");
    }

    #[test]
    fn needles() {
        let needle = |q| Query::parse(q).needle();
        assert_eq!(needle("ab holiday"), Some("holiday".into()));
        assert_eq!(needle("*.jpg"), Some(".jpg".into()));
        assert_eq!(needle("ext:jpg,png"), None);
        assert_eq!(needle("!holiday c:\\x"), None);
        assert_eq!(needle("*ab?cde*"), Some("cde".into()));
    }

    #[test]
    fn better_matches_first() {
        let q = Query::parse("rome");
        let names = ["rome.jpg", "rome 2024.jpg", "in rome.jpg", "chrome.exe"];
        assert!(names.windows(2).all(|n| q.rank(n[0]) < q.rank(n[1])));
    }

    #[test]
    fn days() {
        let q = |text| Query::parse(text).modified;
        assert_eq!(q("date:2024-02-28").1 + 1, q("date:2024-02-29").0);
        assert_eq!(q("date:2024-02-01..2024-02-29"), (q("date:2024-02-01").0, q("date:2024-02-29").1));
        assert_eq!(q("date:2026-02").1 + 1, q("date:2026-03").0);
        assert_eq!((q("date:2026").0, q("date:2026").1), (q("date:2026-01-01").0, q("date:2026-12").1));
        assert!(q("date:today").0 > q("date:week").0);
        assert_eq!(q("date:yesterday").1 + 1, q("date:today").0);
        // every day begins where the one before it ends, also when the clocks change
        for (month, day) in (1..=12).flat_map(|m| (1..28).map(move |d| (m, d))) {
            let (one, next) = (format!("date:2025-{month}-{day}"), format!("date:2025-{month}-{}", day + 1));
            assert_eq!(Query::parse(&one).modified.1 + 1, Query::parse(&next).modified.0);
        }
        assert_eq!(q("date:>2024").1, u64::MAX);
        assert!(!Query::parse("date:soon").words.is_empty());
    }
}
