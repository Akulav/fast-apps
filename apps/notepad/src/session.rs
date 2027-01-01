//! What is open, and what isn't in any file yet: written down so that it is there again after the window was closed, the
//! program crashed or the power went. In `%LOCALAPPDATA%\Akulav\Fast Notepad`.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::file::{Encoding, Ends, Stamp};
use crate::text::Text;

const LIST: &str = "tabs";
const TEXT: &str = "text";
/// No more than this is written in a day while one works. What is there when the window closes is always written.
const A_DAY: u64 = 1 << 30;

/// One open document as it is kept.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Tab {
    pub id: u64,
    pub name: String,
    pub path: Option<PathBuf>,
    pub encoding: u32,
    pub ends: u32,
    pub lang: String,
    pub anchor: usize,
    pub head: usize,
    pub line: usize,
    pub stamp: Option<(u64, u64)>,
    /// What it says is in `<id>.text`, as it isn't in its file.
    pub unsaved: bool,
}

/// A text to keep, and the state of the document it is. Without one, what is there already stays.
pub type Kept = Option<(u64, Text)>;

#[derive(Default)]
struct Written {
    /// Counts the orders: one that comes late is not wanted anymore.
    last: u64,
    list: String,
    /// Which state of each document is on the disk.
    states: HashMap<u64, u64>,
}

pub struct Session {
    folder: PathBuf,
    written: Mutex<Written>,
    /// Since when, and how much.
    day: Mutex<(Instant, u64, Instant)>,
    /// Held as long as the program runs: nobody else uses the folder meanwhile.
    _lock: File,
}

pub fn folder() -> Option<PathBuf> {
    // a window that is only looked at in a test has nothing to do with what the user has open
    if fast_common::window::aside().is_some() {
        return Some(std::env::temp_dir().join("Fast Notepad Test"));
    }
    std::env::var_os("LOCALAPPDATA").map(|f| PathBuf::from(f).join("Akulav\\Fast Notepad"))
}

impl Session {
    /// None if another window of the same program has it, or nothing can be written there.
    pub fn open(folder: PathBuf) -> Option<Session> {
        fs::create_dir_all(&folder).ok()?;
        let lock = || File::options().write(true).create(true).truncate(false).share_mode(0).open(folder.join("lock"));
        // the one before may be just about to end
        let lock = (0..20).find_map(|i| {
            if i > 0 {
                std::thread::sleep(Duration::from_millis(25));
            }
            lock().ok()
        })?;
        let now = Instant::now();
        Some(Session { folder, written: Default::default(), day: Mutex::new((now, 0, now)), _lock: lock })
    }

    fn text_file(&self, id: u64) -> PathBuf {
        self.folder.join(format!("{id}.{TEXT}"))
    }

    /// The texts that are there.
    fn texts(&self) -> Vec<u64> {
        let files = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        let id = |file: fs::DirEntry| {
            let path = file.path();
            (path.extension()? == TEXT).then_some(())?;
            path.file_stem()?.to_str()?.parse().ok()
        };
        files.filter_map(id).collect()
    }

    /// What was open, and which of it was in front.
    pub fn load(&self) -> (Vec<Tab>, usize) {
        let list = fs::read_to_string(self.folder.join(LIST)).unwrap_or_default();
        let (mut tabs, at) = from_list(&list);
        // a text that nobody knows of: the list was lost, but what was written was not
        for id in self.texts() {
            match tabs.iter_mut().find(|t| t.id == id) {
                Some(_) => {}
                None => tabs.push(Tab { id, name: "Found again".into(), unsaved: true, ..Tab::default() }),
            }
        }
        self.written.lock().unwrap().list = list;
        (tabs, at)
    }

    pub fn text(&self, id: u64) -> io::Result<String> {
        fs::read_to_string(self.text_file(id))
    }

    /// The document in this state is what is on the disk.
    pub fn known(&self, id: u64, state: u64) {
        self.written.lock().unwrap().states.insert(id, state);
    }

    /// How long to wait before so much is written again. None: not today anymore.
    pub fn wait(&self, size: u64) -> Option<Duration> {
        let mut day = self.day.lock().unwrap();
        if day.0.elapsed() > Duration::from_secs(24 * 3600) {
            (day.0, day.1) = (Instant::now(), 0);
        }
        if day.1 + size > A_DAY {
            return None;
        }
        let pause = Duration::from_secs((size >> 18).max(4));
        Some(if day.1 == 0 { Duration::ZERO } else { pause.saturating_sub(day.2.elapsed()) })
    }

