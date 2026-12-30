//! What is in a value: as people read it, as it is edited, and back.

use fast_common::hive::{Value, text_data, text_in};
use fast_common::text;

pub const SZ: u32 = 1;
pub const EXPAND: u32 = 2;
pub const BINARY: u32 = 3;
pub const DWORD: u32 = 4;
pub const MULTI: u32 = 7;
pub const QWORD: u32 = 11;

/// The kinds one can make, and what they are called.
pub const KINDS: [(u32, &str, &str); 6] = [
    (SZ, "REG_SZ", "Text"),
    (EXPAND, "REG_EXPAND_SZ", "Text with %names%"),
    (DWORD, "REG_DWORD", "Number, 32 bits"),
    (QWORD, "REG_QWORD", "Number, 64 bits"),
    (MULTI, "REG_MULTI_SZ", "Several texts"),
    (BINARY, "REG_BINARY", "Bytes"),
];

pub fn kind_name(kind: u32) -> String {
    match kind {
        0 => "REG_NONE".into(),
        5 => "REG_DWORD_BIG_ENDIAN".into(),
        6 => "REG_LINK".into(),
        8 => "REG_RESOURCE_LIST".into(),
        9 => "REG_FULL_RESOURCE_DESCRIPTOR".into(),
        10 => "REG_RESOURCE_REQUIREMENTS_LIST".into(),
        _ => KINDS.iter().find(|k| k.0 == kind).map_or_else(|| format!("0x{kind:x}"), |k| k.1.into()),
    }
}

/// How a value is edited.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Way {
    Text,
    Number,
    /// One text in each line.
    Lines,
    /// Bytes as "0a ff".
    Hex,
}

/// The texts of a REG_MULTI_SZ, if it is a proper one: each ends with a zero, and so does the list.
fn lines_in(data: &[u8]) -> Option<Vec<String>> {
    if data.is_empty() {
        return Some(Vec::new());
    }
    let (units, []) = data.as_chunks::<2>() else { return None };
    let units: Vec<u16> = units.iter().map(|u| u16::from_le_bytes(*u)).collect();
    let units = units.strip_suffix(&[0])?;
    if units.is_empty() {
        return Some(Vec::new());
    }
    let units = units.strip_suffix(&[0])?;
    units.split(|u| *u == 0).map(|u| String::from_utf16(u).ok().filter(|t| !t.is_empty())).collect()
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}

fn number(value: &Value) -> Option<u64> {
    match value.kind {
        DWORD => Some(u32::from_le_bytes(value.data[..].try_into().ok()?).into()),
        QWORD => Some(u64::from_le_bytes(value.data[..].try_into().ok()?)),
        _ => None,
    }
}

/// How it can be edited without losing anything, and the texts for that.
pub fn to_edit(value: &Value) -> (Way, Vec<String>) {
    let one_line = |t: &String| !t.contains(char::is_control);
    let bytes = || (Way::Hex, vec![hex(&value.data)]);
    match value.kind {
        SZ | EXPAND if value.data.is_empty() => (Way::Text, vec![String::new()]),
        SZ | EXPAND => text_in(&value.data).filter(one_line).map_or_else(bytes, |t| (Way::Text, vec![t])),
        DWORD | QWORD => number(value).map_or_else(bytes, |n| (Way::Number, vec![n.to_string()])),
        MULTI => lines_in(&value.data).filter(|l| l.iter().all(one_line)).map_or_else(bytes, |l| (Way::Lines, l)),
        _ => bytes(),
    }
}

/// What a new value of this kind is edited as.
pub fn way_of(kind: u32) -> Way {
    match kind {
        SZ | EXPAND => Way::Text,
        DWORD | QWORD => Way::Number,
        MULTI => Way::Lines,
        _ => Way::Hex,
    }
}

/// The bytes for what was typed, or what is wrong with it.
pub fn from_edit(kind: u32, way: Way, typed: &[String]) -> Result<Vec<u8>, String> {
    let first = typed.first().map_or("", |t| t.trim());
    match way {
        Way::Text => Ok(text_data(typed.first().map_or("", |t| t))),
        Way::Lines => {
            let lines = typed.iter().filter(|t| !t.is_empty());
            Ok(lines.flat_map(|t| text_data(t)).chain([0, 0]).collect())
        }
        Way::Number => {
            let typed = match first.strip_prefix("0x").or(first.strip_prefix("0X")) {
                Some(digits) => u64::from_str_radix(digits, 16),
                None => first.parse(),
            };
            match (typed, kind) {
                (Ok(n), QWORD) => Ok(n.to_le_bytes().to_vec()),
                (Ok(n), _) if n <= u32::MAX.into() => Ok((n as u32).to_le_bytes().to_vec()),
                (Ok(_), _) => Err("The largest number here is 4294967295 (0xffffffff).".into()),
                _ => Err("Type a number such as 42, or 0x2a.".into()),
            }
        }
        Way::Hex => {
            let digits: Vec<char> = first.chars().filter(|c| !c.is_whitespace() && *c != ',').collect();
            let value = |c: &char| c.to_digit(16).map(|d| d as u8);
            let digits: Option<Vec<u8>> = digits.iter().map(value).collect();
            match digits {
                Some(d) if d.len() % 2 == 0 => Ok(d.as_chunks::<2>().0.iter().map(|[a, b]| a << 4 | b).collect()),
                _ => Err("Type bytes as two digits each, from 00 to ff.".into()),
            }
        }
    }
}

