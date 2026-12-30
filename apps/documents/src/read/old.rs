//! Word's old files, RTF, and plain text in whatever letters it was written.

use std::io::{Cursor, Read};

use windows::Win32::Globalization::{CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};

use super::{Parts, Problem, Text};

/// Text in one of Windows' old sets of letters.
fn decode(data: &[u8], page: u32) -> String {
    let mut out = String::new();
    // Windows takes a signed length
    for part in data.chunks(1 << 24) {
        let mut wide = vec![0u16; part.len() + 1];
        let count = unsafe { MultiByteToWideChar(page, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), part, Some(&mut wide)) };
        out.push_str(&String::from_utf16_lossy(&wide[..count.max(0) as usize]));
    }
    out
}

fn wide(data: &[u8], big: bool) -> String {
    let unit = |b: &[u8; 2]| if big { u16::from_be_bytes(*b) } else { u16::from_le_bytes(*b) };
    char::decode_utf16(data.as_chunks::<2>().0.iter().map(unit)).map(|c| c.unwrap_or('\u{FFFD}')).collect()
}

/// A text file: UTF-8 or UTF-16, or else what this PC wrote before those.
pub fn plain(data: &[u8]) -> String {
    match data {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => wide(rest, false),
        [0xFE, 0xFF, rest @ ..] => wide(rest, true),
        _ => match std::str::from_utf8(data) {
            Ok(text) => text.into(),
            Err(_) => decode(data, CP_ACP),
        },
    }
}

fn number<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..)?.first_chunk().copied()
}

fn long(data: &[u8], at: usize) -> Option<usize> {
    number(data, at).map(|b| u32::from_le_bytes(b) as usize)
}

/// Word 97 to 2003.
pub fn word(data: Vec<u8>) -> Text {
    let Ok(mut file) = cfb::CompoundFile::open(Cursor::new(data)) else { return Text::problem(Problem::Broken) };
    if file.exists("/EncryptedPackage") {
        return Text::problem(Problem::Password); // a new document with a password
    }
    let mut stream = |name: &str| {
        let mut data = Vec::new();
        file.open_stream(name).ok()?.read_to_end(&mut data).ok()?;
        Some(data)
    };
    let Some(main) = stream("/WordDocument") else { return Text::problem(Problem::Broken) };
    let Some(flags) = number(&main, 10).map(u16::from_le_bytes) else { return Text::problem(Problem::Broken) };
    if flags & 0x100 != 0 {
        return Text::problem(Problem::Password);
    }
    let table = stream(if flags & 0x200 != 0 { "/1Table" } else { "/0Table" });
    table.and_then(|table| pieces(&main, &table)).unwrap_or(Text::problem(Problem::Broken))
}

/// The text is in pieces, in the order in which it was written. A table says how they belong together.
fn pieces(main: &[u8], table: &[u8]) -> Option<Text> {
    let (at, length) = (long(main, 0x1A2)?, long(main, 0x1A6)?);
    let mut rest = table.get(at..at.checked_add(length)?)?;
    while rest.first() == Some(&1) {
        // changes to the looks
        rest = rest.get(3 + u16::from_le_bytes(number(rest, 1)?) as usize..)?;
    }
    let list = rest.get(5..5usize.checked_add(long(rest, 1).filter(|_| rest[0] == 2)?)?)?;
    let count = list.len().checked_sub(4)? / 12;
    let mut raw = String::new();
    for i in 0..count {
        let letters = long(list, (i + 1) * 4)?.checked_sub(long(list, i * 4)?)?;
        let place = long(list, (count + 1) * 4 + i * 8 + 2)?;
        let start = place & 0x3FFF_FFFF;
        // what lies outside of the file is left out
        if place & 0x4000_0000 != 0 {
            let start = start / 2;
            raw.push_str(&decode(main.get(start..start.checked_add(letters)?).unwrap_or_default(), 1252));
        } else {
            let end = start.checked_add(letters.checked_mul(2)?)?;
            raw.push_str(&wide(main.get(start..end).unwrap_or_default(), false));
        }
    }
    let mut out = Text { parts: Parts::Pages, ..Text::default() };
    out.part();
    // a field has what it does, then what it shows
    let mut fields: Vec<bool> = Vec::new();
    for c in raw.chars() {
        match c {
            '\u{13}' => fields.push(true),
            '\u{14}' => {
                if let Some(last) = fields.last_mut() {
                    *last = false;
                }
            }
            '\u{15}' => {
                fields.pop();
            }
            _ if fields.contains(&true) => {}
            '\r' | '\u{B}' => out.line(),
            '\u{C}' => out.part(),
            '\u{7}' | '\t' => out.space(),
            '\u{1E}' => out.text.push('-'),
            '\u{1F}' | '\0'..='\u{1F}' => {}
            c => out.text.push(c),
        }
    }
    out.line();
    Some(out)
}

