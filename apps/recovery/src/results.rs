//! What was found: the list as it is filtered and sorted, and what is ticked.

use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use fast_recovery::carve::Confidence;
use fast_recovery::kinds::Category;
use fast_recovery::scan::{Hit, HitId, Session, flags};

/// The list is made in pieces of this many files, so that the search can add to it in between.
const PIECE: usize = 20_000;

/// How much of a file is likely still there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Condition {
    Good,
    Fair,
    Poor,
    Damaged,
}

impl Condition {
    pub fn of(hit: &Hit) -> Self {
        match hit.confidence {
            _ if hit.has(flags::TRUNCATED | flags::BAD_SECTORS) => Condition::Damaged,
            Confidence::High => Condition::Good,
            Confidence::Medium => Condition::Fair,
            Confidence::Low => Condition::Poor,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Condition::Good => "Good",
            Condition::Fair => "Fair",
            Condition::Poor => "Poor",
            Condition::Damaged => "Damaged",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Column {
    Name,
    Folder,
    Condition,
    Size,
}

/// Which files are listed, and in which order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub kind: Option<Category>,
    pub words: String,
    /// Not those that are likely broken.
    pub sound: bool,
    /// None: as they lie on the disk.
    pub sort: Option<Column>,
    pub down: bool,
}

#[derive(Debug, Default)]
pub struct List {
    /// Which question it answers.
    pub number: u64,
    pub rows: Vec<HitId>,
    /// For each kind, whatever is listed.
    pub counts: [u64; 6],
}

/// Makes the list. None if `newest` moved on from `number` meanwhile: nobody wants it anymore.
pub fn list(session: &RwLock<Session>, view: &View, number: u64, newest: &AtomicU64) -> Option<List> {
    enum Key {
        Text(String),
        Number(u64),
    }
    let mut found = List { number, ..Default::default() };
    let mut keys: Vec<(Key, HitId)> = Vec::new();
    let words: Vec<String> =
        view.words.to_lowercase().replace('\\', "/").split_whitespace().map(String::from).collect();
    let mut at = 0;
    loop {
        if newest.load(Relaxed) != number {
            return None;
        }
        let session = session.read().unwrap();
        let end = (at + PIECE).min(session.hits.len());
        for (id, hit) in session.hits.iter().enumerate().take(end).skip(at) {
            let kind = hit.kind().category;
            found.counts[kind.index()] += 1;
            if view.kind.is_some_and(|k| k != kind) || view.sound && Condition::of(hit) > Condition::Fair {
                continue;
            }
            let folder = || session.extra(hit).and_then(|e| e.path.as_deref()).unwrap_or_default().to_lowercase();
            if !words.is_empty() {
                let (name, folder) = (session.display_name(hit).to_lowercase(), folder());
                if !words.iter().all(|w| name.contains(w) || folder.contains(w)) {
                    continue;
                }
            }
            let key = match view.sort {
                None => Key::Number(hit.offset),
                Some(Column::Size) => Key::Number(hit.len),
                Some(Column::Condition) => Key::Number(Condition::of(hit) as u64),
                Some(Column::Name) => Key::Text(session.display_name(hit).to_lowercase()),
                Some(Column::Folder) => Key::Text(folder()),
            };
            keys.push((key, id as HitId));
        }
        at = end;
        if end == session.hits.len() {
            break;
        }
    }
    // those that are the same stay in the order they were found
    keys.sort_by(|(a, _), (b, _)| {
        let order = match (a, b) {
            (Key::Text(a), Key::Text(b)) => a.cmp(b),
            (Key::Number(a), Key::Number(b)) => a.cmp(b),
            _ => std::cmp::Ordering::Equal,
        };
        if view.down { order.reverse() } else { order }
    });
    found.rows = keys.into_iter().map(|k| k.1).collect();
    Some(found)
}

/// The files that will be brought back.
#[derive(Debug, Default)]
pub struct Ticks {
    on: Vec<bool>,
    pub count: usize,
    pub bytes: u64,
}

impl Ticks {
    pub fn has(&self, id: HitId) -> bool {
        self.on.get(id as usize).copied().unwrap_or(false)
    }

    pub fn set(&mut self, session: &Session, id: HitId, on: bool) {
        let at = id as usize;
        let Some(hit) = session.hits.get(at) else { return };
        if self.on.len() <= at {
            self.on.resize(session.hits.len(), false);
        }
        if std::mem::replace(&mut self.on[at], on) != on {
            if on {
                (self.count, self.bytes) = (self.count + 1, self.bytes + hit.len);
            } else {
                (self.count, self.bytes) = (self.count - 1, self.bytes - hit.len);
            }
        }
    }

    pub fn all(&self) -> Vec<HitId> {
        (0..self.on.len()).filter(|i| self.on[*i]).map(|i| i as HitId).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fast_recovery::device::image_device;
    use fast_recovery::kinds;
    use fast_recovery::scan::{HitExtra, ScanMode, SourceSpec};

    fn session() -> Session {
        let device = image_device(&std::env::current_exe().unwrap()).unwrap();
        let mut session = Session::new("x".into(), SourceSpec { device, range: None }, ScanMode::Full);
        let files = [("b.jpg", "trip", 300, 0), ("a.txt", "", 100, flags::TRUNCATED), ("C.jpg", "Trip/two", 200, 0)];
        for (i, (name, path, len, flags)) in files.into_iter().enumerate() {
            session.extras.push(HitExtra { name: Some(name.into()), path: Some(path.into()), ..Default::default() });
            let kind = kinds::lookup(name.rsplit('.').next().unwrap());
            let (offset, confidence) = (900 - i as u64, Confidence::High);
            session.hits.push(Hit { offset, len, extra: i as u32, kind, sig: 0, confidence, flags });
        }
        session
    }

    #[test]
    fn lists() {
        let (session, newest) = (RwLock::new(session()), AtomicU64::new(1));
        let rows = |view: View| list(&session, &view, 1, &newest).unwrap().rows;
        assert_eq!(rows(View::default()), [2, 1, 0]);
        assert_eq!(rows(View { sort: Some(Column::Name), ..Default::default() }), [1, 0, 2]);
        assert_eq!(rows(View { sort: Some(Column::Size), down: true, ..Default::default() }), [0, 2, 1]);
        assert_eq!(rows(View { words: "TRIP jpg".into(), ..Default::default() }), [2, 0]);
        assert_eq!(rows(View { sound: true, ..Default::default() }), [2, 0]);
        assert_eq!(rows(View { kind: Some(Category::Documents), ..Default::default() }), [1]);
        let counts =
            list(&session, &View { words: "nothing".into(), ..Default::default() }, 1, &newest).unwrap().counts;
        assert_eq!((counts[Category::Images.index()], counts[Category::Documents.index()]), (2, 1));
        assert!(list(&session, &View::default(), 0, &newest).is_none(), "an older question");
    }

    #[test]
    fn ticks() {
        let (session, mut ticks) = (session(), Ticks::default());
        ticks.set(&session, 0, true);
        ticks.set(&session, 0, true);
        ticks.set(&session, 2, true);
        assert_eq!((ticks.count, ticks.bytes, ticks.all()), (2, 500, vec![0, 2]));
        ticks.set(&session, 0, false);
        ticks.set(&session, 99, true); // not there
        assert_eq!((ticks.count, ticks.bytes, ticks.has(0), ticks.has(2)), (1, 200, false, true));
    }
}
