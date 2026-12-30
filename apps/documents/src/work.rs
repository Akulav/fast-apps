//! Reads what is new in a folder, in a process of its own. It ends when it is done, and all the memory it took goes with
//! it. If a document makes it crash, the window starts it again, and that document is left out.
//!
//! What it says on its way, one line each: `total 120`, `read 3 name.pdf`, `done 3`, `saved`, `error …`, `end`.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};

use crate::index::{self, Doc, List, Part, Seen};
use crate::read::{self, Problem, Text};
use crate::segment::{self, Ready, Segment, Writer};

/// Files that are read at the same time are together no larger than this, unless one alone is.
const BUDGET: u64 = 192 << 20;
/// A part of the index is written when it takes so much memory.
const MEMORY: usize = 96 << 20;
/// A document that takes longer hangs.
const LONGEST: Duration = Duration::from_secs(90);
/// More parts than this are put together.
const PARTS: usize = 6;
/// The switch that makes our program this process.
pub const SWITCH: &str = "--index";

// ---- the window's side ----

#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// So many documents must be read.
    Total(usize),
    Reading(String),
    /// One more is read.
    Read,
    /// More can be searched now.
    Saved,
    Error(String),
    /// Another window reads this folder already.
    Busy,
}

/// Stops the reading when it is dropped, at the next document.
pub struct Worker {
    child: Arc<Mutex<Option<Child>>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Brings a folder's index up to date. `tell` is called from another thread, at last with nothing.
pub fn start(
    program: PathBuf,
    folder: PathBuf,
    place: PathBuf,
    tell: impl Fn(Option<News>) + Send + 'static,
) -> Worker {
    let child = Arc::new(Mutex::new(Some(None).flatten()));
    let (shared, over) = (child.clone(), Arc::downgrade(&child));
    std::thread::spawn(move || {
        drop(shared);
        let (mut careful, mut bad): (Vec<String>, Vec<String>) = (vec![], vec![]);
        for _ in 0..100 {
            let mut command = Command::new(&program);
            command.arg(SWITCH).arg(&folder).arg(&place);
            command.creation_flags(BELOW_NORMAL_PRIORITY_CLASS.0 | CREATE_NO_WINDOW.0);
            for (switch, names) in [("--careful", &careful), ("--without", &bad)] {
                command.args(names.iter().flat_map(|n| [switch, n]));
            }
            let started = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
            let mut new = match started {
                Ok(new) => new,
                Err(why) => {
                    tell(Some(News::Error(why.to_string())));
                    break;
                }
            };
            let lines = new.stdout.take();
            let Some(slot) = over.upgrade() else {
                let _ = new.kill();
                break;
            };
            *slot.lock().unwrap() = Some(new);
            drop(slot);
            let (mut reading, mut ended) = (Vec::<(String, String)>::new(), false);
            for line in lines.into_iter().flat_map(|l| BufReader::new(l).lines()).map_while(io::Result::ok) {
                let (word, rest) = line.split_once(' ').unwrap_or((&line, ""));
                let news = match word {
                    "total" => News::Total(rest.parse().unwrap_or(0)),
                    "read" => {
                        let (number, name) = rest.split_once(' ').unwrap_or_default();
                        reading.push((number.into(), name.into()));
                        News::Reading(name.into())
                    }
                    "done" => {
                        reading.retain(|r| r.0 != rest);
                        News::Read
                    }
                    "saved" => News::Saved,
                    "busy" => News::Busy,
                    "error" => News::Error(rest.into()),
                    "end" => {
                        ended = true;
                        continue;
                    }
                    _ => continue,
                };
                tell(Some(news));
            }
            let Some(slot) = over.upgrade() else { return };
            let gone = slot.lock().unwrap().take().map(|mut c| c.wait());
            if ended || gone.is_none() || reading.is_empty() {
                break;
            }
            // it crashed. If it was one document, that one; or else they are read one by one
            let names = reading.into_iter().map(|r| r.1);
            if names.len() == 1 {
                bad.extend(names);
                careful.retain(|c| !bad.contains(c));
            } else {
                careful = names.collect();
            }
        }
        tell(None);
    });
    Worker { child }
}

// ---- the other side ----

fn say(line: std::fmt::Arguments) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{line}")?;
    out.flush()
}

