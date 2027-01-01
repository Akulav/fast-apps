//! Fast Documents: finds words in all the PDFs, Word files and other documents of a folder. `read` gets the text out of
//! them, `segment.rs` and `index.rs` keep what was read, `work.rs` reads what is new in a process of its own, and
//! `search.rs` finds. This file and `view.rs` are the window.
#![windows_subsystem = "windows"]

mod bytes;
mod index;
mod open;
mod read;
mod search;
mod segment;
mod time;
mod view;
mod words;
mod work;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use fast_common::canvas::{Canvas, Image, Rect, inside};
use fast_common::folders::{self, Ask, Folders, Step};
use fast_common::page::{self, Spot};
use fast_common::scroll::{Line, Wheel};
use fast_common::text::{Edited, Field};
use fast_common::theme::Choice;
use fast_common::window::{self, App, Button, Cx, Event, Item, Key, Options, Poster};
use fast_common::{apps, registry, shell, text, update};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

use index::{Doc, Index, List};
use search::{Reader, Results, Snippet};
use work::{News, Worker};

const KEY: &str = "Software\\Akulav\\Fast Documents";
/// The folders that were opened, the last one first.
const FOLDERS: &str = "Folders";
const NOTICE: usize = 1;
/// Another window reads the folder: see now and then how far it is.
const WATCH: usize = 2;
/// So many lines are read at once.
const CHUNK: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Section {
    General,
    Folders,
    About,
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Folder,
    Words,
    Clear,
    Settings,
    Doc(usize),
    Place(usize),
    /// Show those that couldn't be read, or everything again.
    Problems,
    Section(Section),
    Close,
    Theme(Choice),
    Use(PathBuf),
    Forget(PathBuf),
    Author,
    Project,
    Launcher,
}

#[derive(Clone)]
enum Command {
    /// At this page.
    Open(u32),
    Show,
    Copy,
    CopyText(String),
    Edit(VIRTUAL_KEY),
}

/// What a search found, with the index it was found in.
struct Found {
    index: Arc<Index>,
    /// None if nothing is searched: then all documents are listed.
    results: Option<Results>,
    /// Which documents are shown.
    rows: Vec<u32>,
    /// The one to choose.
    row: usize,
    took: Duration,
}

/// The places in the chosen document.
struct Places {
    doc: u32,
    /// How many lines there are in all.
    count: usize,
    lines: Vec<Snippet>,
}

enum Message {
    Index(u64, Option<Arc<Index>>),
    Found(u64, Arc<Found>, Vec<(usize, Snippet)>, Option<Places>),
    Lines(u64, Vec<(usize, Snippet)>),
    Places(u64, Places),
    News(u64, Option<News>),
    Chose(Command),
    Folders(folders::Message),
    /// The folders that are known, and how much their indexes take.
    Known(Vec<(PathBuf, u64)>),
    Update(update::State),
}

type Context<'a> = &'a Cx<Message>;

/// What the reading process does just now.
#[derive(Default)]
struct Progress {
    total: usize,
    read: usize,
    name: String,
    error: String,
}

struct Documents {
    folders: Folders<()>,
    poster: Poster<Message>,
    folder: Option<PathBuf>,
    words: Field,
    index: Option<Arc<Index>>,
    /// The index was looked for: if there is none, the folder is new.
    looked: bool,
    found: Option<Arc<Found>>,
    /// Counts the folders that were opened, so that nothing late of the last one is taken for this.
    opened: u64,
    /// Counts the searches. An older one ends as soon as there is a newer.
    serial: Arc<AtomicU64>,
    lines: HashMap<usize, Snippet>,
    asked: HashSet<usize>,
    places: Option<Places>,
    asked_places: usize,
    marked: usize,
    problems: bool,
    /// Something else is searched for: its list begins at the top.
    fresh: bool,
    worker: Option<Worker>,
    progress: Progress,
    checked: Instant,
    stamp: Option<(u64, u64)>,
    known: Vec<(PathBuf, u64)>,
    section: Option<Section>,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    mouse: (f32, f32),
    list_area: Rect,
    scroll: usize,
    fit: usize,
    place_scroll: usize,
    place_fit: usize,
    wheel: Wheel,
    line: Line,
    place_line: Line,
    icon: Option<Image>,
    /// Words, and if a click opens the launcher.
    notice: Option<(String, bool)>,
    notice_area: Rect,
}

