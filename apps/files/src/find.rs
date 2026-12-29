//! Searching: the search service answers at once. Without it the folder is looked through file by file.

use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use fast_common::query::{Candidate, Query, fold};
use fast_common::search::{self, Client, Reply, Request, Sort};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT};

use crate::archive;
use crate::listing::{Column, HIDDEN, Item};

/// More than anyone scrolls through.
pub const MOST: usize = 5000;

pub struct Question {
    /// Counts up, so that late answers are noticed.
    pub number: u64,
    pub query: String,
    /// Only below this folder.
    pub folder: Option<PathBuf>,
    /// None: the best match first.
    pub sort: Option<(Column, bool)>,
    pub hidden: bool,
}

pub struct Answer {
    pub number: u64,
    pub items: Vec<Item>,
    pub total: u64,
    /// Still looking: another answer with more follows.
    pub more: bool,
    /// The service answered.
    pub instant: bool,
}

/// A thread that answers the newest question and forgets older ones.
pub struct Finder {
    ask: Sender<Question>,
}

impl Finder {
    pub fn new(answer: impl Fn(Answer) + Send + 'static) -> Self {
        let (ask, questions) = channel();
        std::thread::spawn(move || {
            let mut client = None;
            let mut waiting: Option<Question> = None;
            while let Some(question) = waiting.take().or_else(|| questions.recv().ok()) {
                let question = questions.try_iter().last().unwrap_or(question);
                if let Some(found) = in_archive(&question) {
                    answer(found);
                    continue;
                }
                match by_service(&mut client, &question) {
                    Some(found) => answer(found),
                    None => waiting = by_hand(&question, &questions, &answer),
                }
            }
        });
        Finder { ask }
    }

    pub fn ask(&self, question: Question) {
        let _ = self.ask.send(question);
    }
}

/// What an archive has of it, if the folder is in one. Everything is in memory: no slower than the service.
fn in_archive(q: &Question) -> Option<Answer> {
    let (path, inside) = archive::split(q.folder.as_deref()?)?;
    let query = Query::parse(&q.query);
    let items = archive::open(&path).map(|a| a.below(&inside)).unwrap_or_default();
    let mut found: Vec<(u32, Item)> = Vec::new();
    for item in items.into_iter().filter(|i| q.hidden || i.attributes & HIDDEN == 0) {
        let name = fold(&item.name);
        let candidate =
            Candidate { name: &name, folder: item.folder, size: item.size.unwrap_or(0), modified: item.modified };
        if query.matches(&candidate, || Some(fold(&item.path().to_string_lossy()))) {
            found.push((query.rank(&name), item));
        }
    }
    found.sort_by_key(|f| f.0);
    let total = found.len() as u64;
    let mut items: Vec<Item> = found.into_iter().map(|f| f.1).collect();
    if let Some((by, descending)) = q.sort {
        crate::listing::sort(&mut items, by, descending);
    }
    items.truncate(MOST);
    Some(Answer { number: q.number, items, total, more: false, instant: true })
}

fn split(path: &str) -> (PathBuf, String) {
    let (folder, name) = path.rsplit_once('\\').unwrap_or(("", path));
    // "C:" alone would be wherever the program is on that drive
    (PathBuf::from(if folder.ends_with(':') { format!("{folder}\\") } else { folder.into() }), name.into())
}

fn by_service(client: &mut Option<Client>, q: &Question) -> Option<Answer> {
    let (sort, descending) = match q.sort {
        None => (Sort::Rank, false),
        Some((Column::Name | Column::Kind, d)) => (Sort::Name, d),
        Some((Column::Modified, d)) => (Sort::Modified, d),
        Some((Column::Size, d)) => (Sort::Size, d),
    };
    let folder = q.folder.as_ref().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let request = Request::Search { query: q.query.clone(), folder, sort, descending, limit: MOST as u32 };
    // the service may have been restarted since the last question: try a second time with a new connection
    for _ in 0..2 {
        if client.is_none() {
            *client = Client::connect().ok();
        }
        match client.as_mut()?.ask(&request) {
            Ok(Reply::Found { total, items }) => {
                if items.is_empty() && !knows(client, q.folder.as_deref()) {
                    return None;
                }
                let items = items.into_iter().map(|i| {
                    let (folder_path, name) = split(&i.path);
                    let size = (!i.folder).then_some(i.size);
                    Item {
                        name,
                        folder_path,
                        folder: i.folder,
                        size,
                        modified: i.modified,
                        attributes: i.attributes,
                        deleted: None,
                    }
                });
                return Some(Answer { number: q.number, items: items.collect(), total, more: false, instant: true });
            }
            Ok(_) => return None,
            // it hangs: the drive is searched without it
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                *client = None;
                return None;
            }
            Err(_) => *client = None,
        }
    }
    None
}