/// The program as the one that reads. `arguments` are those after the switch.
pub fn run(arguments: impl Iterator<Item = std::ffi::OsString>) {
    let mut arguments = arguments.map(|a| a.to_string_lossy().into_owned());
    let (Some(folder), Some(place)) = (arguments.next(), arguments.next()) else { return };
    let (mut careful, mut without) = (Vec::new(), Vec::new());
    while let (Some(switch), Some(name)) = (arguments.next(), arguments.next()) {
        if switch == "--careful" { careful.push(name) } else { without.push(name) }
    }
    std::panic::set_hook(Box::new(|_| {})); // they are caught, document by document
    let done = work(Path::new(&folder), Path::new(&place), &careful, &without);
    let _ = match done {
        Ok(true) => say(format_args!("end")),
        Ok(false) => say(format_args!("busy")).and_then(|_| say(format_args!("end"))),
        Err(why) => say(format_args!("error {why}")).and_then(|_| say(format_args!("end"))),
    };
    // a document that hangs doesn't hold us up
    std::process::exit(0);
}

/// The text with the file's name before it, so that names are found as well.
fn prepare(name: &str, mut text: Text) -> (Ready, read::Parts, Option<Problem>) {
    let mut whole = String::with_capacity(name.len() + text.text.len() + 1);
    whole.push_str(name);
    whole.push('\n');
    let start = whole.len();
    // a word is noted by where it begins, as 32 bits
    text.text.truncate(text.text.floor_char_boundary(u32::MAX as usize / 2));
    whole.push_str(&text.text);
    drop(std::mem::take(&mut text.text));
    let mut starts: Vec<usize> = text.starts.iter().map(|s| s + start).collect();
    // the text itself begins after the name, pages or not
    if starts.is_empty() {
        starts.push(start);
    }
    (Ready::new(&whole, &starts), text.parts, text.problem)
}

struct Queue {
    waiting: Mutex<(VecDeque<(usize, Seen)>, u64)>,
    changed: Condvar,
}

impl Queue {
    /// The next one, when there is room for it.
    fn next(&self) -> Option<(usize, Seen)> {
        let mut state = self.waiting.lock().unwrap();
        loop {
            let size = state.0.front()?.1.size;
            if state.1 == 0 || state.1 + size <= BUDGET {
                state.1 += size;
                return state.0.pop_front();
            }
            state = self.changed.wait(state).unwrap();
        }
    }

    fn done(&self, size: u64) {
        self.waiting.lock().unwrap().1 -= size;
        self.changed.notify_all();
    }
}

/// Everything there is to say about one document that was read.
struct Finished {
    number: usize,
    ready: Ready,
    parts: read::Parts,
    problem: Option<Problem>,
}

/// The parts that are being made, and the list.
struct Making<'a> {
    place: &'a Path,
    list: List,
    writer: Option<(u32, Writer)>,
}