    /// Writes down what has changed. `order`: a higher one each time.
    pub fn store(&self, order: u64, tabs: Vec<(Tab, Kept)>, at: usize) -> io::Result<()> {
        let mut written = self.written.lock().unwrap();
        if order <= written.last {
            return Ok(());
        }
        let mut long = 0;
        for (tab, text) in &tabs {
            if let Some((state, text)) = text.as_ref().filter(|_| tab.unsaved)
                && written.states.get(&tab.id) != Some(state)
            {
                self.put(&self.text_file(tab.id), text.parts())?;
                written.states.insert(tab.id, *state);
                long += text.len() as u64;
            }
        }
        let list = to_list(tabs.iter().map(|t| &t.0), at);
        if list != written.list {
            self.put(&self.folder.join(LIST), [list.as_bytes()].into_iter())?;
            long += list.len() as u64;
            written.list = list;
        }
        // only now: until here the old list could still need them
        let wanted: HashSet<u64> = tabs.iter().filter(|t| t.0.unsaved).map(|t| t.0.id).collect();
        for id in self.texts().into_iter().filter(|id| !wanted.contains(id)) {
            let _ = fs::remove_file(self.text_file(id));
        }
        written.states.retain(|id, _| wanted.contains(id));
        written.last = order;
        let mut day = self.day.lock().unwrap();
        (day.1, day.2) = (day.1 + long, Instant::now());
        Ok(())
    }

    /// A new file takes the place of the old one when it is complete.
    fn put<'a>(&self, place: &Path, parts: impl Iterator<Item = &'a [u8]>) -> io::Result<()> {
        let new = place.with_extension("new");
        let mut file = File::create(&new)?;
        for part in parts {
            file.write_all(part)?;
        }
        file.sync_all()?;
        drop(file);
        fs::rename(&new, place)
    }
}

/// The app is taken off this PC, and what it kept with it. Texts that are in no file go to the recycle bin, under the
/// names their tabs had.
pub fn remove(folder: &Path) {
    remove_with(folder, |files| fast_common::shell::recycle(Default::default(), files));
}

fn remove_with(folder: &Path, recycle: impl Fn(&[PathBuf]) -> bool) {
    if !folder.exists() {
        return;
    }
    // somebody still writes here: nothing is touched
    let Some(session) = Session::open(folder.into()) else { return };
    let (tabs, _) = session.load();
    let mut texts = Vec::new();
    for tab in tabs.iter().filter(|t| t.unsaved) {
        let name: String =
            tab.name.chars().filter(|c| !c.is_control() && !"<>:\"/\\|?*".contains(*c)).take(80).collect();
        let named = folder.join(format!("{} (not saved {}).txt", name.trim(), tab.id));
        if fs::rename(session.text_file(tab.id), &named).is_ok() {
            texts.push(named);
        }
    }
    if !texts.is_empty() && !recycle(&texts) {
        return;
    }
    drop(session);
    for file in [LIST, "lock", "tabs.new"] {
        let _ = fs::remove_file(folder.join(file));
    }
    for folder in [Some(folder), folder.parent()].into_iter().flatten() {
        let _ = fs::remove_dir(folder); // only when it is empty
    }
}

/// A line for each, its parts separated by tabs, which are in no file name.
fn to_list<'a>(tabs: impl Iterator<Item = &'a Tab>, at: usize) -> String {
    let mut list = format!("1\t{at}\n");
    for t in tabs {
        let path = t.path.as_ref().and_then(|p| p.to_str()).unwrap_or_default();
        let (written, len) = t.stamp.unwrap_or_default();
        let numbers = [
            t.id,
            t.encoding as u64,
            t.ends as u64,
            t.anchor as u64,
            t.head as u64,
            t.line as u64,
            t.unsaved as u64,
            t.stamp.is_some() as u64,
            written,
            len,
        ];
        for number in numbers {
            list += &format!("{number}\t");
        }
        list += &format!("{}\t{}\t{path}\n", t.lang, t.name.replace(['\t', '\n', '\r'], " "));
    }
    list
}

