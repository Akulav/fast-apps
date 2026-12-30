//! Splits a text into words, the same way for documents and for what is typed. "Café" and "cafe" are one word, so are
//! "ﬁle" and "file". Chinese and Japanese don't put spaces between words: there each character counts as one.

use std::sync::LazyLock;

/// A longer one is cut: it is no word but data.
const LONGEST: usize = 48;

/// Letters with something on them, and what they are found as.
const PLAIN: [(&str, char); 29] = [
    ("àáâãäåāăąǎạảấầẩẫậắằẳẵặ", 'a'),
    ("çćĉċč", 'c'),
    ("ďđð", 'd'),
    ("èéêëēĕėęěẹẻẽếềểễệ", 'e'),
    ("ĝğġģ", 'g'),
    ("ĥħ", 'h'),
    ("ìíîïĩīĭįıǐỉị", 'i'),
    ("ĵ", 'j'),
    ("ķ", 'k'),
    ("ĺļľŀł", 'l'),
    ("ñńņňŉ", 'n'),
    ("òóôõöøōŏőơǒọỏốồổỗộớờởỡợ", 'o'),
    ("ŕŗř", 'r'),
    ("śŝşšșſ", 's'),
    ("ţťŧț", 't'),
    ("ùúûüũūŭůűųưǔụủứừửữự", 'u'),
    ("ŵẁẃẅ", 'w'),
    ("ýÿŷỳỵỷỹ", 'y'),
    ("źżž", 'z'),
    ("ά", 'α'),
    ("έ", 'ε'),
    ("ή", 'η'),
    ("ίϊΐ", 'ι'),
    ("ό", 'ο'),
    ("ύϋΰ", 'υ'),
    ("ώ", 'ω'),
    ("ς", 'σ'),
    ("ё", 'е'),
    ("ѝ", 'и'),
];

static TABLE: LazyLock<Vec<char>> = LazyLock::new(|| {
    let mut table: Vec<char> = (0..0x1F00).map(|c| char::from_u32(c).unwrap_or(' ')).collect();
    for (letters, plain) in PLAIN {
        letters.chars().for_each(|c| table[c as usize] = plain);
    }
    table
});

fn put(c: char, out: &mut String) {
    for c in c.to_lowercase() {
        match c {
            'ß' => out.push_str("ss"),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            'þ' => out.push_str("th"),
            'ﬀ' => out.push_str("ff"),
            'ﬁ' => out.push_str("fi"),
            'ﬂ' => out.push_str("fl"),
            'ﬃ' => out.push_str("ffi"),
            'ﬄ' => out.push_str("ffl"),
            'ﬅ' | 'ﬆ' => out.push_str("st"),
            '！'..='～' => out.push(char::from_u32(c as u32 - 0xFEE0).unwrap_or(c).to_ascii_lowercase()),
            // an accent that is written after its letter
            '\u{300}'..='\u{36F}' | '\u{AD}' => {}
            c => out.push(TABLE.get(c as usize).copied().unwrap_or(c)),
        }
    }
}

/// A character that is a word by itself.
fn alone(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF)
}

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '\u{300}'..='\u{36F}' | '\u{AD}')
}

/// Calls `each` with every word as it is looked up, and where it stands. It says if it wants more.
pub fn each(text: &str, mut each: impl FnMut(&str, usize, usize) -> bool) {
    let bytes = text.as_bytes();
    let (mut at, mut word) = (0, String::with_capacity(64));
    while at < bytes.len() {
        let start = at;
        word.clear();
        // most letters are plain ones
        while at < bytes.len() && bytes[at].is_ascii_alphanumeric() {
            word.push(bytes[at].to_ascii_lowercase() as char);
            at += 1;
        }
        if at < bytes.len() && bytes[at].is_ascii() {
            if at == start {
                at += 1;
                continue;
            }
        } else {
            for c in text[at..].chars() {
                if !in_word(c) || (alone(c) && at > start) {
                    break;
                }
                put(c, &mut word);
                at += c.len_utf8();
                if alone(c) {
                    break;
                }
            }
            if at == start {
                at += text[at..].chars().next().map_or(1, char::len_utf8);
                continue;
            }
        }
        if word.len() > LONGEST {
            let end = (0..=LONGEST).rev().find(|i| word.is_char_boundary(*i)).unwrap_or(0);
            word.truncate(end);
        }
        if !word.is_empty() && !each(&word, start, at) {
            return;
        }
    }
}

pub fn of(text: &str) -> Vec<String> {
    let mut all = Vec::new();
    each(text, |word, _, _| {
        all.push(word.to_string());
        true
    });
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitting() {
        assert_eq!(of("Don't PANIC: 42 e-mails!"), ["don", "t", "panic", "42", "e", "mails"]);
        assert_eq!(
            of("Café cafe\u{301} ŞTIINȚĂ straße ﬁle Łódź"),
            ["cafe", "cafe", "stiinta", "strasse", "file", "lodz"]
        );
        assert_eq!(of("Ёлка ΟΔΌΣ"), ["елка", "οδοσ"]);
        assert_eq!(of("東京tower 塔"), ["東", "京", "tower", "塔"]);
        assert_eq!(of("docu\u{AD}ment ＡＢＣ１"), ["document", "abc1"]);
        assert_eq!(of(&"ż".repeat(200))[0].len(), LONGEST);
        assert!(of(" .,\u{300}").is_empty());
    }

    #[test]
    fn places() {
        let text = "Zażółć, gęślą";
        let mut found = Vec::new();
        each(text, |_, from, to| {
            found.push(&text[from..to]);
            true
        });
        assert_eq!(found, ["Zażółć", "gęślą"]);
        let mut count = 0;
        each("a b c", |_, _, _| {
            count += 1;
            count < 2
        });
        assert_eq!(count, 2);
    }
}