fn folders() -> Vec<PathBuf> {
    registry::read_text(KEY, FOLDERS).unwrap_or_default().lines().map(PathBuf::from).collect()
}

fn save_folders(all: &[PathBuf]) {
    let all: Vec<_> = all.iter().take(12).map(|f| f.to_string_lossy()).collect();
    registry::write_text(KEY, FOLDERS, &all.join("\n"));
}

fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b)
}

/// Every folder there is an index of, and its size.
fn known() -> Vec<(PathBuf, u64)> {
    let entries = index::home().and_then(|h| std::fs::read_dir(h).ok()).into_iter().flatten().flatten();
    let mut all: Vec<_> = entries
        .filter_map(|place| {
            let files = std::fs::read_dir(place.path()).ok()?.flatten();
            let size = files.filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum();
            Some((List::folder_of(&place.path())?, size))
        })
        .collect();
    all.sort();
    all
}

fn forget(folder: &Path) {
    let Some(home) = index::home() else { return };
    // only what is ours, and only if it is this folder's
    let place = index::place_of(&home, folder);
    if List::folder_of(&place).is_some() {
        let _ = std::fs::remove_dir_all(&place);
        let _ = std::fs::remove_dir(&home);
    }
}

/// The best line of some documents, by their row.
fn lines(found: &Found, from: usize) -> Vec<(usize, Snippet)> {
    let Some(results) = &found.results else { return vec![] };
    let end = (from + CHUNK).min(results.documents.len());
    let some = results.documents.get(from..end).unwrap_or_default();
    let line = |(i, (one, hits)): (usize, (&search::Match, Vec<search::Hit>))| {
        let mut reader = Reader::new(&found.index, one)?;
        let (a, b) = reader.best(&hits)?;
        Some((from + i, reader.snippet(&hits[a..b])?))
    };
    some.iter().zip(results.hits(some)).enumerate().filter_map(line).collect()
}

/// All places in the document of a row, some of them as text.
fn places(found: &Found, row: usize, from: usize) -> Option<Places> {
    let one = found.results.as_ref()?.documents.get(row)?;
    let hits = found.results.as_ref()?.hits(std::slice::from_ref(one)).pop()?;
    let mut reader = Reader::new(&found.index, one)?;
    let groups = reader.groups(&hits);
    let some = groups.iter().skip(from).take(CHUNK * 4);
    // a line that can't be read must still be one, or they would be asked for again and again
    let lines = some.map(|(a, b)| reader.snippet(&hits[*a..*b]).unwrap_or_default()).collect();
    Some(Places { doc: one.doc, count: groups.len(), lines })
}

impl Documents {
    fn new(cx: Context, canvas: &Canvas, start: Option<PathBuf>) -> Self {
        cx.accept_files();
        cx.poster.run(|| Message::Update(update::soon()));
        let mut documents = Documents {
            folders: Folders::default(),
            poster: cx.poster.clone(),
            folder: None,
            words: Field::default(),
            index: None,
            looked: false,
            found: None,
            opened: 0,
            serial: Arc::default(),
            lines: HashMap::new(),
            asked: HashSet::new(),
            places: None,
            asked_places: 0,
            marked: 0,
            problems: false,
            fresh: true,
            worker: None,
            progress: Progress::default(),
            checked: Instant::now(),
            stamp: None,
            known: Vec::new(),
            section: None,
            spots: Vec::new(),
            hot: None,
            mouse: (0.0, 0.0),
            list_area: Rect::default(),
            scroll: 0,
            fit: 1,
            place_scroll: 0,
            place_fit: 1,
            wheel: Wheel::default(),
            line: Line::default(),
            place_line: Line::default(),
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-documents.ico")),
            notice: None,
            notice_area: Rect::default(),
        };
        if let Some(folder) = start.or_else(|| folders().into_iter().next()) {
            documents.use_folder(cx, folder);
        } else {
            documents.choose(cx);
        }
        documents
    }