/// One line for the list.
pub fn shown(value: &Value) -> String {
    const LONG: usize = 300;
    let short = |t: String| if t.len() > LONG { t.chars().take(LONG).collect::<String>() + "…" } else { t };
    let bytes = || {
        let start = hex(&value.data[..value.data.len().min(48)]);
        let rest = if value.data.len() > 48 { "…" } else { "" };
        if value.data.is_empty() {
            "(empty)".into()
        } else {
            format!("{start}{rest}   {}", text::plural(value.data.len() as u64, "byte"))
        }
    };
    match value.kind {
        SZ | EXPAND if value.data.is_empty() => String::new(),
        SZ | EXPAND => text_in(&value.data).map_or_else(bytes, |t| short(t.replace(['\r', '\n', '\t'], " "))),
        DWORD | QWORD => number(value).map_or_else(bytes, |n| format!("{n}  (0x{n:x})")),
        MULTI => lines_in(&value.data).map_or_else(bytes, |l| short(l.join("  ·  "))),
        _ => bytes(),
    }
}

/// Is this in the value? `wanted` is in small letters. Numbers are found as they are shown.
pub fn contains(value: &Value, wanted: &str) -> bool {
    match value.kind {
        SZ | EXPAND | MULTI | DWORD | QWORD => {
            let units = value.data.as_chunks::<2>().0.iter().map(|u| u16::from_le_bytes(*u));
            if matches!(value.kind, DWORD | QWORD) {
                return number(value).is_some_and(|n| n.to_string() == wanted || format!("0x{n:x}") == wanted);
            }
            let text: String = char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect();
            text.to_lowercase().contains(wanted)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(kind: u32, data: Vec<u8>) -> Value {
        Value { name: "x".into(), kind, data }
    }

    #[test]
    fn editing_loses_nothing() {
        let lines = [text_data("one"), text_data("two"), vec![0, 0]].concat();
        for (kind, data, way) in [
            (SZ, text_data("żółw %x% \"q\""), Way::Text),
            (EXPAND, text_data(""), Way::Text),
            // no zero at the end, half a letter, and two lines
            (SZ, vec![65, 0], Way::Hex),
            (SZ, vec![65, 0, 0], Way::Hex),
            (SZ, text_data("a\r\nb"), Way::Hex),
            (DWORD, 4_000_000_000_u32.to_le_bytes().to_vec(), Way::Number),
            (DWORD, vec![1, 2], Way::Hex),
            (QWORD, u64::MAX.to_le_bytes().to_vec(), Way::Number),
            (MULTI, lines.clone(), Way::Lines),
            (MULTI, vec![0, 0], Way::Lines),
            // an empty text in the middle would end the list
            (MULTI, [text_data("a"), text_data(""), text_data("b"), vec![0, 0]].concat(), Way::Hex),
            (BINARY, (0..=255).collect(), Way::Hex),
            (BINARY, vec![], Way::Hex),
            (0x1234, vec![7], Way::Hex),
        ] {
            let (is, texts) = to_edit(&value(kind, data.clone()));
            assert_eq!(is, way, "{kind} {data:?}");
            assert_eq!(from_edit(kind, is, &texts), Ok(data), "{kind} {texts:?}");
        }
    }

    #[test]
    fn typing() {
        let from = |kind, text: &str| from_edit(kind, way_of(kind), &[text.to_string()]);
        assert_eq!(from(DWORD, " 0x2A "), Ok(vec![42, 0, 0, 0]));
        assert!(from(DWORD, "4294967296").is_err() && from(DWORD, "-1").is_err() && from(DWORD, "").is_err());
        assert_eq!(from(QWORD, "4294967296"), Ok(vec![0, 0, 0, 0, 1, 0, 0, 0]));
        assert_eq!(from(BINARY, "0aFF, 01"), Ok(vec![10, 255, 1]));
        assert!(from(BINARY, "0").is_err() && from(BINARY, "xy").is_err() && from(BINARY, "żż").is_err());
    }

    #[test]
    fn finding() {
        assert!(contains(&value(SZ, text_data("Hello World")), "lo wo"));
        assert!(contains(&value(DWORD, vec![42, 0, 0, 0]), "42") && contains(&value(DWORD, vec![42, 0, 0, 0]), "0x2a"));
        assert!(!contains(&value(DWORD, vec![42, 0, 0, 0]), "4") && !contains(&value(BINARY, vec![65, 0]), "a"));
        assert_eq!(shown(&value(DWORD, vec![42, 0, 0, 0])), "42  (0x2a)");
        assert!(shown(&value(BINARY, vec![1; 100])).ends_with("100 bytes"));
    }
}
