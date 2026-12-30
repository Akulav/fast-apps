//! What is known about the PC, line by line, and the search in it.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Windows,
    Board,
    Processor,
    Memory,
    Graphics,
    Disks,
    Network,
    Devices,
}

impl Section {
    pub const ALL: [Section; 8] = [
        Section::Windows,
        Section::Board,
        Section::Processor,
        Section::Memory,
        Section::Graphics,
        Section::Disks,
        Section::Network,
        Section::Devices,
    ];

    /// Its name and its symbol.
    pub fn look(self) -> (&'static str, &'static str) {
        match self {
            Section::Windows => ("Windows", "\u{E770}"),
            Section::Board => ("Board and BIOS", "\u{ECAA}"),
            Section::Processor => ("Processor", "\u{E950}"),
            Section::Memory => ("Memory", "\u{E964}"),
            Section::Graphics => ("Graphics and screens", "\u{E7F4}"),
            Section::Disks => ("Disks", "\u{EDA2}"),
            Section::Network => ("Network", "\u{E968}"),
            Section::Devices => ("All devices", "\u{E772}"),
        }
    }

    /// Other words people use for it.
    fn words(self) -> &'static str {
        match self {
            Section::Windows => "os operating system pc computer",
            Section::Board => "motherboard mainboard mobo bios uefi firmware",
            Section::Processor => "cpu chip",
            Section::Memory => "ram dimm",
            Section::Graphics => "gpu video card controller display monitor adapter",
            Section::Disks => "disk drive storage ssd hdd nvme hard",
            Section::Network => "network controller card adapter nic internet",
            Section::Devices => "device driver hardware",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fact {
    pub section: Section,
    /// What it is about, such as one of the network cards.
    pub group: String,
    pub name: String,
    pub value: String,
    /// Other words to find it by.
    pub words: String,
    /// The name it has on the first page, if it is there.
    pub top: Option<&'static str>,
    /// Says which PC this is, or where: not for everybody.
    pub private: bool,
}

/// Collects the lines of one group.
pub struct Group<'a> {
    pub to: &'a mut Vec<Fact>,
    pub section: Section,
    pub name: String,
}

impl Group<'_> {
    /// Adds a line, unless there is nothing to say.
    pub fn add(&mut self, name: &str, value: impl Into<String>) -> &mut Self {
        self.push(name, value.into(), None, false)
    }

    pub fn top(&mut self, top: &'static str, name: &str, value: impl Into<String>) -> &mut Self {
        self.push(name, value.into(), Some(top), false)
    }

    pub fn private(&mut self, name: &str, value: impl Into<String>) -> &mut Self {
        self.push(name, value.into(), None, true)
    }

    fn push(&mut self, name: &str, value: String, top: Option<&'static str>, private: bool) -> &mut Self {
        let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
        if !value.is_empty() {
            let (section, group) = (self.section, self.name.clone());
            let fact = Fact { section, group, name: name.into(), value, words: String::new(), top, private };
            self.to.push(fact);
        }
        self
    }

    /// More words for the line that was added last, whether it was or not.
    pub fn also(&mut self, name: &str, words: &str) -> &mut Self {
        if let Some(last) = self.to.last_mut().filter(|f| f.name == name && f.group == self.name) {
            last.words = words.into();
        }
        self
    }
}

pub fn group<'a>(to: &'a mut Vec<Fact>, section: Section, name: impl Into<String>) -> Group<'a> {
    Group { to, section, name: name.into() }
}

/// Words of a question that say nothing.
const EMPTY: [&str; 22] = [
    "a", "an", "the", "my", "is", "are", "of", "for", "what", "whats", "what's", "which", "do", "does", "i", "have",
    "in", "this", "how", "much", "many", "current",
];