    fn place(&self) -> Option<PathBuf> {
        Some(index::place_of(&index::home()?, self.folder.as_ref()?))
    }

    fn use_folder(&mut self, cx: Context, folder: PathBuf) {
        // a file stands for the folder it is in
        let folder = if folder.is_file() { folder.parent().unwrap_or(&folder).to_path_buf() } else { folder };
        let mut all = folders();
        all.retain(|f| !same(f, &folder));
        all.insert(0, folder.clone());
        save_folders(&all);
        cx.title(&format!("{} - Fast Documents", folder.display()));
        self.folder = Some(folder);
        self.opened += 1;
        self.serial.fetch_add(1, Relaxed);
        (self.index, self.found, self.worker, self.places) = (None, None, None, None);
        (self.looked, self.problems, self.section, self.fresh) = (false, false, None, true);
        self.folders.close();
        self.open_index();
        self.look(cx);
        cx.redraw();
    }

    fn open_index(&mut self) {
        let (Some(place), opened) = (self.place(), self.opened) else { return };
        self.stamp = index::stamp(&place);
        self.poster.run(move || Message::Index(opened, Index::open(&place).map(Arc::new)));
    }

    /// Reads what is new in the folder.
    fn look(&mut self, cx: Context) {
        let (Some(folder), Some(place)) = (self.folder.clone(), self.place()) else { return };
        let Ok(program) = std::env::current_exe() else { return };
        if self.worker.is_some() {
            return;
        }
        cx.stop_timer(WATCH);
        self.progress = Progress::default();
        self.checked = Instant::now();
        let (poster, opened) = (cx.poster.clone(), self.opened);
        let tell = move |news| {
            poster.post(Message::News(opened, news));
        };
        self.worker = Some(work::start(program, folder, place, tell));
    }

    /// Searches for what is typed. `stay`: the index is another one, the document that is chosen stays chosen.
    fn search(&mut self, stay: bool) {
        let Some(index) = self.index.clone() else { return };
        let (words, problems) = (self.words.text(), self.problems);
        self.fresh |= !stay;
        let chosen = self.chosen().map(|d| d.path.clone()).filter(|_| !self.fresh);
        let (count, now) = (self.serial.clone(), self.serial.fetch_add(1, Relaxed) + 1);
        self.poster.run(move || {
            // something else is typed already
            let old = || Message::Lines(0, vec![]);
            if count.load(Relaxed) != now {
                return old();
            }
            let begin = Instant::now();
            let terms = search::parse(&words);
            let results = (!terms.is_empty() && !problems).then(|| search::search(&index, &terms));
            let took = begin.elapsed();
            let rows: Vec<u32> = match &results {
                Some(results) => results.documents.iter().map(|m| m.doc).collect(),
                None => {
                    let docs = &index.list.docs;
                    let mut rows: Vec<u32> = (0..docs.len() as u32).collect();
                    rows.retain(|i| !problems || docs[*i as usize].problem.is_some());
                    rows.sort_by_key(|i| std::cmp::Reverse(docs[*i as usize].modified));
                    rows
                }
            };
            let row =
                chosen.and_then(|p| rows.iter().position(|r| index.list.docs[*r as usize].path == p)).unwrap_or(0);
            let found = Found { index, results, rows, row, took };
            if count.load(Relaxed) != now {
                return old();
            }
            let (some, places) = (lines(&found, 0), places(&found, row, 0));
            Message::Found(now, Arc::new(found), some, places)
        });
    }

    fn doc(&self, row: usize) -> Option<&Doc> {
        let found = self.found.as_ref()?;
        found.index.list.docs.get(*found.rows.get(row)? as usize)
    }

