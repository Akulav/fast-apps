//! Finds documents by words. All words must be in one; the best come first.
//!
//! `red car` finds both words anywhere, `"red car"` one after the other, `-blue` leaves out what has it. A word also
//! finds those that begin with it, and from four letters on those that have it inside.

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::index::{GONE, Index};
use crate::read::Parts;
use crate::segment::{Block, Document, Entries, Found, Segment, put_entry};
use crate::words;

/// A word may stand for many. More places than this are not read, the farthest ones are left out.
const MOST: usize = 48 << 20;
/// So many words before and after a found one are shown.
const AROUND: u32 = 14;
/// Found words that are no farther apart are shown in one line.
const NEAR: u32 = 12;

#[derive(Clone, Debug, PartialEq)]
pub struct Term {
    pub words: Vec<String>,
    pub not: bool,
    /// Just as it is written, because it is in quotes.
    exact: bool,
}

pub fn parse(text: &str) -> Vec<Term> {
    let mut all = Vec::new();
    let text = text.replace(['“', '”', '„', '«', '»'], "\"");
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        let mut not = false;
        if let Some(after) = rest.strip_prefix('-') {
            (rest, not) = (after, true);
        }
        let (part, exact, after) = match rest.strip_prefix('"') {
            // a quotation that isn't finished goes to the end
            Some(quoted) => {
                let end = quoted.find('"').unwrap_or(quoted.len());
                (&quoted[..end], true, quoted.get(end + 1..).unwrap_or(""))
            }
            None => {
                let end = rest.find(|c: char| c.is_whitespace() || c == '"').unwrap_or(rest.len());
                (&rest[..end], false, &rest[end..])
            }
        };
        let term = Term { words: words::of(part), not, exact };
        if !term.words.is_empty() && !all.contains(&term) {
            all.push(term);
        }
        rest = after.trim_start();
    }
    all
}

/// Places of one word, or of a phrase: some lists after each other, each for one spelling.
struct Places {
    data: Vec<u8>,
    /// Where each list is, and how good a match its word is.
    lists: Vec<(usize, usize, f32)>,
    /// How many words long what was found is.
    long: u32,
}

/// What was found in one part of the index.
struct Part {
    terms: Vec<Places>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Match {
    segment: u32,
    number: u32,
    /// In the list of documents.
    pub doc: u32,
    pub count: u32,
    score: f32,
}

#[derive(Default)]
pub struct Results {
    pub documents: Vec<Match>,
    /// How often in all of them.
    pub places: u64,
    parts: Vec<Part>,
    /// Words that are nowhere, and what was searched instead.
    pub instead: Vec<(String, String)>,
}

/// A place in a document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub at: u32,
    long: u32,
    term: u32,
}

fn read(segment: &Segment, mut found: Vec<(Found, f32)>) -> Places {
    let mut places = Places { data: Vec::new(), lists: Vec::new(), long: 1 };
    // the best first, and among them in the order of the file: neighbours are read at once
    found.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.at.cmp(&b.0.at)));
    let mut rest = &found[..];
    while let Some(first) = rest.first() {
        const GAP: u64 = 16 << 10;
        let (mut end, mut count) = (first.0.at + u64::from(first.0.length), 1);
        for next in &rest[1..] {
            if next.0.at < end || next.0.at - end > GAP {
                break;
            }
            end = next.0.at + u64::from(next.0.length);
            count += 1;
        }
        let length = (end - first.0.at) as usize;
        if !places.data.is_empty() && places.data.len() + length > MOST {
            break;
        }
        let Ok(data) = segment.places(first.0.at, length) else { break };
        let base = places.data.len();
        places.data.extend(data);
        for (one, weight) in &rest[..count] {
            let from = base + (one.at - first.0.at) as usize;
            places.lists.push((from, from + one.length as usize, *weight));
        }
        rest = &rest[count..];
    }
    places
}

/// All words of a part that one typed word stands for.
fn spellings(segment: &Segment, word: &str, exact: bool) -> Vec<(Found, f32)> {
    let letters = word.chars().count();
    // Chinese has whole words in one or two letters, and each is a word of its own here
    if exact || letters < 3 {
        return segment.exact(word).map(|f| (f, 1.0)).into_iter().collect();
    }
    let mut all = Vec::new();
    segment.beginning(word, |w, f| {
        // "car" means "cars" more than "carpenter"
        let more = (w.len() - word.len()) as f32;
        all.push((f, if more == 0.0 { 1.0 } else { 0.75 / (1.0 + more * 0.12) }));
    });
    if letters >= 4 {
        segment.inside(word, |_, f| all.push((f, 0.2)));
    }
    all
}