impl Making<'_> {
    fn add(&mut self, seen: &Seen, done: Finished) -> io::Result<()> {
        if self.writer.is_none() {
            let id = self.list.next;
            self.list.next += 1;
            self.writer = Some((id, Writer::new(&List::part_path(self.place, id))?));
        }
        let Some((segment, writer)) = &mut self.writer else { return Ok(()) };
        let number = writer.add(done.ready)?;
        self.list.docs.push(Doc {
            path: seen.path[..].into(),
            size: seen.size,
            modified: seen.modified,
            segment: *segment,
            number,
            parts: done.parts,
            problem: done.problem,
        });
        Ok(())
    }

    fn save(&mut self) -> io::Result<()> {
        if let Some((id, writer)) = self.writer.take() {
            let documents = writer.documents();
            writer.finish()?;
            let size = std::fs::metadata(List::part_path(self.place, id))?.len();
            self.list.parts.push(Part { id, documents, size });
        }
        // a part of which nothing is left goes
        let docs = &self.list.docs;
        self.list.parts.retain(|p| docs.iter().any(|d| d.segment == p.id));
        self.list.save(self.place)?;
        self.list.tidy(self.place);
        say(format_args!("saved"))
    }

    /// Puts small parts together, and writes those again that are mostly made of what is gone.
    fn merge(&mut self) -> io::Result<()> {
        let mut alive = vec![0u32; self.list.parts.len()];
        for doc in &self.list.docs {
            if let Some(i) = self.list.parts.iter().position(|p| p.id == doc.segment) {
                alive[i] += 1;
            }
        }
        let mut order: Vec<usize> = (0..alive.len()).collect();
        order.sort_by_key(|i| self.list.parts[*i].size);
        let small = if order.len() > PARTS { order.len() - 2 } else { 0 };
        let mut chosen: Vec<usize> = order.iter().take(small).copied().collect();
        let rotten = |i: &usize| (self.list.parts[*i].documents - alive[*i].min(self.list.parts[*i].documents)) * 3;
        chosen.extend(order.iter().skip(small).filter(|i| rotten(i) > self.list.parts[**i].documents));
        if chosen.is_empty() {
            return Ok(());
        }
        let parts: Vec<Part> = chosen.iter().map(|i| self.list.parts[*i].clone()).collect();
        let segments: io::Result<Vec<Segment>> =
            parts.iter().map(|p| Segment::open(&List::part_path(self.place, p.id))).collect();
        let segments = segments?;
        let mut keep: Vec<Vec<Option<u32>>> = segments.iter().map(|s| vec![None; s.documents.len()]).collect();
        let slot = |doc: &Doc| Some((parts.iter().position(|p| p.id == doc.segment)?, doc.number as usize));
        for (part, number) in self.list.docs.iter().filter_map(slot) {
            *keep[part].get_mut(number).ok_or(io::ErrorKind::InvalidData)? = Some(0);
        }
        let mut documents = 0;
        for new in keep.iter_mut().flatten().flatten() {
            *new = documents;
            documents += 1;
        }
        let id = self.list.next;
        let path = List::part_path(self.place, id);
        segment::merge(&segments.iter().collect::<Vec<_>>(), &keep, &path)?;
        drop(segments);
        self.list.next += 1;
        for doc in &mut self.list.docs {
            if let Some((part, number)) = slot(doc) {
                (doc.segment, doc.number) = (id, keep[part][number].unwrap_or(0));
            }
        }
        self.list.parts.retain(|p| !parts.iter().any(|gone| gone.id == p.id));
        self.list.parts.push(Part { id, documents, size: std::fs::metadata(&path)?.len() });
        self.save()
    }
}