pub fn rtf(data: &[u8]) -> Text {
    let mut out = Text { parts: Parts::Pages, ..Text::default() };
    out.part();
    // is this group shown, and how many letters stand after a \u for programs that don't know it
    let mut groups = vec![(true, 1usize)];
    let (mut page, mut skip, mut half) = (1252, 0usize, None);
    let mut bytes: Vec<u8> = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let (shown, after) = *groups.last().unwrap();
        let c = data[at];
        at += 1;
        // letters in an old set can take two bytes: they are kept until something else comes
        if !(c == b'\\' && data.get(at) == Some(&b'\'')) && !bytes.is_empty() {
            out.text.push_str(&decode(&bytes, page));
            bytes.clear();
        }
        match c {
            b'{' => groups.push((shown, after)),
            b'}' => {
                if groups.len() > 1 {
                    groups.pop();
                }
            }
            b'\r' | b'\n' => {}
            b'\\' => {
                let Some(&next) = data.get(at) else { break };
                at += 1;
                if !next.is_ascii_alphabetic() {
                    match next {
                        b'\'' => {
                            let digits = data.get(at..at + 2).and_then(|d| std::str::from_utf8(d).ok());
                            at += 2;
                            if let Some(byte) = digits.and_then(|d| u8::from_str_radix(d, 16).ok()) {
                                if skip > 0 {
                                    skip -= 1;
                                } else if shown {
                                    bytes.push(byte);
                                }
                            }
                        }
                        b'*' => groups.last_mut().unwrap().0 = false,
                        b'~' if shown => out.space(),
                        b'\\' | b'{' | b'}' if shown => out.text.push(next as char),
                        b'_' if shown => out.text.push('-'),
                        b'\r' | b'\n' if shown => out.line(),
                        _ => {}
                    }
                    continue;
                }
                let start = at - 1;
                let end = |from: usize, is: fn(&u8) -> bool| {
                    data[from..].iter().position(|b| !is(b)).map_or(data.len(), |i| from + i)
                };
                at = end(at, u8::is_ascii_alphabetic);
                let word = &data[start..at];
                let digits = at;
                if data.get(at) == Some(&b'-') {
                    at += 1;
                }
                at = end(at, u8::is_ascii_digit);
                let value: Option<i64> = std::str::from_utf8(&data[digits..at]).ok().and_then(|d| d.parse().ok());
                if data.get(at) == Some(&b' ') {
                    at += 1;
                }
                match word {
                    b"fonttbl" | b"colortbl" | b"stylesheet" | b"info" | b"pict" | b"object" | b"fldinst"
                    | b"listtable" | b"themedata" | b"datastore" => groups.last_mut().unwrap().0 = false,
                    b"ansicpg" => page = value.and_then(|v| v.try_into().ok()).filter(|p| *p > 0).unwrap_or(1252),
                    b"uc" => groups.last_mut().unwrap().1 = value.unwrap_or(1).clamp(0, 8) as usize,
                    b"bin" => at = at.saturating_add(value.unwrap_or(0).max(0) as usize),
                    _ if !shown => {}
                    b"par" | b"line" | b"row" | b"sect" => out.line(),
                    b"page" => out.part(),
                    b"tab" | b"cell" | b"emspace" | b"enspace" => out.space(),
                    b"emdash" | b"endash" => out.text.push('–'),
                    b"rquote" | b"lquote" => out.text.push('\''),
                    b"u" => {
                        // some letters come as two halves
                        let unit = value.unwrap_or(0) as u16;
                        skip = after;
                        match (half.take(), unit) {
                            (Some(high), 0xDC00..=0xDFFF) => {
                                out.text.push_str(&String::from_utf16_lossy(&[high, unit]))
                            }
                            (_, 0xD800..=0xDBFF) => half = Some(unit),
                            _ => out.text.push(char::from_u32(unit.into()).unwrap_or('\u{FFFD}')),
                        }
                    }
                    _ => {}
                }
            }
            _ if skip > 0 => skip -= 1,
            c if shown && c.is_ascii() => out.text.push(c as char),
            c if shown => bytes.push(c),
            _ => {}
        }
    }
    out.text.push_str(&decode(&bytes, page));
    out.line();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn rich_text() {
        let text =
            br"{\rtf1\ansi\ansicpg1250{\fonttbl{\f0 Arial;}}{\*\generator x;}\f0\fs20 Za\'bf\'f3\'b3\'e6 \b bold\b0\par
Ro\u351?u{\uc0\u54620}\{x\}\page Next\tab one\line\u-10179?\u-8704?}";
        let read = rtf(text);
        assert_eq!(read.text, "Zażółć bold\nRoşu한{x}\nNext one\n😀\n");
        assert_eq!(read.starts.len(), 2);
        // cut off anywhere, it never fails
        (0..text.len()).for_each(|end| drop(rtf(&text[..end])));
    }

    #[test]
    fn old_word() {
        // two pieces: one in bytes, one in units of UTF-16
        let mut main = vec![0u8; 0x400];
        main[10..12].copy_from_slice(&0x200u16.to_le_bytes());
        main[0x300..0x30B].copy_from_slice(b"Hello\r\x13x\x14y\x15");
        let units: Vec<u8> = "żó\u{C}ł".encode_utf16().flat_map(u16::to_le_bytes).collect();
        main[0x320..0x328].copy_from_slice(&units);
        let mut list = vec![];
        [0u32, 11, 15].iter().for_each(|n| list.extend(n.to_le_bytes()));
        for place in [0x600u32 | 0x4000_0000, 0x320] {
            list.extend([0, 0]);
            list.extend(place.to_le_bytes());
            list.extend([0, 0]);
        }
        let mut table = vec![1, 2, 0, 9, 9, 2];
        table.extend((list.len() as u32).to_le_bytes());
        table.extend(&list);
        main[0x1A2..0x1A6].copy_from_slice(&0u32.to_le_bytes());
        main[0x1A6..0x1AA].copy_from_slice(&(table.len() as u32).to_le_bytes());
        let mut file = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        file.create_stream("/WordDocument").unwrap().write_all(&main).unwrap();
        file.create_stream("/1Table").unwrap().write_all(&table).unwrap();
        file.flush().unwrap();
        let read = word(file.into_inner().into_inner());
        assert_eq!((&read.text[..], read.problem), ("Hello\nyżó\nł\n", None));
        // nonsense in the table
        for i in 0..table.len() {
            let mut bad = table.clone();
            bad[i] ^= 0xFF;
            pieces(&main, &bad);
        }
    }

    #[test]
    fn letters() {
        assert_eq!(plain(b"\xFF\xFEa\0\x7C\x01"), "aż");
        assert_eq!(plain("\u{FEFF}ż".as_bytes()), "ż");
        assert_eq!(decode(b"\xBF", 1250), "ż");
    }
}