fn places(segment: &Segment, term: &Term) -> Places {
    let last = term.words.len() - 1;
    let word = |i: usize| read(segment, spellings(segment, &term.words[i], term.exact || i < last));
    if last == 0 {
        return word(0);
    }
    // a phrase: where the first word is, then only where the next one follows
    let mut starts: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
    for i in 0..=last {
        let next = word(i);
        let mut found: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
        for (from, to, _) in &next.lists {
            for entry in Entries::new(&next.data[*from..*to]) {
                if i == 0 {
                    found.insert(entry.document, entry.places().collect());
                } else if let Some(before) = starts.get(&entry.document) {
                    let follows = |p: u32| p.checked_sub(i as u32).filter(|s| before.binary_search(s).is_ok());
                    let mut fit = entry.places().filter_map(follows).peekable();
                    if fit.peek().is_some() {
                        found.entry(entry.document).or_default().extend(fit);
                    }
                }
            }
        }
        // several spellings of the last word come one after the other
        found.values_mut().for_each(|p| p.sort_unstable());
        starts = found;
        if starts.is_empty() {
            break;
        }
    }
    let mut documents: Vec<_> = starts.into_iter().collect();
    documents.sort_unstable_by_key(|d| d.0);
    let (mut data, mut before) = (Vec::new(), 0);
    for (document, places) in documents {
        let (mut list, mut at) = (Vec::new(), 0);
        for place in &places {
            crate::bytes::put(&mut list, (place - at).into());
            at = *place;
        }
        put_entry(&mut data, document - before, places.len() as u32, &list);
        before = document;
    }
    let lists = if data.is_empty() { vec![] } else { vec![(0, data.len(), 1.0)] };
    Places { data, lists, long: last as u32 + 1 }
}