/// Does the service read the drive this folder is on? It leaves out sticks and the network.
fn knows(client: &mut Option<Client>, folder: Option<&Path>) -> bool {
    let Some(Ok(Reply::Status(status))) = client.as_mut().map(|c| c.ask(&Request::Status)) else { return false };
    match folder {
        None => !status.ready.is_empty(),
        Some(folder) => {
            let folder = fold(&folder.to_string_lossy());
            status.ready.iter().any(|d| folder.starts_with(&fold(d)))
        }
    }
}

/// Folder by folder, telling what was found so far now and then. Returns a newer question, if one came.
fn by_hand(q: &Question, questions: &Receiver<Question>, answer: &impl Fn(Answer)) -> Option<Question> {
    let query = Query::parse(&q.query);
    let mut found: Vec<(u32, Item)> = Vec::new();
    let mut said = Instant::now();
    let report = |found: &[(u32, Item)], more| {
        let mut items = found.to_vec();
        match q.sort {
            None => items.sort_by_key(|i| i.0),
            Some((by, descending)) => {
                let mut plain = items.into_iter().map(|i| i.1).collect();
                crate::listing::sort(&mut plain, by, descending);
                items = plain.into_iter().map(|i| (0, i)).collect();
            }
        }
        let (items, total) = (items.into_iter().map(|i| i.1).collect(), found.len() as u64);
        answer(Answer { number: q.number, items, total, more, instant: false });
    };
    // everywhere was asked for, and the service is gone since: the user's own folder then
    let top = q.folder.clone().or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from));
    let mut open: std::collections::VecDeque<PathBuf> = top.into_iter().collect();
    while let Some(folder) = open.pop_front() {
        if let Some(newer) = questions.try_iter().last() {
            return Some(newer);
        }
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            let attributes = meta.file_attributes();
            if attributes & HIDDEN != 0 && !q.hidden {
                continue;
            }
            let is_folder = attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
            let name = entry.file_name().to_string_lossy().into_owned();
            // what is behind a link would be found twice, or for ever
            if is_folder && attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 {
                open.push_back(entry.path());
            }
            let (folded, modified) = (fold(&name), meta.last_write_time());
            let candidate = Candidate { name: &folded, folder: is_folder, size: meta.file_size(), modified };
            if query.matches(&candidate, || Some(fold(&entry.path().to_string_lossy()))) {
                let size = (!is_folder).then(|| meta.file_size());
                let item = Item {
                    name,
                    folder_path: folder.clone(),
                    folder: is_folder,
                    size,
                    modified,
                    attributes,
                    deleted: None,
                };
                found.push((query.rank(&folded), item));
            }
        }
        if found.len() >= MOST {
            break;
        }
        if said.elapsed() > Duration::from_millis(150) {
            report(&found, true);
            said = Instant::now();
        }
    }
    report(&found, false);
    None
}

/// The sizes of the folders in a folder, if the service knows them.
pub fn folder_sizes(folder: &Path) -> Vec<(String, u64)> {
    match search::ask(&Request::Sizes { folder: folder.to_string_lossy().into_owned() }) {
        Ok(Reply::Sizes(sizes)) => sizes,
        _ => Vec::new(),
    }
}

/// Files, folders and bytes in a folder, at once, if the service knows it.
pub fn count(folder: &Path) -> Option<(u64, u64, u64)> {
    match search::ask(&Request::Count { folder: folder.to_string_lossy().into_owned() }) {
        Ok(Reply::Count { files, folders, size }) => Some((files, folders, size)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert_eq!(split("C:\\a\\b.txt"), (PathBuf::from("C:\\a"), "b.txt".to_string()));
        assert_eq!(split("C:\\b.txt"), (PathBuf::from("C:\\"), "b.txt".to_string()));
    }

    #[test]
    fn by_hand_finds_files() {
        let top = std::env::temp_dir().join(format!("fast-files-find-{}", std::process::id()));
        std::fs::create_dir_all(top.join("Deep").join("er")).unwrap();
        std::fs::write(top.join("Deep").join("er").join("Rome.txt"), "1").unwrap();
        std::fs::write(top.join("other.txt"), "1").unwrap();
        let (_send, questions) = channel();
        let answers = std::cell::RefCell::new(Vec::new());
        let q = Question { number: 7, query: "rome".into(), folder: Some(top.clone()), sort: None, hidden: true };
        assert!(by_hand(&q, &questions, &|a| answers.borrow_mut().push(a)).is_none());
        std::fs::remove_dir_all(&top).unwrap();
        let last = answers.borrow_mut().pop().unwrap();
        assert_eq!((last.number, last.total, last.more, last.items[0].name.as_str()), (7, 1, false, "Rome.txt"));
        assert_eq!(last.items[0].folder_path, top.join("Deep").join("er"));
    }
}
