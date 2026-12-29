//! Subtitles from a text file next to the film: SubRip (.srt) and WebVTT (.vtt).

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Seconds.
    pub from: f64,
    pub to: f64,
    pub text: String,
}

/// All subtitles of a film: "film.srt", "film.en.srt" and so on, the plain one first.
pub fn beside(film: &Path) -> Vec<PathBuf> {
    let Some(stem) = film.file_stem().map(|s| s.to_string_lossy().to_lowercase()) else { return Vec::new() };
    let Some(folder) = film.parent().and_then(|f| std::fs::read_dir(f).ok()) else { return Vec::new() };
    let fits = |path: &PathBuf| {
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        let rest = name.strip_prefix(&stem).unwrap_or_default();
        rest.starts_with('.') && (rest.ends_with(".srt") || rest.ends_with(".vtt"))
    };
    let mut found: Vec<PathBuf> = folder.flatten().map(|e| e.path()).filter(fits).collect();
    found.sort_by_key(|p| (p.as_os_str().len(), p.clone()));
    found
}

pub fn load(path: &Path) -> Option<Vec<Line>> {
    // a text of ten megabytes is no subtitle
    let size = std::fs::metadata(path).ok()?.len();
    if size > 10 << 20 {
        return None;
    }
    let lines = parse(&decode(&std::fs::read(path).ok()?));
    (!lines.is_empty()).then_some(lines)
}

/// Old subtitles are not always UTF-8.
fn decode(data: &[u8]) -> String {
    let wide = |bytes: &[u8], make: fn([u8; 2]) -> u16| {
        String::from_utf16_lossy(&bytes.as_chunks().0.iter().map(|b| make(*b)).collect::<Vec<_>>())
    };
    match data {
        [0xff, 0xfe, rest @ ..] => wide(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => wide(rest, u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => match std::str::from_utf8(data) {
            Ok(text) => text.into(),
            Err(_) => data.iter().map(|b| western(*b)).collect(),
        },
    }
}

/// Windows' Western European letters (1252), which are Latin-1 but for some signs.
fn western(byte: u8) -> char {
    const SIGNS: &str = "€?‚ƒ„…†‡ˆ‰Š‹Œ?Ž??‘’“”•–—˜™š›œ?žŸ";
    match byte {
        0x80..=0x9f => SIGNS.chars().nth(byte as usize - 0x80).unwrap_or('?'),
        _ => byte as char,
    }
}

/// "01:02:03,456", "02:03.456"
fn time(text: &str) -> Option<f64> {
    let mut seconds = 0.0;
    for part in text.trim().split(':') {
        let part: f64 = part.replace(',', ".").parse().ok()?;
        seconds = seconds * 60.0 + part;
    }
    (seconds >= 0.0 && seconds.is_finite()).then_some(seconds)
}

/// Without the marks for italics and the like: "<i>", "{\an8}".
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(['<', '{']) {
        let (before, mark) = rest.split_at(at);
        out.push_str(before);
        let known = mark.starts_with("{\\")
            || mark.starts_with('<') && mark[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/');
        let end = if mark.starts_with('<') { '>' } else { '}' };
        match mark.find(end).filter(|_| known) {
            Some(end) => rest = &mark[end + 1..],
            None => {
                out.push_str(&mark[..1]);
                rest = &mark[1..];
            }
        }
    }
    out.push_str(rest);
    for (mark, sign) in [("&lt;", "<"), ("&gt;", ">"), ("&nbsp;", " "), ("&amp;", "&")] {
        out = out.replace(mark, sign);
    }
    out
}

/// "00:01:02,500 --> 00:01:04,000". What follows the second time is where it should stand.
fn times(row: &str) -> Option<(f64, f64)> {
    let (from, rest) = row.split_once("-->")?;
    time(from).zip(time(rest.split_whitespace().next()?))
}

/// A row with two times starts a line, an empty one ends it. Many files have spaces in their empty rows, or none
/// between two lines at all: then the number of the next line is in front of its times.
pub fn parse(text: &str) -> Vec<Line> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = Vec::new();
    let mut open: Option<((f64, f64), Vec<&str>)> = None;
    let mut finish = |line: Option<((f64, f64), Vec<&str>)>| {
        let Some(((from, to), rows)) = line else { return };
        let words = plain(&rows.join("\n")).trim().to_string();
        if !words.is_empty() && to > from {
            lines.push(Line { from, to, text: words });
        }
    };
    for row in text.lines().map(str::trim) {
        if let Some(when) = times(row) {
            if let Some((_, rows)) = &mut open {
                rows.pop_if(|last| last.bytes().all(|b| b.is_ascii_digit()));
            }
            finish(open.replace((when, Vec::new())));
        } else if row.is_empty() {
            finish(open.take());
        } else if let Some((_, rows)) = &mut open {
            rows.push(row);
        }
    }
    finish(open);
    lines.sort_by(|a, b| a.from.total_cmp(&b.from));
    lines
}

/// What is said at a time. Two people can talk at once.
pub fn at(lines: &[Line], time: f64) -> String {
    let started = lines.partition_point(|l| l.from <= time);
    let said: Vec<&str> =
        lines[started.saturating_sub(8)..started].iter().filter(|l| time < l.to).map(|l| l.text.as_str()).collect();
    said.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subrip() {
        let text = "\r\n1\r\n00:00:01,500 --> 00:00:03,000\r\n<i>Hello</i>\r\n{\\an8}you\r\n\r\n2\r\n01:00:00,000 --> \
                    01:00:02,000\r\n1 < 2 {really}\r\n\r\n3\r\nbroken --> 5\r\nno";
        let lines = parse(text);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], Line { from: 1.5, to: 3.0, text: "Hello\nyou".into() });
        assert_eq!((lines[1].from, lines[1].text.as_str()), (3600.0, "1 < 2 {really}"));
        assert_eq!(at(&lines, 1.5), "Hello\nyou");
        assert_eq!(at(&lines, 3.0), "");
        assert_eq!(at(&lines, 0.0), "");
    }

    #[test]
    fn untidy_files() {
        let text = "1\n00:00:01,000 --> 00:00:02,000\nOne\n \n2\n00:00:02,000 --> 00:00:03,000\nTwo\n3\n\
                    00:00:03,000 --> 00:00:04,000\nThree\n4";
        let words: Vec<_> = parse(text).into_iter().map(|l| l.text).collect();
        assert_eq!(words, ["One", "Two", "Three\n4"]);
    }

    #[test]
    fn webvtt() {
        let text = "WEBVTT\n\nNOTE a --> b\n\nintro\n00:01.000 --> 00:04.000 line:0 align:start\n<v Ann>A &amp; B\n\n\
                    00:02.000 --> 00:03.000\nC";
        let lines = parse(text);
        assert_eq!(at(&lines, 2.5), "A & B\nC");
        assert_eq!(at(&lines, 3.5), "A & B");
    }

    #[test]
    fn old_letters() {
        assert_eq!(decode(b"\xc4rger \x84so\x93"), "Ärger „so“");
        assert_eq!(decode(b"\xef\xbb\xbf\xc3\xa4"), "ä");
        assert_eq!(decode(b"\xff\xfeA\0"), "A");
    }
}