/// How many letters must be changed, added, left out or swapped to make one word of the other. More than `most` is None.
fn distance(a: &[char], b: &[char], most: usize) -> Option<usize> {
    if a.len().abs_diff(b.len()) > most {
        return None;
    }
    let mut rows = [vec![0; b.len() + 1], (0..=b.len()).collect::<Vec<_>>(), vec![0; b.len() + 1]];
    for i in 1..=a.len() {
        let [before, last, row] = &mut rows;
        row[0] = i;
        let mut best = i;
        for j in 1..=b.len() {
            let same = usize::from(a[i - 1] != b[j - 1]);
            row[j] = (last[j - 1] + same).min(last[j] + 1).min(row[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                row[j] = row[j].min(before[j - 2] + 1);
            }
            best = best.min(row[j]);
        }
        if best > most {
            return None;
        }
        rows.rotate_left(1);
    }
    Some(rows[1][b.len()]).filter(|d| *d <= most)
}

/// The word in the index that is written most like this one.
fn nearest(index: &Index, word: &str) -> Option<String> {
    let letters: Vec<char> = word.chars().collect();
    if letters.len() < 4 || word.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    let most = if letters.len() < 8 { 1 } else { 2 };
    let best = |segment: &Segment| {
        let mut other: Vec<char> = Vec::new();
        let near = segment.words().filter_map(|(w, found)| {
            // a letter takes four bytes at most
            if w.len() + most < letters.len() || w.len() > (letters.len() + most) * 4 {
                return None;
            }
            let w = std::str::from_utf8(w).ok()?;
            other.clear();
            other.extend(w.chars());
            Some((distance(&letters, &other, most)?, std::cmp::Reverse(found.length), w))
        });
        near.min().map(|(d, l, w)| (d, l, w.to_string()))
    };
    index.segments.par_iter().filter_map(best).min().map(|b| b.2)
}

pub fn search(index: &Index, terms: &[Term]) -> Results {
    if !terms.iter().any(|t| !t.not) {
        return Results::default();
    }
    let mut terms = terms.to_vec();
    let find = |terms: &[Term]| -> Vec<Part> {
        let part = |s: &Segment| Part { terms: terms.par_iter().map(|t| places(s, t)).collect() };
        index.segments.par_iter().map(part).collect()
    };
    let mut parts = find(&terms);
    // a word that is nowhere may be a slip of the finger
    let mut instead = Vec::new();
    for (i, term) in terms.iter_mut().enumerate() {
        if term.not || term.exact || term.words.len() > 1 || parts.iter().any(|p| !p.terms[i].lists.is_empty()) {
            continue;
        }
        if let Some(near) = nearest(index, &term.words[0]) {
            instead.push((std::mem::replace(&mut term.words[0], near.clone()), near));
        }
    }
    if !instead.is_empty() {
        parts = find(&terms);
    }
    let documents = index.list.docs.len().max(1) as f32;
    let words: u64 = index.segments.iter().flat_map(|s| &s.documents).map(|d| u64::from(d.1)).sum();
    let average = (words as f32 / documents).max(1.0);
    let one = |(segment, part): (usize, &Part)| score(index, segment, part, &terms, average);
    let scored: Vec<_> = parts.par_iter().enumerate().map(one).collect();
    // a word that is in few documents says more than one that is in all
    let mut rarity = vec![0f32; terms.len()];
    for (_, counts) in &scored {
        rarity.iter_mut().zip(counts).for_each(|(r, c)| *r += *c as f32);
    }
    rarity.iter_mut().for_each(|r| *r = (1.0 + (documents - *r + 0.5).max(0.0) / (*r + 0.5)).ln() + 0.1);
    let mut found: Vec<Match> = Vec::new();
    for (segment, (matches, _)) in scored.into_iter().enumerate() {
        for (number, count, weights) in matches {
            let score = weights.iter().zip(&rarity).map(|(w, r)| w * r).sum();
            let doc = index.docs[segment][number as usize];
            found.push(Match { segment: segment as u32, number, doc, count, score });
        }
    }
    let order = |a: &Match, b: &Match| b.score.total_cmp(&a.score).then(a.doc.cmp(&b.doc));
    found.par_sort_unstable_by(order);
    let places = found.iter().map(|m| u64::from(m.count)).sum();
    let mut results = Results { documents: found, places, parts, instead };
    // words that stand close together belong together; it takes longer to see, so only for the best
    if terms.iter().filter(|t| !t.not).count() > 1 {
        let best = results.documents.len().min(200);
        let hits = results.hits(&results.documents[..best]);
        for (one, hits) in results.documents[..best].iter_mut().zip(hits) {
            let span = closest(&hits, terms.iter().filter(|t| !t.not).count());
            one.score *= 1.0 + 0.8 / (1.0 + span as f32 * 0.1);
        }
        results.documents[..best].sort_by(order);
    }
    results
}

/// (number, places, how much each term counts)
type Scored = (u32, u32, Vec<f32>);

fn score(index: &Index, segment: usize, part: &Part, terms: &[Term], average: f32) -> (Vec<Scored>, Vec<u32>) {
    let docs = &index.docs[segment];
    let mut seen = vec![0u32; docs.len()];
    let (mut wanted, mut counts) = (0, vec![0u32; terms.len()]);
    let mut weights: Vec<Vec<f32>> = Vec::with_capacity(terms.len());
    let mut places = vec![0u32; docs.len()];
    for (i, (term, found)) in terms.iter().zip(&part.terms).enumerate() {
        let mut weight = vec![0f32; if term.not { 0 } else { docs.len() }];
        for (from, to, good) in &found.lists {
            for entry in Entries::new(&found.data[*from..*to]) {
                let number = entry.document as usize;
                let Some(doc) = docs.get(number).filter(|d| **d != GONE) else { continue };
                if term.not {
                    seen[number] = GONE;
                    continue;
                }
                // in the file's name
                let name = &index.list.docs[*doc as usize].path;
                let short = name.len() - name.rfind('\\').map_or(0, |i| i + 1);
                let named = entry.first() < (short as u32).min(64) && {
                    let mut count = 0;
                    words::each(&name[name.len() - short..], |_, _, _| {
                        count += 1;
                        true
                    });
                    entry.first() < count
                };
                weight[number] += entry.count as f32 * good + if named { 6.0 * good } else { 0.0 };
                places[number] = places[number].saturating_add(entry.count);
            }
        }
        if !term.not {
            for (seen, _) in seen.iter_mut().zip(&weight).filter(|(s, w)| **s == wanted && **w > 0.0) {
                *seen += 1;
                counts[i] += 1;
            }
            wanted += 1;
        }
        weights.push(weight);
    }
    let all = seen.iter().enumerate().filter(|(_, s)| **s == wanted);
    let matches = all.map(|(number, _)| {
        let long = segment_words(index, segment, number) / average;
        let calm = |w: f32| w * 2.2 / (w + 1.2 * (0.35 + 0.65 * long));
        let weights = weights.iter().map(|w| w.get(number).map_or(0.0, |w| calm(*w))).collect();
        (number as u32, places[number], weights)
    });
    (matches.collect(), counts)
}

fn segment_words(index: &Index, segment: usize, number: usize) -> f32 {
    index.segments[segment].documents[number].1 as f32
}

/// How many words lie between the closest places of all terms.
fn closest(hits: &[Hit], terms: usize) -> u32 {
    let mut last: Vec<(u32, u32)> = Vec::new();
    let mut best = u32::MAX;
    for hit in hits {
        last.retain(|l| l.0 != hit.term);
        last.push((hit.term, hit.at));
        if last.len() == terms {
            best = best.min(hit.at - last[0].1);
        }
    }
    best
}

impl Results {
    /// Where the words are in some of the documents, in order.
    pub fn hits(&self, documents: &[Match]) -> Vec<Vec<Hit>> {
        let mut all = vec![Vec::new(); documents.len()];
        for (segment, part) in self.parts.iter().enumerate() {
            let mine = documents.iter().enumerate().filter(|m| m.1.segment as usize == segment);
            let mine: FxHashMap<u32, usize> = mine.map(|(i, m)| (m.number, i)).collect();
            if mine.is_empty() {
                continue;
            }
            for (term, found) in part.terms.iter().enumerate() {
                for (from, to, _) in &found.lists {
                    for entry in Entries::new(&found.data[*from..*to]) {
                        if let Some(i) = mine.get(&entry.document) {
                            let hit = |at| Hit { at, long: found.long, term: term as u32 };
                            all[*i].extend(entry.places().map(hit));
                        }
                    }
                }
            }
        }
        all.iter_mut().for_each(|hits| {
            hits.sort_unstable_by_key(|h| (h.at, h.term));
            hits.dedup_by_key(|h| h.at);
        });
        all
    }

    pub fn memory(&self) -> usize {
        self.parts.iter().flat_map(|p| &p.terms).map(|t| t.data.len() + t.lists.len() * 24).sum::<usize>()
            + self.documents.len() * size_of::<Match>()
    }
}

/// A line of text around some found words.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snippet {
    pub text: String,
    /// The found words in it.
    pub marks: Vec<(usize, usize)>,
    /// The page or slide, from 1. 0 if there are none, or if it is the file's name.
    pub part: u32,
    pub in_name: bool,
}

