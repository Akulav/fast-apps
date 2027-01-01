//! The search: how well words fit to what was typed. What is searched in has to be in small letters already.

/// Words of a question that say nothing.
const EMPTY: [&str; 24] = [
    "a", "an", "the", "my", "is", "are", "of", "for", "what", "whats", "what's", "which", "do", "does", "i", "have",
    "in", "this", "how", "much", "many", "current", "to", "where",
];

pub fn plain(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

#[derive(Clone, Copy, PartialEq)]
pub enum Care {
    /// All the words, as they are typed.
    Exact,
    /// All the words, each with one wrong letter.
    Typos,
    /// As many of the words as there are.
    Some,
}

pub struct Question {
    /// As typed, and with letters and numbers only.
    words: Vec<(String, String)>,
    care: Care,
}

impl Question {
    /// None if nothing was typed.
    pub fn new(typed: &str, care: Care) -> Option<Self> {
        let typed = typed.to_lowercase();
        let all: Vec<(String, String)> = typed.split_whitespace().map(|w| (w.to_string(), plain(w))).collect();
        let said: Vec<_> = all.iter().filter(|w| !EMPTY.contains(&&*w.0)).cloned().collect();
        // somebody may look for just such a word
        let words = if said.is_empty() { all } else { said };
        (!words.is_empty()).then_some(Question { words, care })
    }

    /// The sum over all words of what `best` finds for each. None if a word is nowhere.
    pub fn score(&self, best: impl Fn(&Word) -> u32) -> Option<u32> {
        let (mut sum, mut found) = (0, 0);
        for (raw, plain) in &self.words {
            let one = best(&Word { raw, plain, typos: self.care == Care::Typos });
            if one == 0 && self.care != Care::Some {
                return None;
            }
            found += u32::from(one > 0);
            sum += one;
        }
        (found > 0).then_some(sum * found)
    }
}

pub struct Word<'a> {
    raw: &'a str,
    plain: &'a str,
    typos: bool,
}

impl Word<'_> {
    /// How well it fits into some words: whole, or only as the beginning of one.
    pub fn fits(&self, words: &str) -> u32 {
        let parts = |c: char| c.is_whitespace() || matches!(c, '/' | '(' | ')' | ',' | ';');
        words.split(parts).map(|w| self.fits_one(w)).max().unwrap_or(0)
    }

    fn fits_one(&self, word: &str) -> u32 {
        let letters = || word.chars().filter(|c| c.is_alphanumeric());
        let mut left = letters();
        if !self.plain.is_empty() && self.plain.chars().all(|c| left.next() == Some(c)) {
            return if left.next().is_none() { 3 } else { 2 };
        }
        // "extensions" finds "extension" as well
        let one = self.plain.strip_suffix('s').filter(|w| w.len() > 3);
        if one.is_some_and(|one| letters().eq(one.chars())) {
            return 2;
        }
        u32::from(self.typos && self.plain.chars().count() > 3 && almost(self.plain, letters()))
    }

    /// Is it somewhere in the text?
    pub fn inside(&self, text: &str) -> u32 {
        u32::from(text.contains(self.raw) || !self.plain.is_empty() && plain(text).contains(self.plain))
    }
}

/// The same but for one letter: wrong, missing, too much, or two that changed places. The word may go on afterwards.
fn almost(typed: &str, word: impl Iterator<Item = char>) -> bool {
    let (typed, word): (Vec<char>, Vec<char>) = (typed.chars().collect(), word.collect());
    let same = typed.iter().zip(&word).take_while(|(a, b)| a == b).count();
    if same == 0 {
        return false; // the first letter is hardly ever wrong, and there would be too many others
    }
    let (typed, word) = (&typed[same..], &word[same..]);
    let rest = |typed: &[char], word: &[char]| word.starts_with(typed);
    match (typed, word) {
        ([], _) => true,
        ([a, b, t @ ..], [x, y, w @ ..]) if a == y && b == x && rest(t, w) => true,
        ([_, t @ ..], [_, w @ ..]) => rest(t, w) || rest(typed, w) || rest(t, word),
        ([_], []) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fits(typed: &str, words: &str, care: Care) -> u32 {
        Question::new(typed, care).unwrap().score(|w| w.fits(words)).unwrap_or(0)
    }

    #[test]
    fn words() {
        assert_eq!(fits("mouse", "mouse speed", Care::Exact), 3);
        assert_eq!(fits("mou", "mouse speed", Care::Exact), 2);
        assert_eq!(fits("extensions", "file extension", Care::Exact), 2);
        assert_eq!(fits("speed mouse", "mouse speed", Care::Exact), 12);
        assert_eq!(fits("mouse colour", "mouse speed", Care::Exact), 0);
        assert!(fits("mouse colour", "mouse speed", Care::Some) > 0);
        assert!(Question::new("  ", Care::Exact).is_none());
        assert!(Question::new("the", Care::Exact).is_some());
    }

    #[test]
    fn one_wrong_letter() {
        for typed in ["moise", "mose", "mouuse", "muose", "mousd", "mousee"] {
            assert_eq!(fits(typed, "mouse", Care::Exact), 0, "{typed}");
            assert_eq!(fits(typed, "mouse", Care::Typos), 1, "{typed}");
        }
        for typed in ["house", "moxxe", "mou s"] {
            assert_eq!(fits(typed, "mouse", Care::Typos), 0, "{typed}");
        }
    }
}