    fn chosen(&self) -> Option<&Doc> {
        self.doc(self.marked)
    }

    /// Asks for the lines that come into sight and aren't there yet.
    fn want(&mut self) {
        let Some(found) = self.found.clone().filter(|f| f.results.is_some()) else { return };
        let now = self.serial.load(Relaxed);
        let last = (self.scroll + self.fit).min(found.rows.len().saturating_sub(1));
        for chunk in self.scroll / CHUNK..=last / CHUNK {
            if self.asked.insert(chunk) {
                let found = found.clone();
                self.poster.run(move || Message::Lines(now, lines(&found, chunk * CHUNK)));
            }
        }
        if let Some(there) = &self.places
            && there.lines.len() < there.count
            && self.asked_places <= there.lines.len()
            && self.place_scroll + self.place_fit * 2 > there.lines.len()
        {
            let (from, row) = (there.lines.len(), self.marked);
            self.asked_places = from + 1;
            self.poster.run(move || match places(&found, row, from) {
                Some(places) => Message::Places(now, places),
                None => Message::Lines(0, vec![]),
            });
        }
    }

    fn mark(&mut self, cx: Context, row: usize) {
        let Some(found) = self.found.clone() else { return };
        let row = row.min(found.rows.len().saturating_sub(1));
        if row != self.marked || self.places.is_none() {
            (self.marked, self.place_scroll, self.places, self.asked_places) = (row, 0, None, 0);
            let now = self.serial.load(Relaxed);
            if found.results.is_some() {
                self.poster.run(move || match places(&found, row, 0) {
                    Some(places) => Message::Places(now, places),
                    None => Message::Lines(0, vec![]),
                });
            }
        }
        if row < self.scroll {
            self.scroll = row;
        } else if row >= self.scroll + self.fit {
            self.scroll = row + 1 - self.fit;
        }
        cx.redraw();
    }

    fn path(&self) -> Option<PathBuf> {
        Some(self.found.as_ref()?.index.list.folder.join(&*self.chosen()?.path))
    }

    fn open(&self, page: u32) {
        if let Some(path) = self.path() {
            std::thread::spawn(move || open::open(&path, page));
        }
    }

    fn notify(&mut self, cx: Context, words: String) {
        self.notice = Some((words, false));
        cx.timer(NOTICE, 6000);
        cx.redraw();
    }

    fn ask_known(&self) {
        self.poster.run(|| Message::Known(known()));
    }

    fn typed(&mut self) {
        self.problems = false;
        self.search(false);
    }

    fn press(&mut self, cx: Context, hit: Hit, double: bool) {
        match hit {
            Hit::Folder => self.choose(cx),
            Hit::Words => {}
            Hit::Clear => {
                self.words = Field::default();
                self.typed();
            }
            Hit::Settings => {
                self.section = Some(Section::General);
                self.ask_known();
            }
            Hit::Doc(row) => {
                self.mark(cx, row);
                if double {
                    // the page of the line that is shown
                    let page = self.lines.get(&row).map_or(0, |l| l.part);
                    self.open(page);
                }
            }
            Hit::Place(at) if double => {
                let page = self.places.as_ref().and_then(|p| p.lines.get(at)).map_or(0, |l| l.part);
                self.open(page);
            }
            Hit::Place(_) => {}
            Hit::Problems => {
                self.problems = !self.problems;
                self.search(false);
            }
            Hit::Section(section) => (self.section, self.hot) = (Some(section), None),
            Hit::Close => (self.section, self.hot) = (None, None),
            Hit::Theme(choice) => cx.later(move |_| choice.save()),
            Hit::Use(folder) => self.use_folder(cx, folder),
            Hit::Forget(folder) => {
                let mut all = folders();
                all.retain(|f| !same(f, &folder));
                save_folders(&all);
                if self.folder.as_ref().is_some_and(|f| same(f, &folder)) {
                    self.opened += 1;
                    self.serial.fetch_add(1, Relaxed);
                    (self.folder, self.index, self.found, self.worker) = (None, None, None, None);
                    cx.title("Fast Documents");
                }
                self.poster.run(move || {
                    forget(&folder);
                    Message::Known(known())
                });
            }
            Hit::Author => shell::open(update::AUTHOR),
            Hit::Project => shell::open(update::PROJECT),
            Hit::Launcher => apps::open_launcher(),
        }
        cx.redraw();
    }