/// Reads the text around the places in one document.
pub struct Reader<'a> {
    segment: &'a Segment,
    document: Document,
    words: u32,
    parts: Parts,
    block: Block,
}

impl<'a> Reader<'a> {
    pub fn new(index: &'a Index, one: &Match) -> Option<Reader<'a>> {
        let segment = index.segments.get(one.segment as usize)?;
        Some(Reader {
            segment,
            document: segment.document(one.number).ok()?,
            words: segment.documents.get(one.number as usize)?.1,
            parts: index.list.docs.get(one.doc as usize)?.parts,
            block: Block::default(),
        })
    }

    /// The places in groups of those that are shown together.
    pub fn groups(&self, hits: &[Hit]) -> Vec<(usize, usize)> {
        let part = |h: &Hit| self.document.pages.partition_point(|p| *p <= h.at);
        let mut groups: Vec<(usize, usize)> = Vec::new();
        for (i, hit) in hits.iter().enumerate() {
            match groups.last_mut() {
                Some((from, to))
                    if hit.at - hits[*to - 1].at <= NEAR
                        && hit.at - hits[*from].at <= NEAR * 2
                        && part(hit) == part(&hits[*from]) =>
                {
                    *to = i + 1
                }
                _ => groups.push((i, i + 1)),
            }
        }
        groups
    }

    /// The group that says the most: the most different words, not in the name if it can be.
    pub fn best(&self, hits: &[Hit]) -> Option<(usize, usize)> {
        let name = self.document.pages.first().copied().unwrap_or(0);
        self.groups(hits).into_iter().take(5000).max_by_key(|(from, to)| {
            let mut terms: Vec<u32> = hits[*from..*to].iter().map(|h| h.term).collect();
            terms.sort_unstable();
            terms.dedup();
            (hits[*from].at >= name, terms.len(), std::cmp::Reverse(*from))
        })
    }

    pub fn snippet(&mut self, hits: &[Hit]) -> Option<Snippet> {
        use crate::segment::STEP;
        let (first, last) = (hits.first()?, hits.last()?);
        let pages = &self.document.pages;
        let page = pages.partition_point(|p| *p <= first.at);
        // it stays on its page
        let begin = page.checked_sub(1).map_or(0, |p| pages[p]);
        let end = pages.get(page).copied().unwrap_or(self.words);
        let from = first.at.saturating_sub(AROUND).max(begin);
        let to = last.at.saturating_add(last.long + AROUND).min(end);
        let mark = from / STEP;
        let start = *self.document.marks.get(mark as usize)? as usize;
        // to the mark after the last word, or to the end
        let stop = self.document.marks.get((to / STEP + 1) as usize).map_or(usize::MAX, |m| *m as usize);
        let text = self.segment.text_with(&self.document, start, stop.saturating_sub(start), &mut self.block).ok()?;
        let (mut at, mut span, mut marks) = (mark * STEP, None::<(usize, usize)>, Vec::new());
        let mut next = hits.iter().peekable();
        let mut open: Option<(usize, u32)> = None;
        words::each(&text, |_, a, b| {
            if at >= from {
                span = Some((span.map_or(a, |s| s.0), b));
                if let Some(hit) = next.next_if(|h| h.at <= at) {
                    let start = open.map_or(a, |o| o.0);
                    open = Some((start, hit.at + hit.long));
                }
                if let Some((start, until)) = open
                    && at + 1 >= until
                {
                    marks.push((start, b));
                    open = None;
                }
            }
            at += 1;
            at < to
        });
        let (mut a, mut b) = span?;
        // with what belongs to the words at both ends
        if to == end {
            b += text[b..].find('\n').unwrap_or(text.len() - b).min(3);
            b = text.floor_char_boundary(b);
        }
        while let Some(c) = text[..a].chars().next_back().filter(|c| !c.is_whitespace() && !c.is_alphanumeric()) {
            a -= c.len_utf8();
        }
        let line = |i: usize| i - a;
        let marks = marks.into_iter().map(|(x, y)| (line(x), line(y))).collect();
        // a line end is as long as a space, so the marks stay right
        let text = text[a..b].replace(['\n', '\t'], " ");
        let numbered = self.parts != Parts::None && page > 0;
        Some(Snippet { text, marks, part: if numbered { page as u32 } else { 0 }, in_name: page == 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{Doc, List, Part as Entry};
    use crate::segment::{Ready, Writer};

    fn index(name: &str, texts: &[(&str, &str)]) -> (std::path::PathBuf, Index) {
        let place = std::env::temp_dir().join(format!("fast-documents-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&place).unwrap();
        let mut list = List { folder: "C:\\x".into(), next: 9, ..List::default() };
        // in two parts, as it happens
        for (id, half) in texts.chunks(texts.len().div_ceil(2)).enumerate() {
            let mut writer = Writer::new(&List::part_path(&place, id as u32)).unwrap();
            for (name, text) in half {
                let start = name.len() + 1;
                let starts: Vec<usize> =
                    std::iter::once(start).chain(text.match_indices('\u{C}').map(|m| m.0 + start)).collect();
                let number =
                    writer.add(Ready::new(&format!("{name}\n{}", text.replace('\u{C}', "\n")), &starts)).unwrap();
                let parts = if starts.len() > 1 { Parts::Pages } else { Parts::None };
                list.docs.push(Doc {
                    path: (*name).into(),
                    size: 1,
                    modified: 1,
                    segment: id as u32,
                    number,
                    parts,
                    problem: None,
                });
            }
            list.parts.push(Entry { id: id as u32, documents: half.len() as u32, size: 1 });
            writer.finish().unwrap();
        }
        list.save(&place).unwrap();
        let index = Index::open(&place).unwrap();
        (place, index)
    }

    #[test]
    fn what_is_typed() {
        let term =
            |words: &[&str], not, exact| Term { words: words.iter().map(|w| w.to_string()).collect(), not, exact };
        assert_eq!(
            parse("Red e-mail \"Big  Café\" -blue -\"a b\" red - \"open end"),
            [
                term(&["red"], false, false),
                term(&["e", "mail"], false, false),
                term(&["big", "cafe"], false, true),
                term(&["blue"], true, false),
                term(&["a", "b"], true, true),
                term(&["open", "end"], false, true),
            ]
        );
        assert!(parse(" - \" ").is_empty());
    }

    #[test]
    fn spelling() {
        let d = |a: &str, b: &str| distance(&a.chars().collect::<Vec<_>>(), &b.chars().collect::<Vec<_>>(), 2);
        assert_eq!((d("invocie", "invoice"), d("house", "hose"), d("house", "house")), (Some(1), Some(1), Some(0)));
        assert_eq!((d("abc", "xyz"), d("abcd", "abcdefg"), d("kitten", "sittin")), (None, None, Some(2)));
    }

    #[test]
    fn searching() {
        let long =
            format!("start {}needle here\u{C}second page needle and hay {}", "hay ".repeat(700), "straw ".repeat(300));
        let texts = [
            ("contract.pdf", "The red car was sold. A carpenter saw it."),
            ("a\\invoice 2024.docx", "Invoice for the car, in red ink. Red paint."),
            ("notes.txt", "blue car only"),
            ("long.pdf", &long),
            ("other.txt", "an old scar, nothing of the invoice"),
        ];
        let (place, index) = index("search", &texts);
        let names = |text: &str| -> Vec<&str> {
            let results = search(&index, &parse(text));
            results.documents.iter().map(|m| index.list.docs[m.doc as usize].name()).collect()
        };
        let sorted = |text: &str| {
            let mut all = names(text);
            all.sort();
            all
        };
        assert_eq!(names("invoice"), ["invoice 2024.docx", "other.txt"], "the name counts more");
        assert_eq!(names("\"red car\""), ["contract.pdf"]);
        assert_eq!(sorted("red car"), ["contract.pdf", "invoice 2024.docx"]);
        assert_eq!(names("red car")[0], "contract.pdf", "together is better");
        assert_eq!(sorted("car -red"), ["notes.txt"]);
        assert_eq!(sorted("\"car\""), ["contract.pdf", "invoice 2024.docx", "notes.txt"]);
        assert_eq!(sorted("carp"), ["contract.pdf"]);
        assert_eq!(names("arpen"), ["contract.pdf"], "inside a word");
        assert!(names("missing").is_empty() && names("-red").is_empty() && names("").is_empty());
        assert_eq!(names("2024"), ["invoice 2024.docx"]);
        let results = search(&index, &parse("carpneter"));
        assert_eq!(results.instead, [("carpneter".to_string(), "carpenter".to_string())]);
        assert_eq!(results.documents.len(), 1);

        // the places and their pages
        let results = search(&index, &parse("needle"));
        assert_eq!((results.documents.len(), results.places), (1, 2));
        let hits = &results.hits(&results.documents)[0];
        let mut reader = Reader::new(&index, &results.documents[0]).unwrap();
        let groups = reader.groups(hits);
        assert_eq!(groups, [(0, 1), (1, 2)], "never over the end of a page");
        let one = reader.snippet(&hits[..1]).unwrap();
        assert_eq!((&one.text[one.marks[0].0..one.marks[0].1], one.part), ("needle", 1));
        assert!(one.text.ends_with("hay needle here"), "{}", one.text);
        let two = reader.snippet(&hits[1..]).unwrap();
        assert!(two.text.starts_with("second page needle and hay straw") && two.part == 2, "{}", two.text);
        // a phrase is one mark
        let results = search(&index, &parse("\"red car was\""));
        let hits = &results.hits(&results.documents)[0];
        let mut reader = Reader::new(&index, &results.documents[0]).unwrap();
        let one = reader.snippet(hits).unwrap();
        assert_eq!((&one.text[..], &one.marks[..]), ("The red car was sold. A carpenter saw it.", &[(4, 15)][..]));
        let results = search(&index, &parse("contract"));
        let mut reader = Reader::new(&index, &results.documents[0]).unwrap();
        let name = reader.snippet(&results.hits(&results.documents)[0]).unwrap();
        assert!(name.in_name && name.text.starts_with("contract.pdf"), "{name:?}");
        drop(index);
        std::fs::remove_dir_all(&place).unwrap();
    }
}
