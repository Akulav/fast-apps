//! Finding and replacing. Every kind of search is a regular expression in the end: the library looks for plain words in
//! it with the processor's widest registers.

use std::ops::Range;

use regex::{NoExpand, Regex, RegexBuilder};

use crate::file::Ends;
use crate::text::Text;

/// More places than this are not listed.
const MOST: usize = 2_000_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub words: String,
    pub case: bool,
    pub whole: bool,
    pub regex: bool,
}

/// The places in a document, in order.
pub struct Found {
    /// For which version of the document.
    pub version: u64,
    pub query: Query,
    pub places: Vec<Range<usize>>,
}

impl Found {
    /// The first place at or behind this one.
    pub fn from(&self, at: usize) -> usize {
        self.places.partition_point(|p| p.start < at)
    }

    /// Those that lie in a part of the text.
    pub fn within(&self, part: &Range<usize>) -> &[Range<usize>] {
        let (first, last) =
            (self.places.partition_point(|p| p.end <= part.start), self.places.partition_point(|p| p.start < part.end));
        &self.places[first..last.max(first)]
    }
}

impl Query {
    /// None with nothing to look for, and why not if it can't be understood.
    pub fn compile(&self) -> Result<Option<Regex>, String> {
        if self.words.is_empty() {
            return Ok(None);
        }
        let words = if self.regex { self.words.clone() } else { regex::escape(&self.words) };
        let made = RegexBuilder::new(&words)
            .case_insensitive(!self.case)
            .multi_line(true)
            .crlf(true)
            .size_limit(20 << 20)
            .build();
        made.map(Some).map_err(|e| match e {
            regex::Error::CompiledTooBig(_) => "That is too much at once.".into(),
            // the last line says what is wrong, those before it show where
            e => e.to_string().lines().last().unwrap_or_default().trim_start_matches("error: ").to_string(),
        })
    }

    fn fits(&self, text: &str, place: &Range<usize>) -> bool {
        let letter = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        !self.whole || !letter(text[..place.start].chars().next_back()) && !letter(text[place.end..].chars().next())
    }

    /// All places. `stop` says if nobody wants to know anymore.
    pub fn all(&self, text: &Text, stop: impl Fn() -> bool) -> Vec<Range<usize>> {
        let Ok(Some(regex)) = self.compile() else { return Vec::new() };
        let bytes = text.flat();
        let Ok(words) = std::str::from_utf8(&bytes) else { return Vec::new() };
        let places = regex.find_iter(words).enumerate().take_while(|(i, _)| i % 4096 != 0 || !stop());
        // a place without letters, such as the beginning of a line, can't be shown or replaced one by one
        let places = places.map(|(_, m)| m.range()).filter(|r| !r.is_empty() && self.fits(words, r));
        places.take(MOST).collect()
    }

    /// What comes in the place of each one.
    fn with(&self, with: &str, ends: Ends) -> String {
        if !self.regex {
            return with.to_string();
        }
        let (mut new, mut chars) = (String::new(), with.chars());
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next() {
                    Some('n') => new.push_str(ends.mark()),
                    Some('t') => new.push('\t'),
                    Some('\\') | None => new.push('\\'),
                    Some(other) => new.extend(['\\', other]),
                },
                c => new.push(c),
            }
        }
        new
    }

    /// One place replaced, if it is one.
    pub fn replaced(&self, text: &Text, place: Range<usize>, with: &str, ends: Ends) -> Option<Text> {
        let regex = self.compile().ok()??;
        // what is around it can matter
        let (from, to) = (text.round(place.start.saturating_sub(4096)), text.round((place.end + 4096).min(text.len())));
        let part = text.string(from..to.max(place.end));
        let at = place.start - from..place.end - from;
        let found = regex.captures_at(&part, at.start)?;
        if found.get(0)?.range() != at || !self.fits(&part, &at) {
            return None;
        }
        let with = self.with(with, ends);
        let mut new = String::new();
        if self.regex {
            found.expand(&with, &mut new)
        } else {
            new = with
        };
        Some(Text::new(new))
    }

    /// Every place replaced: how many, and one change from the first to the last of them.
    pub fn replace_all(&self, text: &Text, with: &str, ends: Ends) -> Option<(usize, Range<usize>, Text)> {
        let regex = self.compile().ok()??;
        let (bytes, with) = (text.flat(), self.with(with, ends));
        let words = std::str::from_utf8(&bytes).ok()?;
        let (mut new, mut from, mut done, mut count) = (String::new(), None, 0, 0);
        for found in regex.captures_iter(words) {
            let place = found.get(0)?.range();
            if !self.fits(words, &place) || self.regex && place.is_empty() && place.start == words.len() && count > 0 {
                continue;
            }
            match from {
                None => from = Some(place.start),
                Some(_) => new.push_str(&words[done..place.start]),
            }
            if self.regex {
                found.expand(&with, &mut new);
            } else {
                use regex::Replacer;
                NoExpand(&with).replace_append(&found, &mut new);
            }
            (done, count) = (place.end, count + 1);
        }
        Some((count, from?..done, Text::new(new)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(words: &str, options: &str) -> Query {
        let has = |c| options.contains(c);
        Query { words: words.into(), case: has('c'), whole: has('w'), regex: has('r') }
    }

    #[test]
    fn finding() {
        let text = Text::from("Cat concat\r\ncat. CAT\r\n");
        let all = |words, options| query(words, options).all(&text, || false);
        assert_eq!(all("cat", "").len(), 4);
        assert_eq!(all("cat", "w"), [0..3, 12..15, 17..20]);
        assert_eq!(all("cat", "cw"), vec![Range { start: 12, end: 15 }]);
        assert_eq!(all("c.t", "").len(), 0);
        assert_eq!(all("^c.t", "r"), [0..3, 12..15]);
        // the end of a line is before both of its marks
        assert_eq!(all("t$", "r"), [9..10, 19..20]);
        assert!(all("^", "r").is_empty());
        assert!(query("(", "r").compile().is_err());
        assert!(query("", "r").compile().unwrap().is_none());
        let found = Found { version: 0, query: query("cat", ""), places: all("cat", "") };
        assert_eq!((found.from(1), found.from(99), found.within(&(8..14)).len()), (1, 4, 2));
    }

    #[test]
    fn replacing() {
        let text = Text::from("a1 b22 c\nd333");
        let all = |words, options, with| {
            let (count, range, new) = query(words, options).replace_all(&text, with, Ends::CrLf).unwrap();
            let mut changed = text.clone();
            changed.splice(range, &new);
            (count, changed.string(0..changed.len()))
        };
        assert_eq!(all(r"([a-z])(\d+)", "r", "$2${1}"), (3, "1a 22b c\n333d".into()));
        assert_eq!(all("b", "", "$1\\n"), (1, "a1 $1\\n22 c\nd333".into()));
        assert_eq!(all(" ", "r", r"\n\t"), (2, "a1\r\n\tb22\r\n\tc\nd333".into()));
        assert_eq!(all("^", "r", "> "), (2, "> a1 b22 c\n> d333".into()));
        assert!(query("x", "").replace_all(&text, "y", Ends::Lf).is_none());
        let one = |place| query(r"(\d)+", "r").replaced(&text, place, "<$0>", Ends::Lf).map(|t| t.string(0..t.len()));
        assert_eq!(one(4..6).as_deref(), Some("<22>"));
        assert_eq!(one(4..5), None);
    }
}