fn plain(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// How well a word fits into some words: whole, or only as the beginning of one.
fn fits(words: &str, word: &str) -> u32 {
    let one = |w: &str| {
        let w = plain(w);
        if w == word { 3 } else { 2 * u32::from(w.starts_with(word)) }
    };
    let parts = |c: char| c.is_whitespace() || matches!(c, '/' | '(' | ')' | ',');
    words.split(parts).map(one).max().unwrap_or(0)
}

/// Numbers of the lines that have all the words, the best first.
pub fn find(facts: &[Fact], typed: &str) -> Vec<usize> {
    let typed = typed.to_lowercase();
    let all: Vec<(&str, String)> = typed.split_whitespace().map(|w| (w, plain(w))).collect();
    let said: Vec<_> = all.iter().filter(|w| !EMPTY.contains(&w.0)).cloned().collect();
    // somebody may look for just such a word
    let words = if said.is_empty() { all } else { said };
    if words.is_empty() {
        return Vec::new();
    }
    let score = |fact: &Fact| -> Option<u32> {
        let (name, group, value) = (fact.name.to_lowercase(), fact.group.to_lowercase(), fact.value.to_lowercase());
        let top = fact.top.unwrap_or_default().to_lowercase();
        let section = fact.section.look().0.to_lowercase();
        let mut sum = u32::from(fact.top.is_some());
        for (raw, word) in &words {
            let inside = |text: &str| u32::from(text.contains(raw) || !word.is_empty() && plain(text).contains(word));
            let ways = [
                10 * fits(&name, word),
                10 * fits(&top, word),
                8 * fits(&fact.words, word),
                6 * fits(&group, word),
                5 * fits(&section, word).max(fits(fact.section.words(), word)),
                6 * fits(&value, word),
                4 * inside(&value),
                4 * inside(&group),
                3 * inside(&name),
            ];
            sum += ways.into_iter().max().filter(|s| *s > 0)?;
        }
        // lists of everything come after what was picked out
        Some(if fact.section == Section::Devices { sum / 2 } else { sum })
    };
    let mut found: Vec<(u32, usize)> = facts.iter().enumerate().filter_map(|(i, f)| Some((score(f)?, i))).collect();
    found.sort_by_key(|(score, at)| (std::cmp::Reverse(*score), *at));
    found.into_iter().map(|f| f.1).collect()
}

/// Everything as text, to send or keep.
pub fn as_text<'a>(facts: impl Iterator<Item = &'a Fact>, private: bool) -> String {
    let mut text = String::new();
    let (mut section, mut group) = (None, None);
    for fact in facts.filter(|f| private || !f.private) {
        if section != Some(fact.section) {
            text += &format!("{}== {} ==\r\n", if text.is_empty() { "" } else { "\r\n" }, fact.section.look().0);
            (section, group) = (Some(fact.section), None);
        }
        if group != Some(&fact.group) {
            text += &format!("\r\n{}\r\n", fact.group);
            group = Some(&fact.group);
        }
        text += &format!("  {}: {}\r\n", fact.name, fact.value);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> Vec<Fact> {
        let mut all = Vec::new();
        group(&mut all, Section::Windows, "Windows").add("Version", "24H2").add("Nothing", "  ");
        group(&mut all, Section::Board, "BIOS")
            .add("Maker", "American Megatrends")
            .top("BIOS version", "Version", "F31")
            .add("Date", "2024-01-02");
        group(&mut all, Section::Processor, "Processor").add("Model", "AMD Ryzen 9").private("Serial number", "77");
        group(&mut all, Section::Network, "Realtek Gaming 2.5GbE")
            .add("Model", "Realtek Gaming 2.5GbE")
            .also("Model", "ethernet lan")
            .private("MAC address", "AA-BB");
        group(&mut all, Section::Devices, "Network").add("Realtek Gaming 2.5GbE", "Driver 10.1");
        all
    }

    #[test]
    fn answers_come_first() {
        let all = some();
        let first = |q: &str| find(&all, q).first().map(|i| &*all[*i].value);
        assert_eq!(first("bios version"), Some("F31"));
        assert_eq!(first("what's my BIOS version"), Some("F31"));
        assert_eq!(first("network controller model"), Some("Realtek Gaming 2.5GbE"));
        assert_eq!(first("ethernet"), Some("Realtek Gaming 2.5GbE"));
        assert_eq!(first("mac"), Some("AA-BB"));
        assert_eq!(first("aabb"), Some("AA-BB"));
        assert_eq!(first("cpu"), Some("AMD Ryzen 9"));
        assert_eq!(first("ryz"), Some("AMD Ryzen 9"));
        assert_eq!((first("zebra"), first(""), first("bios zebra")), (None, None, None));
        assert_eq!(all.len(), 9);
    }

    #[test]
    fn to_send() {
        let all = some();
        let (whole, less) = (as_text(all.iter(), true), as_text(all.iter(), false));
        assert!(whole.contains("AA-BB") && whole.contains("== Board and BIOS ==\r\n\r\nBIOS\r\n  Maker: American"));
        assert!(!less.contains("AA-BB") && !less.contains("77") && less.contains("F31"));
    }
}
