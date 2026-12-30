//! Searches keys, names and texts, on as many threads as the processor has.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

use fast_common::hive::{self, MACHINE, Place, USER};

use crate::data;

/// More than this nobody reads.
pub const MOST: usize = 5000;

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub place: Place,
    /// The value it is in, and what that says. None if it is the key's own name.
    pub value: Option<(String, String)>,
}

#[derive(Default)]
pub struct Progress {
    pub stop: AtomicBool,
    pub keys: AtomicUsize,
    pub found: AtomicUsize,
}

/// Where a search of everything begins. HKEY_CLASSES_ROOT and most of HKEY_USERS show the same once more.
pub fn everywhere() -> Vec<Place> {
    vec![Place::new(USER, ""), Place::new(MACHINE, "")]
}

/// Links are left out below, but these two lead to what nobody would find otherwise.
fn follows(place: &Place) -> bool {
    let is = |root: usize, path: &str| place.root == root && place.path.eq_ignore_ascii_case(path);
    is(MACHINE, "SYSTEM\\CurrentControlSet") || is(USER, "Software\\Classes")
}

/// The same as CurrentControlSet, once more.
fn double(place: &Place) -> bool {
    place.root == MACHINE && place.path.to_ascii_uppercase().starts_with("SYSTEM\\CONTROLSET0")
}

/// `wanted` in any case. `tell` gets what was found, some at a time, from several threads.
pub fn find(start: &[Place], wanted: &str, progress: &Progress, tell: &(dyn Fn(Vec<Found>) + Sync)) {
    let wanted = wanted.to_lowercase();
    let look = |place: &Place, values: &[hive::Value], out: &mut Vec<Found>| {
        progress.keys.fetch_add(1, Relaxed);
        if !place.path.is_empty() && place.name().to_lowercase().contains(&wanted) {
            out.push(Found { place: place.clone(), value: None });
        }
        for value in values {
            if value.name.to_lowercase().contains(&wanted) || data::contains(value, &wanted) {
                out.push(Found { place: place.clone(), value: Some((value.name.clone(), data::shown(value))) });
            }
        }
    };
    let send = |found: &mut Vec<Found>| {
        if !found.is_empty() {
            if progress.found.fetch_add(found.len(), Relaxed) + found.len() >= MOST {
                progress.stop.store(true, Relaxed);
            }
            tell(std::mem::take(found));
        }
    };
    // the first steps down one by one: what is below them is then enough work for every thread
    let (mut jobs, mut out) = (start.to_vec(), Vec::new());
    for _ in 0..3 {
        let mut next = Vec::new();
        for place in jobs {
            if progress.stop.load(Relaxed) {
                return;
            }
            let Ok((keys, values)) = hive::read(&place) else { continue };
            look(&place, &values, &mut out);
            let below = keys.iter().map(|k| place.join(k));
            next.extend(below.filter(|p| !double(p) && (follows(p) || !hive::leads_away(p))));
        }
        send(&mut out);
        jobs = next;
    }
    let (next, jobs) = (AtomicUsize::new(0), &jobs);
    let telling = Mutex::new(());
    let threads = std::thread::available_parallelism().map_or(4, usize::from).min(16);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let mut out = Vec::new();
                while let Some(place) = jobs.get(next.fetch_add(1, Relaxed)) {
                    hive::walk(place, &progress.stop, &mut |p, v| look(p, v, &mut out));
                    if !out.is_empty() {
                        let _one = telling.lock();
                        send(&mut out);
                    }
                    if progress.stop.load(Relaxed) {
                        return;
                    }
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use fast_common::hive::{Tree, Value, text_data};

    #[test]
    fn it_finds() {
        let place = Place::new(USER, &format!("Software\\Akulav\\Test find {}", std::process::id()));
        let _ = hive::delete_key(&place);
        let word = "Qzqx";
        let value = |name: &str, text: &str| Value { name: name.into(), kind: 1, data: text_data(text) };
        let deep = |tree| Tree { values: vec![], keys: vec![("a".into(), tree)] };
        let last = Tree {
            values: vec![value("x", &format!("in a {word} text")), value(word, ""), value("n", "")],
            keys: vec![],
        };
        let tree = deep(deep(deep(deep(Tree { values: vec![], keys: vec![(format!("the{word}key"), last)] }))));
        hive::write_tree(&place, &tree).unwrap();
        let found = Mutex::new(Vec::new());
        find(std::slice::from_ref(&place), "qzQX", &Progress::default(), &|f| found.lock().unwrap().extend(f));
        let found = found.into_inner().unwrap();
        let mut names: Vec<_> = found.iter().map(|f| f.value.as_ref().map(|v| v.0.clone())).collect();
        names.sort();
        assert_eq!(names, [None, Some(word.into()), Some("x".into())]);
        hive::delete_key(&place).unwrap();
    }

    /// `cargo test --release -p fast-registry -- --ignored --nocapture`
    #[test]
    #[ignore = "measures"]
    fn how_long_everything_takes() {
        let (progress, start) = (Progress::default(), std::time::Instant::now());
        find(&everywhere(), "nobody has written this", &progress, &|_| {});
        println!("{} keys in {:?}", progress.keys.load(Relaxed), start.elapsed());
    }
}