/// Lines that make no sense are left out.
fn from_list(list: &str) -> (Vec<Tab>, usize) {
    let mut lines = list.lines();
    let Some(at) = lines.next().and_then(|l| l.strip_prefix("1\t")?.parse().ok()) else { return (Vec::new(), 0) };
    let tab = |line: &str| {
        let parts: Vec<&str> = line.split('\t').collect();
        let [numbers @ .., lang, name, path] = &parts[..] else { return None };
        let numbers: Option<Vec<u64>> = numbers.iter().map(|n| n.parse().ok()).collect();
        let n: [u64; 10] = numbers?.try_into().ok()?;
        Some(Tab {
            id: n[0],
            encoding: n[1] as u32,
            ends: n[2] as u32,
            anchor: n[3] as usize,
            head: n[4] as usize,
            line: n[5] as usize,
            unsaved: n[6] != 0,
            stamp: (n[7] != 0).then_some((n[8], n[9])),
            lang: lang.to_string(),
            name: name.to_string(),
            path: (!path.is_empty()).then(|| path.into()),
        })
    };
    (lines.filter_map(tab).collect(), at)
}

impl Tab {
    pub fn encoding(&self) -> Encoding {
        Encoding::from_number(self.encoding)
    }
    pub fn ends(&self) -> Ends {
        Ends::ALL.get(self.ends as usize).map_or(Ends::CrLf, |e| e.0)
    }
    pub fn stamp(&self) -> Option<Stamp> {
        self.stamp.map(|(written, len)| Stamp::from_numbers(written, len))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_again() {
        let folder = std::env::temp_dir().join(format!("fast-notepad-session-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let session = Session::open(folder.clone()).unwrap();
        // nobody else gets it meanwhile
        assert!(Session::open(folder.clone()).is_none());
        let tab = |id, unsaved| Tab {
            id,
            unsaved,
            name: format!("New {id}"),
            path: (id == 2).then(|| "C:\\ä b\\c.txt".into()),
            lang: "Rust".into(),
            stamp: (id == 2).then_some((7, 8)),
            head: 3,
            ..Tab::default()
        };
        let text = |words: &str, state| Some((state, Text::from(words)));
        session.store(1, vec![(tab(1, true), text("one", 5)), (tab(2, false), None)], 1).unwrap();
        // an order that comes too late changes nothing
        session.store(3, vec![(tab(1, true), text("one more", 6)), (tab(2, true), text("two", 1))], 0).unwrap();
        session.store(2, vec![], 0).unwrap();
        drop(session);
        let session = Session::open(folder.clone()).unwrap();
        assert_eq!(session.load(), (vec![tab(1, true), tab(2, true)], 0));
        assert_eq!((session.text(1).unwrap().as_str(), session.text(2).unwrap().as_str()), ("one more", "two"));
        // one that wasn't read yet keeps what it has; a closed one goes
        session.store(1, vec![(tab(1, true), None)], 0).unwrap();
        assert_eq!(session.texts(), [1]);
        // the list is lost: the text isn't
        fs::write(folder.join(LIST), "nonsense").unwrap();
        let (tabs, _) = session.load();
        assert_eq!((tabs.len(), tabs[0].id, tabs[0].unsaved), (1, 1, true));
        session.store(2, vec![], 0).unwrap();
        assert!(session.texts().is_empty());
        drop(session);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn removed() {
        let ours = std::env::temp_dir().join(format!("fast-notepad-removed-{}", std::process::id()));
        let folder = ours.join("Fast Notepad");
        let session = Session::open(folder.clone()).unwrap();
        let tab = Tab { id: 4, name: "a/b: c".into(), unsaved: true, ..Tab::default() };
        session.store(1, vec![(tab, Some((1, Text::from("mine"))))], 0).unwrap();
        let bin = |files: &[PathBuf]| {
            assert_eq!(files, [folder.join("ab c (not saved 4).txt")]);
            assert_eq!(fs::read_to_string(&files[0]).unwrap(), "mine");
            fs::remove_file(&files[0]).is_ok()
        };
        // the window is still open
        remove_with(&folder, bin);
        assert_eq!(session.text(4).unwrap(), "mine");
        drop(session);
        remove_with(&folder, bin);
        assert!(!ours.exists());
    }

    #[test]
    fn easy_on_the_disk() {
        let folder = std::env::temp_dir().join(format!("fast-notepad-day-{}", std::process::id()));
        let session = Session::open(folder.clone()).unwrap();
        assert_eq!(session.wait(100), Some(Duration::ZERO));
        session.day.lock().unwrap().1 = 1;
        assert!(session.wait(100 << 20).unwrap() > Duration::from_secs(390));
        session.day.lock().unwrap().1 = A_DAY - 50;
        assert_eq!(session.wait(100), None);
        drop(session);
        fs::remove_dir_all(&folder).unwrap();
    }
}