    fn show_menu(&self, cx: Context, items: Vec<Item<Command>>) {
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(command) = window::menu(hwnd, items) {
                poster.post(Message::Chose(command));
            }
        });
    }

    /// Another folder, in this window. Those from before are one click away.
    fn choose(&mut self, cx: Context) {
        let other = |f: &PathBuf| !self.folder.as_ref().is_some_and(|o| same(o, f));
        let ask = Ask {
            title: "Where are your documents?",
            button: "Search in",
            start: self.folder.clone(),
            create: false,
            before: folders().into_iter().filter(other).collect(),
            files: None,
        };
        self.hot = None;
        self.folders.ask(cx, Message::Folders, ask, ());
    }

    fn right_click(&mut self, cx: Context) {
        match self.hot {
            Some(Hit::Words) => self.show_menu(cx, self.words.menu(Command::Edit)),
            Some(Hit::Doc(row)) => {
                self.mark(cx, row);
                self.show_menu(cx, Self::doc_menu(None));
            }
            Some(Hit::Place(at)) => {
                let line = self.places.as_ref().and_then(|p| p.lines.get(at));
                self.show_menu(cx, Self::doc_menu(line));
            }
            _ => {}
        }
    }

    fn doc_menu(line: Option<&Snippet>) -> Vec<Item<Command>> {
        let mut items = vec![
            Item::new("Open", Command::Open(line.map_or(0, |l| l.part))).symbol("\u{E8E5}"),
            Item::new("Show in its folder", Command::Show).symbol("\u{E838}"),
            Item::line(),
            Item::new("Copy the path", Command::Copy).symbol("\u{E8C8}"),
        ];
        if let Some(line) = line {
            items.push(Item::new("Copy this text", Command::CopyText(line.text.clone())).symbol("\u{E8C8}"));
        }
        items
    }

    fn chose(&mut self, command: Command) {
        match command {
            Command::Open(page) => self.open(page),
            Command::CopyText(text) => shell::copy_text(&text),
            Command::Show => {
                if let Some(path) = self.path() {
                    std::thread::spawn(move || shell::show_in_folder(&path));
                }
            }
            Command::Copy => {
                if let Some(path) = self.path() {
                    shell::copy_text(&path.to_string_lossy());
                }
            }
            Command::Edit(code) => {
                if self.words.edit(code) == Edited::Text {
                    self.typed();
                }
            }
        }
    }

    fn news(&mut self, cx: Context, news: Option<News>) {
        match news {
            Some(News::Total(count)) => self.progress.total = count,
            Some(News::Reading(name)) => self.progress.name = name,
            Some(News::Read) => self.progress.read += 1,
            Some(News::Saved) => self.open_index(),
            Some(News::Error(why)) => self.progress.error = why,
            Some(News::Busy) => cx.timer(WATCH, 3000),
            None => {
                self.worker = None;
                self.checked = Instant::now();
                if self.progress.total > 0 && self.section == Some(Section::Folders) {
                    self.ask_known();
                }
            }
        }
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Index(opened, index) if opened == self.opened => {
                let stay = self.index.is_some();
                self.looked = true;
                if index.is_some() {
                    self.index = index;
                    self.search(stay);
                }
            }
            Message::Found(serial, found, lines, places) if serial == self.serial.load(Relaxed) => {
                (self.places, self.asked_places, self.marked) = (places, 0, found.row);
                self.found = Some(found);
                self.lines = lines.into_iter().collect();
                self.asked = HashSet::from([0]);
                if std::mem::take(&mut self.fresh) {
                    (self.scroll, self.place_scroll) = (0, 0);
                }
            }
            Message::Lines(serial, lines) if serial == self.serial.load(Relaxed) => self.lines.extend(lines),
            Message::Places(serial, more) if serial == self.serial.load(Relaxed) => {
                let doc = self.found.as_ref().and_then(|f| f.rows.get(self.marked)).copied();
                match &mut self.places {
                    Some(places) if places.doc == more.doc => places.lines.extend(more.lines),
                    _ if doc == Some(more.doc) => self.places = Some(more),
                    _ => {}
                }
            }
            Message::News(opened, news) if opened == self.opened => self.news(cx, news),
            Message::Chose(command) => self.chose(command),
            Message::Folders(message) => {
                self.folders.receive(message, cx, Message::Folders);
                return;
            }
            Message::Known(known) => self.known = known,
            Message::Update(update::State::Available(version)) => {
                self.notify(cx, format!("Version {version} is available"));
                self.notice.as_mut().unwrap().1 = true;
            }
            _ => return,
        }
        cx.redraw();
    }

    fn key(&mut self, cx: Context, key: Key) {
        if self.section.is_some() {
            match key.code {
                VK_ESCAPE => self.press(cx, Hit::Close, false),
                VK_TAB => self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift),
                VK_RETURN | VK_SPACE => {
                    if let Some(hit) = self.hot.clone() {
                        self.press(cx, hit, false);
                    }
                }
                _ => return,
            }
            return cx.redraw();
        }
        match key.code {
            VK_O if key.ctrl => self.choose(cx),
            VK_OEM_COMMA if key.ctrl => self.press(cx, Hit::Settings, false),
            VK_L | VK_F if key.ctrl => self.words.select_all(),
            VK_F5 => self.look(cx),
            VK_ESCAPE if self.problems => self.press(cx, Hit::Problems, false),
            VK_ESCAPE if !self.words.is_empty() => self.press(cx, Hit::Clear, false),
            VK_UP => self.mark(cx, self.marked.saturating_sub(1)),
            VK_DOWN => self.mark(cx, self.marked + 1),
            VK_PRIOR => self.mark(cx, self.marked.saturating_sub(self.fit)),
            VK_NEXT => self.mark(cx, self.marked + self.fit),
            VK_RETURN if key.ctrl => self.chose(Command::Show),
            VK_RETURN => self.open(self.lines.get(&self.marked).map_or(0, |l| l.part)),
            _ => {
                if self.words.key(&key) == Edited::Text {
                    self.typed();
                }
            }
        }
        cx.redraw();
    }

    /// The mouse holds a line at the edge of a list, or marks text.
    fn dragged(&mut self, cx: Context, x: f32, y: f32) -> bool {
        let to = |part: f32, count: usize, fit: usize| (part * count.saturating_sub(fit) as f32).round() as usize;
        if let Some(part) = self.line.drag(y) {
            self.scroll = to(part, self.found.as_ref().map_or(0, |f| f.rows.len()), self.fit);
        } else if let Some(part) = self.place_line.drag(y) {
            self.place_scroll = to(part, self.places.as_ref().map_or(0, |p| p.count), self.place_fit);
        } else if !self.words.drag(x) {
            return false;
        }
        cx.redraw();
        true
    }

    fn down(&mut self, cx: Context, x: f32, y: f32, double: bool, notice: bool) {
        if notice {
            self.notice = None;
            return apps::open_launcher();
        }
        if self.line.grab(x, y).or(self.place_line.grab(x, y)).is_some() {
            cx.capture();
            self.dragged(cx, x, y);
            return;
        }
        let Some(hit) = page::hit(&self.spots, x, y) else { return };
        if hit == Hit::Words {
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            self.words.press(x, double, shift);
            cx.capture();
        }
        self.press(cx, hit, double);
    }
}