/// Only one process writes an index. Whoever holds this file does.
fn lock(place: &Path) -> io::Result<Option<File>> {
    const SHARING: i32 = 32;
    std::fs::create_dir_all(place)?;
    let file = OpenOptions::new().write(true).create(true).truncate(false).share_mode(0).open(place.join("lock"));
    match file {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.raw_os_error() == Some(SHARING) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Returns false if another one is at it already.
fn work(folder: &Path, place: &Path, careful: &[String], without: &[String]) -> io::Result<bool> {
    let Some(_lock) = lock(place)? else { return Ok(false) };
    let mut list = List::load(place)
        .filter(|l| l.docs.is_empty() || index::place_of(place, &l.folder) == index::place_of(place, folder));
    // a part that is missing or damaged: what was in it is read again
    if let Some(list) = &mut list {
        let whole = |p: &Part| {
            let path = List::part_path(place, p.id);
            std::fs::metadata(&path).is_ok_and(|m| m.len() == p.size) && Segment::open(&path).is_ok()
        };
        let parts = std::mem::take(&mut list.parts);
        list.parts = parts.into_iter().filter(whole).collect();
        list.docs.retain(|d| list.parts.iter().any(|p| p.id == d.segment));
    }
    let known = list.is_some();
    let mut list = list.unwrap_or_default();
    if !known {
        // whatever is left of an older one must not be taken for a part of this
        list.tidy(place);
    }
    list.folder = folder.into();
    let (seen, closed) = index::look(folder)?;
    let before = list.docs.len();
    let (stay, mut new) = index::compare(&list, seen, &closed);
    let gone = stay.len() != before;
    list.docs = stay;
    say(format_args!("total {}", new.len()))?;
    let mut making = Making { place, list, writer: None };
    if new.is_empty() {
        if gone || !known {
            making.save()?;
            making.merge()?;
        }
        return Ok(true);
    }
    if gone {
        making.save()?;
    }
    // the newest first: they are looked for the most
    new.sort_by_key(|s| std::cmp::Reverse(s.modified));
    let (alone, others): (Vec<Seen>, Vec<Seen>) = new.into_iter().partition(|s| careful.contains(&s.path));
    if !alone.is_empty() {
        read_all(folder, &mut making, alone, 1, without)?;
        making.save()?;
    }
    let threads = std::thread::available_parallelism().map_or(4, usize::from).min(16);
    read_all(folder, &mut making, others, threads, without)?;
    making.save()?;
    making.merge()?;
    Ok(true)
}

fn read_all(folder: &Path, making: &mut Making, all: Vec<Seen>, threads: usize, without: &[String]) -> io::Result<()> {
    // hayro and others go deep into what a file nests
    const STACK: usize = 32 << 20;
    let count = all.len();
    let threads = threads.min(count);
    let queue = Arc::new(Queue {
        waiting: Mutex::new((all.iter().cloned().enumerate().collect(), 0)),
        changed: Condvar::new(),
    });
    let (send, receive) = sync_channel::<Finished>(threads * 2);
    let running: Arc<Mutex<Vec<(usize, Instant)>>> = Arc::default();
    let begin = || -> io::Result<()> {
        let (queue, send, running) = (queue.clone(), send.clone(), running.clone());
        let (folder, without) = (folder.to_path_buf(), without.to_vec());
        let work = move || {
            while let Some((number, seen)) = queue.next() {
                let name = seen.path.rsplit('\\').next().unwrap_or(&seen.path);
                let none = |p| prepare(name, Text { problem: Some(p), ..Text::default() });
                let (ready, parts, problem) = if seen.cloud {
                    none(Problem::Cloud)
                } else if without.contains(&seen.path) {
                    none(Problem::Trouble)
                } else {
                    running.lock().unwrap().push((number, Instant::now()));
                    // nobody listens anymore: the window is gone
                    if say(format_args!("read {number} {}", seen.path)).is_err() {
                        std::process::exit(0);
                    }
                    let read = catch_unwind(AssertUnwindSafe(|| prepare(name, read::read(&folder.join(&seen.path)))));
                    let mut running = running.lock().unwrap();
                    let before = running.len();
                    running.retain(|r| r.0 != number);
                    if running.len() == before {
                        // it took too long and was given up
                        return;
                    }
                    drop(running);
                    read.unwrap_or_else(|_| none(Problem::Trouble))
                };
                queue.done(seen.size);
                if send.send(Finished { number, ready, parts, problem }).is_err() {
                    return;
                }
            }
        };
        std::thread::Builder::new().stack_size(STACK).spawn(work).map(drop)
    };
    (0..threads).try_for_each(|_| begin())?;
    // the first documents can be searched soon, then it is saved less and less often
    let (mut last, mut wait) = (Instant::now(), Duration::from_secs(2));
    for _ in 0..count {
        let done = loop {
            match receive.recv_timeout(Duration::from_secs(1)) {
                Ok(done) => break done,
                Err(RecvTimeoutError::Disconnected) => return Err(io::ErrorKind::BrokenPipe.into()),
                Err(RecvTimeoutError::Timeout) => {
                    let mut running = running.lock().unwrap();
                    let stuck = running.iter().position(|r| r.1.elapsed() > LONGEST).map(|i| running.remove(i).0);
                    drop(running);
                    if let Some(number) = stuck {
                        // that thread is lost: another one takes its place
                        queue.done(all[number].size);
                        begin()?;
                        let name = all[number].path.rsplit('\\').next().unwrap_or_default();
                        let text = Text { problem: Some(Problem::Trouble), ..Text::default() };
                        let (ready, parts, problem) = prepare(name, text);
                        break Finished { number, ready, parts, problem };
                    }
                }
            }
        };
        let number = done.number;
        making.add(&all[number], done)?;
        let _ = say(format_args!("done {number}"));
        let much = making.writer.as_ref().is_some_and(|w| w.1.memory > MEMORY);
        if much || last.elapsed() > wait {
            making.save()?;
            (last, wait) = (Instant::now(), (wait * 2).min(Duration::from_secs(60)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Index;

    #[test]
    fn a_folder_is_followed() {
        let top = std::env::temp_dir().join(format!("fast-documents-work-{}", std::process::id()));
        let (folder, place) = (top.join("docs"), top.join("index"));
        std::fs::create_dir_all(folder.join("deep\\er")).unwrap();
        let write = |name: &str, text: &str| std::fs::write(folder.join(name), text).unwrap();
        let go = |without: &[String]| {
            assert!(work(&folder, &place, &[], without).unwrap());
            Index::open(&place).unwrap()
        };
        let finds = |index: &Index, word: &str| -> Vec<String> {
            let mut all = Vec::new();
            for (segment, docs) in index.segments.iter().zip(&index.docs) {
                let Some(found) = segment.exact(word) else { continue };
                let data = segment.places(found.at, found.length as usize).unwrap();
                for entry in segment::Entries::new(&data) {
                    if let Some(doc) = index.list.docs.get(docs[entry.document as usize] as usize) {
                        all.push(doc.path.to_string());
                    }
                }
            }
            all.sort();
            all
        };
        write("one.txt", "apples and pears");
        write("deep\\er\\two.md", "pears");
        write("three.rtf", "{\\rtf1 plums\\page more plums}");
        write("bad.pdf", "%PDF-1.4 no");
        write("other.exe", "apples");
        write("~$one.docx", "apples");
        let index = go(&[]);
        assert_eq!(index.list.docs.len(), 4);
        assert_eq!(finds(&index, "pears"), ["deep\\er\\two.md", "one.txt"]);
        assert_eq!(finds(&index, "bad"), ["bad.pdf"], "found by its name");
        assert!(finds(&index, "apples") == ["one.txt"] && finds(&index, "plums") == ["three.rtf"]);
        // nothing new, nothing written
        let before = index::stamp(&place);
        go(&[]);
        assert_eq!(index::stamp(&place), before);
        // one changed, one gone, one new
        write("one.txt", "cherries instead of them");
        std::fs::remove_file(folder.join("deep\\er\\two.md")).unwrap();
        write("four.html", "<p>figs");
        let index = go(&[]);
        assert!(finds(&index, "pears").is_empty() && finds(&index, "apples").is_empty());
        assert!(finds(&index, "cherries") == ["one.txt"] && finds(&index, "figs") == ["four.html"]);
        // day by day, and it stays in a few parts
        for day in 0..12 {
            write(&format!("day{day}.txt"), &format!("diary {day} common"));
            let index = go(&[]);
            assert!(index.segments.len() <= PARTS, "{}", index.segments.len());
            assert_eq!(finds(&index, "common").len(), day + 1);
            assert!(finds(&index, "cherries") == ["one.txt"] && finds(&index, "plums") == ["three.rtf"]);
        }
        // a part is damaged: its documents are read again
        let part =
            std::fs::read_dir(&place).unwrap().flatten().find(|e| e.path().extension().is_some_and(|e| e == "part"));
        std::fs::write(part.unwrap().path(), "nonsense").unwrap();
        let index = go(&[]);
        assert!(finds(&index, "common").len() == 12 && finds(&index, "cherries") == ["one.txt"]);
        // one that made it crash is left out
        write("worst.txt", "crash");
        let index = go(&["worst.txt".into()]);
        assert!(finds(&index, "crash").is_empty() && finds(&index, "worst") == ["worst.txt"]);
        // another program holds one for a while: it is read as soon as it can be
        write("held.txt", "grapes");
        let other = OpenOptions::new().read(true).share_mode(0).open(folder.join("held.txt")).unwrap();
        assert!(finds(&go(&[]), "grapes").is_empty());
        let before = index::stamp(&place);
        go(&[]);
        assert_eq!(index::stamp(&place), before, "still held: nothing is written");
        drop(other);
        assert_eq!(finds(&go(&[]), "grapes"), ["held.txt"]);
        // the lock is held while it works
        let held = lock(&place).unwrap();
        assert!(held.is_some() && !work(&folder, &place, &[], &[]).unwrap());
        drop(held);
        // the drive is gone: nothing is forgotten
        std::fs::rename(&folder, top.join("away")).unwrap();
        assert!(work(&folder, &place, &[], &[]).is_err());
        assert_eq!(Index::open(&place).unwrap().list.docs.len(), 18);
        std::fs::remove_dir_all(&top).unwrap();
    }
}