impl App for Documents {
    type Message = Message;

    fn draw(&mut self, c: &Canvas) -> Result<()> {
        self.paint(c)?;
        self.folders.draw(c)?;
        self.want();
        match &self.notice {
            Some((words, _)) => c.notice(words),
            None => Ok(()),
        }
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        let event = match self.folders.event(event, cx, Message::Folders) {
            Step::App(event) => event,
            Step::Taken => return,
            Step::Chosen(folder, ()) => return self.use_folder(cx, folder),
        };
        match event {
            Event::Message(message) => self.receive(cx, message),
            Event::Key(key) => self.key(cx, key),
            Event::Char(c) => {
                if self.section.is_none() && self.words.typed(c) {
                    self.typed();
                    cx.redraw();
                }
            }
            Event::Move(x, y) => {
                self.mouse = (x, y);
                if self.dragged(cx, x, y) {
                    return;
                }
                let line = self.line.point(x, y) | self.place_line.point(x, y);
                let over = self.line.is_hot() || self.place_line.is_hot();
                let hot = if over { None } else { page::hit(&self.spots, x, y) };
                if hot != self.hot || line {
                    self.hot = hot;
                    cx.redraw();
                }
            }
            Event::Leave => {
                self.line.point(-1.0, -1.0);
                self.place_line.point(-1.0, -1.0);
                self.hot = None;
                cx.redraw();
            }
            Event::Down { button: Button::Back, .. } if self.section.is_some() => self.press(cx, Hit::Close, false),
            Event::Down { button: Button::Left, x, y, double } => {
                let notice = self.notice.as_ref().is_some_and(|n| n.1) && inside(&self.notice_area, x, y);
                self.down(cx, x, y, double, notice);
            }
            Event::Up { button: Button::Left, .. } => {
                if self.line.let_go() | self.place_line.let_go() | self.words.let_go() {
                    cx.release();
                    cx.redraw();
                }
            }
            Event::Lost => {
                self.line.let_go();
                self.place_line.let_go();
                self.words.let_go();
            }
            Event::Up { button: Button::Right, x, y } => {
                self.hot = page::hit(&self.spots, x, y);
                self.right_click(cx);
            }
            Event::Wheel { by, .. } if self.section.is_none() => {
                if inside(&self.list_area, self.mouse.0, self.mouse.1) {
                    let count = self.found.as_ref().map_or(0, |f| f.rows.len());
                    self.scroll = self.wheel.scroll(by, self.scroll, count, self.fit);
                } else {
                    let count = self.places.as_ref().map_or(0, |p| p.count);
                    self.place_scroll = self.wheel.scroll(by, self.place_scroll, count, self.place_fit);
                }
                cx.redraw();
            }
            Event::Timer(NOTICE) => {
                cx.stop_timer(NOTICE);
                self.notice = None;
                cx.redraw();
            }
            Event::Timer(WATCH) => {
                if self.place().and_then(|p| index::stamp(&p)) != self.stamp {
                    self.open_index();
                }
                self.look(cx);
            }
            // back in front: perhaps there is something new
            Event::Active(true) if self.checked.elapsed() > Duration::from_secs(5) => self.look(cx),
            Event::Dropped(files) => {
                if let Some(folder) = files.into_iter().next() {
                    self.use_folder(cx, folder);
                }
            }
            Event::Settings => cx.redraw(),
            _ => {}
        }
    }

    fn draggable(&self, x: f32, y: f32) -> bool {
        page::hit(&self.spots, x, y).is_none()
    }
}

/// "3 documents".
fn counted(count: usize) -> String {
    text::plural(count as u64, "document")
}

fn main() {
    let mut arguments = std::env::args_os().skip(1);
    let first = arguments.next();
    match first.as_ref().and_then(|a| a.to_str()) {
        Some(work::SWITCH) => return work::run(arguments),
        Some("--time") => return time::run(arguments),
        _ => {}
    }
    let start = first.map(PathBuf::from).filter(|p| p.exists());
    let options = Options { name: "Fast Documents", key: KEY, size: (1180, 780), smallest: (820, 520), video: false };
    window::run(options, |cx, canvas| Documents::new(cx, canvas, start))
}
