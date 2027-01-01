//! Fast Notepad: a text editor with tabs. `text.rs` is a text of any size, `doc.rs` a document with carets and undo,
//! `layout.rs` its rows and colours, `editor.rs` what the keyboard and the mouse do in it, `file.rs` reads and writes,
//! `session.rs` keeps what isn't saved. This file is the window; `view.rs` draws it.
#![windows_subsystem = "windows"]

mod cells;
mod doc;
mod editor;
mod file;
mod find;
mod lang;
mod layout;
mod lines;
mod session;
mod text;
mod view;

use std::collections::HashMap;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use fast_common::canvas::{Canvas, Image, Rect};
use fast_common::folders::{self, Ask, Files, Folders, Step};
use fast_common::page::{self, Spot};
use fast_common::settings::{KEEP, NUMBERS, SPACES, TAB, WRAP};
use fast_common::text::{Edited, Field, plural};
use fast_common::theme::Choice;
use fast_common::window::{self, App, Busy, Button, Cx, Event, Item, Key, Options};
use fast_common::{apps, dialog, notepad, registry, shell, update};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

use doc::{Doc, Kind, Sel};
use editor::{Editor, Reveal};
use file::{ENCODINGS, Encoding, Ends, Fault, Loaded, Stamp};
use find::{Found, Query};
use lines::{TOOLS, Tool};
use session::{Kept, Session, Tab};
use text::Text;

const KEY: &str = "Software\\Akulav\\Fast Notepad";
const RECENT: &str = "Recent";
const ZOOM: &str = "Size";
const NOTICE: usize = 1;
/// Time to write down what isn't saved.
const KEEPING: usize = 2;
/// The mouse selects beyond the edge of the window.
const BEYOND: usize = 3;
/// How long the window waits for something that is nearly always done at once.
const AT_ONCE: Duration = Duration::from_millis(40);
/// Closed tabs that can be brought back.
const CLOSED: usize = 20;
const SIZES: (u32, u32, u32) = (8, 14, 48);

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
enum Section {
    General,
    Keys,
    About,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Focus {
    Text,
    Find,
    With,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Menu,
    Tab(usize),
    CloseTab(usize),
    /// All of them, if there is no room.
    Tabs,
    New,
    Search,
    Settings,
    // the line at the bottom
    Place,
    Lang,
    Encoding,
    Ends,
    Zoom,
    Wrap,
    // finding
    Find,
    With,
    Case,
    Whole,
    Regex,
    Everywhere,
    Previous,
    Next,
    Replace,
    ReplaceAll,
    More,
    EndFind,
    // the file was changed by another program
    Load,
    Mine,
    // the panel over the window
    Answer(usize),
    Line,
    /// Something that only covers what is behind it.
    Nothing,
    Go,
    Cancel,
    // settings
    Section(Section),
    Close,
    Theme(Choice),
    Set(usize, u32),
    Notepad,
    Defaults,
    Author,
    Project,
    Launcher,
}

#[derive(Clone, Debug)]
enum Command {
    New,
    Open,
    Recent,
    File(PathBuf),
    Forget,
    Save,
    SaveAs,
    SaveAll,
    Close(u64),
    Others(u64),
    Reopen,
    Show(u64),
    CopyPath(u64),
    Folder(u64),
    Find,
    Replace,
    GoTo,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    All,
    Date,
    Tools,
    Tool(Tool),
    Duplicate,
    DeleteLines,
    Move(bool),
    Comment,
    Join,
    Lang(&'static str),
    Read(Encoding),
    Write(Encoding),
    Ends(Ends),
    Size(u32),
    FieldKey(VIRTUAL_KEY),
}

/// How saving ended, if it didn't work.
enum Wrong {
    /// Another program wrote into the file meanwhile.
    Outside,
    /// Some letters don't exist in the encoding.
    Letters,
    Other(io::Error),
}

enum Message {
    Folders(folders::Message),
    Loaded {
        id: u64,
        result: io::Result<Loaded>,
    },
    /// What was not saved before the window was closed.
    Restored {
        id: u64,
        result: io::Result<Text>,
    },
    Saved {
        id: u64,
        state: u64,
        way: Way,
        result: std::result::Result<Option<Stamp>, Wrong>,
    },
    SaveTo(u64, PathBuf),
    /// The user changed their mind about where to save.
    Stopped,
    OpenFiles(Vec<PathBuf>),
    Found {
        id: u64,
        found: Found,
    },
    Replaced {
        id: u64,
        version: u64,
        result: Option<(usize, Range<usize>, Text)>,
    },
    Tool {
        id: u64,
        version: u64,
        range: Range<usize>,
        new: Text,
    },
    /// How the files of the open documents are now.
    Stamps(Vec<(u64, Option<Stamp>)>),
    Stored(io::Result<()>),
    Chose(Command),
    Update(update::State),
}

/// Where a document is written, and how.
#[derive(Clone)]
struct Way {
    path: PathBuf,
    encoding: Encoding,
    ends: Ends,
}

type Context<'a> = &'a Cx<Message>;

/// What a button of a question does.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Answer {
    /// Save, and then go on with what was asked for.
    Save(u64),
    /// Only save it.
    Again(u64),
    Discard(u64),
    SaveAll,
    DiscardAll,
    /// Whatever the file says now, or whatever is lost.
    Anyway(u64),
    AsUtf8(u64),
    SaveAs(u64),
    Cancel,
}

enum Panel {
    Ask { title: String, words: String, answers: Vec<(&'static str, Answer)> },
    GoTo(Field),
}

/// What goes on once a document is saved.
#[derive(Clone, Copy, PartialEq)]
enum After {
    Close(u64),
    Leave,
}

#[derive(Default)]
struct Finder {
    words: Field,
    with: Field,
    query: Query,
    /// The line for replacing is there too.
    replacing: bool,
    everywhere: bool,
    /// What is wrong with a regular expression.
    wrong: String,
    /// Where the search began: the first place after it is shown while one types. None once one went on.
    from: Option<usize>,
    /// For which version and words each document is being searched.
    running: HashMap<u64, (u64, Query)>,
}

struct Notepad {
    docs: Vec<Doc>,
    at: usize,
    last_id: u64,
    /// Counts the documents without a file.
    news: usize,
    closed: Vec<Doc>,
    editor: Editor,
    focus: Focus,
    finder: Option<Finder>,
    /// What was looked for last.
    last: Query,
    last_with: String,
    /// Counts the searches: an older one can stop.
    searches: Arc<AtomicU64>,
    panel: Option<Panel>,
    section: Option<Section>,
    after: Option<After>,
    /// The user said that what isn't saved may go.
    discard: bool,
    session: Option<Arc<Session>>,
    orders: u64,
    /// Replacing in all tabs: how many are still to come, and what was replaced in which.
    replacing: (usize, usize, Vec<String>),
    /// What the session was told last, and if it is about to be told again.
    told: u64,
    waiting: bool,
    /// The tab that is being moved.
    moved: Option<(usize, f32)>,
    tab_width: f32,
    /// The first one there is room for.
    first_tab: usize,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    mouse: (f32, f32),
    icon: Option<Image>,
    folders: Folders<()>,
    notice: Option<(String, bool)>,
    notice_area: Rect,
    title: String,
    /// Started to measure how long the first picture takes.
    timed: bool,
}

impl Notepad {
    fn new(cx: Context, canvas: &Canvas, start: Start, session: Option<Session>) -> Self {
        let mut app = Notepad {
            docs: Vec::new(),
            at: 0,
            last_id: 0,
            news: 0,
            closed: Vec::new(),
            editor: Editor::default(),
            focus: Focus::Text,
            finder: None,
            last: Query::default(),
            last_with: String::new(),
            searches: Default::default(),
            panel: None,
            section: None,
            after: None,
            discard: false,
            session: session.map(Arc::new),
            orders: 0,
            replacing: Default::default(),
            told: 0,
            waiting: false,
            moved: None,
            tab_width: 1.0,
            first_tab: 0,
            spots: Vec::new(),
            hot: None,
            mouse: (-1.0, -1.0),
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-notepad.ico")),
            folders: Folders::default(),
            notice: None,
            notice_area: canvas.notice_box(),
            title: String::new(),
            timed: start.timed,
        };
        app.editor.size = registry::read_number(KEY, ZOOM).unwrap_or(SIZES.1).clamp(SIZES.0, SIZES.2);
        app.settings();
        if let Some(session) = app.session.clone() {
            let (tabs, at) = session.load();
            tabs.into_iter().for_each(|tab| app.bring_back(tab));
            app.at = at.min(app.docs.len().saturating_sub(1));
        }
        if !start.files.is_empty() {
            app.open(cx, start.files);
        }
        if app.docs.is_empty() {
            app.new_doc();
        }
        app.show(cx, app.at);
        app.told = app.signature();
        cx.accept_files();
        cx.poster.run(|| Message::Update(update::soon()));
        app
    }

    fn settings(&mut self) {
        self.editor.wrap = WRAP.on();
        self.editor.numbers = NUMBERS.on();
        self.editor.spaces = SPACES.on();
    }

    fn doc(&mut self) -> &mut Doc {
        &mut self.docs[self.at]
    }

    fn of(&mut self, id: u64) -> Option<&mut Doc> {
        self.docs.iter_mut().find(|d| d.id == id)
    }

    fn say(&mut self, cx: Context, words: impl Into<String>) {
        self.notice = Some((words.into(), false));
        cx.timer(NOTICE, 5000);
        cx.redraw();
    }

    /// Does something on a thread. What is done at once is used at once: nothing flickers for a small file, and nothing
    /// hangs for a large one.
    fn soon(&mut self, cx: Context, wait: Duration, work: impl FnOnce() -> Message + Send + 'static) {
        let slot = Arc::new((Mutex::new((None, false)), Condvar::new()));
        let (theirs, poster) = (slot.clone(), cx.poster.clone());
        std::thread::spawn(move || {
            let done = work();
            let mut slot = theirs.0.lock().unwrap();
            if slot.1 {
                poster.post(done);
            } else {
                slot.0 = Some(done);
                theirs.1.notify_one();
            }
        });
        let Ok((mut now, _)) = slot.1.wait_timeout_while(slot.0.lock().unwrap(), wait, |s| s.0.is_none()) else {
            return;
        };
        // from now on it comes as a message
        now.1 = true;
        let done = now.0.take();
        drop(now);
        if let Some(done) = done {
            self.receive(cx, done);
        }
    }

    // ---- documents ----

    fn add(&mut self, name: String) -> &mut Doc {
        self.last_id += 1;
        self.docs.push(Doc::new(self.last_id, name));
        self.docs.last_mut().unwrap()
    }

    fn new_doc(&mut self) {
        // the lowest number that is free
        let mut number = 1;
        while self.docs.iter().any(|d| d.path.is_none() && d.name == format!("New {number}")) {
            number += 1;
        }
        self.news += 1;
        self.add(format!("New {number}"));
        self.at = self.docs.len() - 1;
        self.editor.reveal = Reveal::Near;
    }

    /// A tab of the last time. It is read when somebody looks at it.
    fn bring_back(&mut self, tab: Tab) {
        let mut doc = Doc::new(tab.id, tab.name.clone());
        self.last_id = self.last_id.max(tab.id);
        (doc.encoding, doc.ends, doc.stamp) = (tab.encoding(), tab.ends(), tab.stamp());
        doc.lang = lang::by_name(&tab.lang);
        doc.sels = vec![Sel::new(tab.anchor, tab.head)];
        doc.top = (tab.line, 0);
        doc.path = tab.path;
        (doc.loading, doc.waiting) = (true, true);
        if tab.unsaved {
            doc.unsaved();
        }
        self.docs.push(doc);
    }

    /// Brings a tab to the front.
    fn show(&mut self, cx: Context, at: usize) {
        let before = self.at;
        self.at = at.min(self.docs.len() - 1);
        if self.at != before {
            self.found_it();
        }
        self.editor.let_go();
        let id = self.doc().id;
        self.read(cx, id);
        cx.redraw();
    }

    /// Reads one that waits.
    fn read(&mut self, cx: Context, id: u64) {
        let session = self.session.clone();
        let Some(doc) = self.of(id).filter(|d| d.waiting) else { return };
        doc.waiting = false;
        let (path, encoding) = (doc.path.clone(), doc.encoding);
        if doc.changed() {
            if let Some(session) = session {
                self.soon(cx, AT_ONCE, move || Message::Restored { id, result: session.text(id).map(Text::new) });
            }
        } else if let Some(path) = path {
            self.soon(cx, AT_ONCE, move || Message::Loaded { id, result: file::read(&path, Some(encoding)) });
        } else {
            doc.loading = false; // there was nothing in it
        }
    }

    fn open(&mut self, cx: Context, files: Vec<PathBuf>) {
        for path in files {
            if path.is_dir() {
                self.say(cx, format!("{} is a folder.", path.display()));
                continue;
            }
            let same = |d: &Doc| d.path.as_ref().is_some_and(|p| same_path(p, &path));
            if let Some(at) = self.docs.iter().position(same) {
                self.at = at;
                continue;
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            // an empty one that nobody wrote into makes room
            let empty = self.docs.get(self.at).filter(|d| d.untouched()).map(|d| d.id);
            let there = !matches!(path.try_exists(), Ok(false));
            let doc = self.add(name.clone());
            (doc.path, doc.lang) = (Some(path.clone()), lang::of_name(&name));
            let id = doc.id;
            if there {
                doc.loading = true;
                self.remember(&path);
                self.soon(cx, AT_ONCE, move || Message::Loaded { id, result: file::read(&path, None) });
            } else {
                // it is made when it is saved
                doc.unsaved();
            }
            if let Some(empty) = empty {
                self.docs.retain(|d| d.id != empty);
            }
            self.at = self.docs.iter().position(|d| d.id == id).unwrap_or(self.docs.len().saturating_sub(1));
            self.editor.reveal = Reveal::Near;
        }
        if self.docs.is_empty() {
            self.new_doc();
        }
        self.show(cx, self.at);
    }

    fn recent() -> Vec<PathBuf> {
        let all = registry::read_text(KEY, RECENT).unwrap_or_default();
        all.split('|').filter(|p| !p.is_empty()).map(PathBuf::from).collect()
    }

    fn remember(&self, path: &Path) {
        if window::aside().is_some() {
            return;
        }
        let mut all = Self::recent();
        all.retain(|p| !same_path(p, path));
        all.insert(0, path.to_path_buf());
        all.truncate(15);
        let all: Vec<_> = all.iter().filter_map(|p| p.to_str()).collect();
        registry::write_text(KEY, RECENT, &all.join("|"));
    }

    /// A file was read.
    fn loaded(&mut self, cx: Context, id: u64, result: io::Result<Loaded>) {
        let Some(doc) = self.of(id) else { return };
        doc.loading = false;
        match result {
            Ok(file) => {
                (doc.encoding, doc.ends, doc.stamp) = (file.encoding, file.ends, file.stamp);
                (doc.damaged, doc.outside) = (file.damaged, false);
                doc.replace_all(file.text);
                if file.mixed {
                    let name = doc.title();
                    let ends = doc.ends.name();
                    self.say(cx, format!("Not every line in {name} ends the same way. New ones get {ends}."));
                }
            }
            Err(e) => {
                let name = doc.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                // one that was open before keeps what it says; a new one goes again
                if doc.text.is_empty() {
                    self.remove(cx, id);
                }
                self.say(cx, format!("{name} can’t be read: {}", plainly(&e)));
            }
        }
        cx.redraw();
    }

    fn restored(&mut self, cx: Context, id: u64, result: io::Result<Text>) {
        let Some(doc) = self.of(id) else { return };
        match result {
            Ok(text) => {
                doc.loading = false;
                doc.replace_all(text);
                doc.unsaved();
                let state = doc.state();
                if let Some(session) = &self.session {
                    session.known(id, state);
                }
                self.ask_stamps(cx);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && doc.path.is_some() => {
                // never written down: what the file says is all there is
                (doc.waiting, doc.loading) = (false, true);
                let (path, encoding) = (doc.path.clone().unwrap(), doc.encoding);
                self.soon(cx, AT_ONCE, move || Message::Loaded { id, result: file::read(&path, Some(encoding)) });
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => doc.loading = false,
            Err(e) => {
                doc.waiting = true;
                self.say(cx, format!("What wasn’t saved can’t be read: {}", plainly(&e)));
            }
        }
        cx.redraw();
    }

    /// Takes a tab away.
    fn remove(&mut self, cx: Context, id: u64) {
        let Some(at) = self.docs.iter().position(|d| d.id == id) else { return };
        let doc = self.docs.remove(at);
        if !doc.untouched() && !doc.loading {
            self.closed.push(doc);
            if self.closed.len() > CLOSED {
                self.closed.remove(0);
            }
            // a large one is read again if it is wanted
            for doc in &mut self.closed {
                if doc.text.len() > 32 << 20 && !doc.changed() {
                    doc.replace_all(Text::default());
                    (doc.loading, doc.waiting) = (true, true);
                }
            }
        }
        if self.at > at || self.at == self.docs.len() {
            self.at = self.at.saturating_sub(1);
        }
        if self.docs.is_empty() {
            self.new_doc();
        }
        self.show(cx, self.at);
    }

    /// Takes a tab away because the user wants it gone. The last one takes the window with it.
    fn done_with(&mut self, cx: Context, id: u64) {
        if self.docs.len() == 1 && self.docs[0].id == id {
            self.discard = true;
            return cx.close();
        }
        self.remove(cx, id);
    }

    /// Closes a tab, or asks first.
    fn close(&mut self, cx: Context, id: u64) {
        let Some(at) = self.docs.iter().position(|d| d.id == id) else { return };
        let doc = &self.docs[at];
        if !doc.changed() || doc.path.is_none() && doc.text.is_empty() && !doc.loading {
            return self.done_with(cx, id);
        }
        let title = format!("Save {}?", short(&doc.title()));
        self.show(cx, at);
        let words = "What you wrote is not in the file yet.".into();
        let answers = vec![("Save", Answer::Save(id)), ("Don’t save", Answer::Discard(id)), ("Cancel", Answer::Cancel)];
        self.panel = Some(Panel::Ask { title, words, answers });
    }

    // ---- saving ----

    fn save(&mut self, cx: Context, id: u64) {
        let Some(doc) = self.of(id).filter(|d| !d.loading) else { return };
        let Some(path) = doc.path.clone() else { return self.save_as(cx, id) };
        if doc.damaged {
            let words = "Some of it is no text, or in another encoding. Saved like this, those parts are lost.".into();
            return self.ask(
                "Save it anyway?",
                words,
                vec![("Save as…", Answer::SaveAs(id)), ("Save anyway", Answer::Anyway(id)), ("Cancel", Answer::Cancel)],
            );
        }
        let (way, stamp) = (Way { path, encoding: doc.encoding, ends: doc.ends }, doc.stamp);
        self.write(cx, id, way, Some(stamp));
    }

    /// `stamp`: how the file must be, if that matters.
    fn write(&mut self, cx: Context, id: u64, way: Way, stamp: Option<Option<Stamp>>) {
        let Some(doc) = self.of(id).filter(|d| !d.loading) else { return };
        if doc.saving {
            doc.again = true;
            return;
        }
        doc.saving = true;
        let (text, state, busy) = (doc.text.clone(), doc.state(), Busy::start());
        cx.poster.run(move || {
            let _busy = busy;
            let now = Stamp::of(&way.path);
            let result = if stamp.is_some_and(|before| now.is_some() && now != before) {
                Err(Wrong::Outside)
            } else {
                file::write(&way.path, &text, way.encoding, way.ends).map_err(|e| match e {
                    Fault::Letters => Wrong::Letters,
                    Fault::Io(e) => Wrong::Other(e),
                })
            };
            Message::Saved { id, state, way, result }
        });
    }

    fn save_as(&mut self, cx: Context, id: u64) {
        let Some(doc) = self.of(id).filter(|d| !d.loading) else { return };
        let mut name = doc.title();
        if doc.path.is_none() {
            // what the first line says, as far as a file can be called so
            let first = doc.text.string(0..doc.text.round(200));
            let first = first.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(&name);
            let good: String =
                first.chars().filter(|c| !"\\/:*?\"<>|".contains(*c) && !c.is_control()).take(40).collect();
            name = format!("{}.txt", if good.trim().is_empty() { "Text" } else { good.trim().trim_end_matches('.') });
        }
        let start = doc.path.as_ref().and_then(|p| p.to_str()).map_or(name, str::to_string);
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            let kinds = [("All files", "*.*"), ("Text", "*.txt")];
            let chosen = dialog::save(hwnd, "Save as", &start, &kinds);
            poster.post(chosen.map_or(Message::Stopped, |path| Message::SaveTo(id, path)));
        });
    }

    fn saved(&mut self, cx: Context, id: u64, state: u64, way: Way, result: std::result::Result<Option<Stamp>, Wrong>) {
        let Some(doc) = self.of(id) else { return };
        doc.saving = false;
        let again = std::mem::take(&mut doc.again);
        let wrong = match result {
            Ok(stamp) => {
                let renamed = doc.path.as_ref() != Some(&way.path);
                (doc.encoding, doc.ends, doc.stamp) = (way.encoding, way.ends, stamp);
                (doc.outside, doc.damaged) = (false, false);
                doc.saved_as(state);
                if renamed {
                    doc.lang = lang::of_name(&way.path.file_name().unwrap_or_default().to_string_lossy());
                    doc.path = Some(way.path.clone());
                    self.remember(&way.path);
                }
                if again && self.of(id).is_some_and(|d| d.changed()) {
                    self.save(cx, id);
                } else {
                    self.go_on(cx);
                }
                return cx.redraw();
            }
            Err(wrong) => wrong,
        };
        let name = short(&way.path.file_name().unwrap_or_default().to_string_lossy());
        if let Some(at) = self.docs.iter().position(|d| d.id == id) {
            self.show(cx, at);
        }
        let (title, words, first) = match wrong {
            Wrong::Outside => (
                format!("{name} was changed meanwhile"),
                "Another program wrote into the file after it was opened here. Saving now replaces that.".to_string(),
                ("Replace it", Answer::Anyway(id)),
            ),
            Wrong::Letters => (
                format!("{} doesn’t have all of these letters", way.encoding.name()),
                "UTF-8 has every letter there is, and nearly every program reads it.".to_string(),
                ("Save as UTF-8", Answer::AsUtf8(id)),
            ),
            Wrong::Other(e) => (format!("{name} could not be saved"), plainly(&e), ("Try again", Answer::Again(id))),
        };
        self.ask(&title, words, vec![first, ("Save as…", Answer::SaveAs(id)), ("Cancel", Answer::Cancel)]);
        cx.redraw();
    }

    fn ask(&mut self, title: &str, words: String, answers: Vec<(&'static str, Answer)>) {
        self.section = None;
        self.panel = Some(Panel::Ask { title: title.into(), words, answers });
    }

    fn answer(&mut self, cx: Context, answer: Answer) {
        self.panel = None;
        let way = |doc: &Doc, encoding| doc.path.clone().map(|path| Way { path, encoding, ends: doc.ends });
        match answer {
            Answer::Save(id) => {
                self.after = Some(After::Close(id));
                self.save(cx, id);
            }
            Answer::Again(id) => self.save(cx, id),
            Answer::Discard(id) => self.done_with(cx, id),
            Answer::SaveAll => {
                self.after = Some(After::Leave);
                self.go_on(cx);
            }
            Answer::DiscardAll => {
                self.discard = true;
                cx.close();
            }
            Answer::Anyway(id) => {
                if let Some(way) = self.of(id).and_then(|d| way(d, d.encoding)) {
                    self.write(cx, id, way, None);
                }
            }
            Answer::AsUtf8(id) => {
                if let Some(way) = self.of(id).and_then(|d| way(d, Encoding::Utf8)) {
                    self.write(cx, id, way, None);
                }
            }
            Answer::SaveAs(id) => self.save_as(cx, id),
            Answer::Cancel => self.after = None,
        }
    }

    /// Something was saved: what was it for?
    fn go_on(&mut self, cx: Context) {
        match self.after {
            Some(After::Close(id)) => {
                if self.of(id).is_none_or(|d| !d.changed()) {
                    self.after = None;
                    self.done_with(cx, id);
                }
            }
            Some(After::Leave) => match self.docs.iter().find(|d| needs_saving(d)).map(|d| d.id) {
                Some(id) => {
                    self.read(cx, id);
                    if self.of(id).is_some_and(|d| d.loading) {
                        self.after = None;
                        return self.say(cx, "Not everything is read yet. Try it once more in a moment.");
                    }
                    self.save(cx, id);
                }
                None => cx.close(),
            },
            None => {}
        }
    }

    fn save_all(&mut self, cx: Context) {
        let all: Vec<u64> = self.docs.iter().filter(|d| d.path.is_some() && d.changed()).map(|d| d.id).collect();
        for id in all {
            self.save(cx, id);
        }
        if self.docs.iter().any(|d| d.path.is_none() && needs_saving(d)) {
            self.say(cx, "What has no file yet stays as it is: Ctrl+S gives it one.");
        }
    }

    // ---- what isn't saved ----

    /// Changes with everything that the session writes down.
    fn signature(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        for d in &self.docs {
            (d.id, d.state(), d.changed(), &d.path, d.lang.name, d.encoding.number(), d.ends as u32).hash(&mut hash);
        }
        hash.finish()
    }

    fn snapshot(&self) -> Vec<(Tab, Kept)> {
        let tab = |d: &Doc| {
            let sel = d.main();
            let unsaved = needs_saving(d);
            let tab = Tab {
                id: d.id,
                name: d.name.clone(),
                path: d.path.clone(),
                encoding: d.encoding.number(),
                ends: d.ends as u32,
                lang: d.lang.name.into(),
                anchor: sel.anchor,
                head: sel.head,
                line: d.top.0,
                stamp: d.stamp.map(Stamp::numbers),
                unsaved,
            };
            (tab, (unsaved && !d.loading).then(|| (d.state(), d.text.clone())))
        };
        self.docs.iter().filter(|d| !d.untouched()).map(tab).collect()
    }

    /// The front one among those that are kept.
    fn front(&self) -> usize {
        self.docs[..self.at].iter().filter(|d| !d.untouched()).count()
    }

    /// Writes down what isn't saved, as soon as that is fair to the disk.
    fn keep(&mut self, cx: Context) {
        let Some(session) = self.session.clone().filter(|_| KEEP.on()) else { return };
        let size = self.docs.iter().filter(|d| needs_saving(d)).map(|d| d.text.len() as u64).sum();
        match session.wait(size) {
            Some(Duration::ZERO) => {}
            Some(wait) => {
                self.waiting = true;
                return cx.timer(KEEPING, wait.as_millis() as u32 + 100);
            }
            None => return,
        }
        self.told = self.signature();
        self.orders += 1;
        let (order, tabs, at) = (self.orders, self.snapshot(), self.front());
        cx.poster.run(move || Message::Stored(session.store(order, tabs, at)));
    }

    /// Other programs may have written into the files.
    fn ask_stamps(&mut self, cx: Context) {
        let files: Vec<(u64, PathBuf)> = self
            .docs
            .iter()
            .filter(|d| d.stamp.is_some() && !d.loading && !d.saving)
            .filter_map(|d| Some((d.id, d.path.clone()?)))
            .collect();
        if !files.is_empty() {
            cx.poster.run(move || Message::Stamps(files.into_iter().map(|(id, p)| (id, Stamp::of(&p))).collect()));
        }
    }

    fn stamps(&mut self, cx: Context, now: Vec<(u64, Option<Stamp>)>) {
        for (id, stamp) in now {
            let Some(doc) = self.of(id).filter(|d| !d.loading && !d.saving) else { continue };
            match stamp {
                _ if stamp == doc.stamp => {}
                // gone: what is here is all there is of it
                None if !doc.changed() => doc.unsaved(),
                None => {}
                Some(_) if doc.changed() => doc.outside = true,
                Some(_) => self.reload(cx, id, None),
            }
        }
        cx.redraw();
    }

    /// Reads a file again, as another encoding if one is given.
    fn reload(&mut self, cx: Context, id: u64, encoding: Option<Encoding>) {
        let Some(doc) = self.of(id).filter(|d| !d.loading) else { return };
        let (Some(path), encoding) = (doc.path.clone(), encoding.unwrap_or(doc.encoding)) else { return };
        doc.loading = true;
        self.soon(cx, AT_ONCE, move || Message::Loaded { id, result: file::read(&path, Some(encoding)) });
    }

    // ---- finding ----

    fn find(&mut self, cx: Context, replacing: bool) {
        let doc = &mut self.docs[self.at];
        let sel = doc.main();
        let marked = sel.range();
        let one_line = marked.len() < 300 && doc.text.line_of(marked.start) == doc.text.line_of(marked.end);
        let words = (one_line && !marked.is_empty()).then(|| doc.text.string(marked.clone()));
        let finder = self.finder.get_or_insert_with(|| Finder {
            words: Field::new(&self.last.words),
            with: Field::new(&self.last_with),
            query: self.last.clone(),
            ..Finder::default()
        });
        finder.replacing |= replacing;
        if let Some(words) = words {
            finder.words = Field::new(&words);
        }
        finder.words.select_all();
        finder.from = Some(marked.start);
        self.focus = Focus::Find;
        self.searched(cx);
    }

    fn end_find(&mut self, cx: Context) {
        self.searches.fetch_add(1, Relaxed);
        if let Some(finder) = self.finder.take() {
            (self.last, self.last_with) = (finder.query, finder.with.text());
        }
        self.docs.iter_mut().for_each(|d| d.found = None);
        self.focus = Focus::Text;
        cx.redraw();
    }

    /// The words, or how they are looked for, changed.
    fn searched(&mut self, cx: Context) {
        let Some(finder) = &mut self.finder else { return };
        finder.query.words = finder.words.text();
        finder.wrong = finder.query.compile().err().unwrap_or_default();
        finder.running.clear();
        self.searches.fetch_add(1, Relaxed);
        if finder.from.is_none() {
            finder.from = Some(self.docs[self.at].main().range().start);
        }
        self.search_on(cx);
        cx.redraw();
    }

    /// Looks through every document that changed since, or wasn't searched yet.
    fn search_on(&mut self, cx: Context) {
        let Some(finder) = &self.finder else { return };
        let (query, everywhere) = (finder.query.clone(), finder.everywhere);
        let front = self.docs[self.at].id;
        if everywhere {
            let waiting: Vec<u64> = self.docs.iter().filter(|d| d.waiting).map(|d| d.id).collect();
            waiting.into_iter().for_each(|id| self.read(cx, id));
        }
        let mut wanted = Vec::new();
        for doc in &mut self.docs {
            if doc.loading || !everywhere && doc.id != front {
                continue;
            }
            let known = doc.found.as_ref().is_some_and(|f| f.version == doc.version && f.query == query);
            let now = (doc.version, query.clone());
            let Some(finder) = &mut self.finder else { return };
            if !known && finder.running.get(&doc.id) != Some(&now) {
                finder.running.insert(doc.id, now);
                wanted.push((doc.id, doc.version, doc.text.clone()));
            }
        }
        for (id, version, text) in wanted {
            let (query, searches) = (query.clone(), self.searches.clone());
            let number = searches.load(Relaxed);
            let wait = if text.len() < 2 << 20 { AT_ONCE } else { Duration::ZERO };
            self.soon(cx, wait, move || {
                let places = query.all(&text, || searches.load(Relaxed) != number);
                Message::Found { id, found: Found { version, query, places } }
            });
        }
    }

    fn found(&mut self, cx: Context, id: u64, found: Found) {
        let Some(finder) = &mut self.finder else { return };
        if finder.running.get(&id).is_some_and(|r| r.0 == found.version && r.1 == found.query) {
            finder.running.remove(&id);
        }
        if found.query != finder.query {
            return;
        }
        let from = finder.from;
        let front = self.docs[self.at].id == id;
        let Some(doc) = self.of(id).filter(|d| d.version == found.version) else { return };
        // while one types, the first place from where it began is shown
        if front && let Some(from) = from {
            let at = found.from(from);
            match found.places.get(at).or(found.places.first()).cloned() {
                Some(place) => {
                    doc.select(vec![Sel::new(place.start, place.end)]);
                    self.editor.reveal = Reveal::Middle;
                }
                None => doc.select(vec![Sel::at(doc.text.round(from))]),
            }
        }
        if let Some(doc) = self.of(id) {
            doc.found = Some(found);
        }
        cx.redraw();
    }

    /// The next place, in the next document if there are no more in this one.
    fn next(&mut self, cx: Context, back: bool) {
        let Some(finder) = &mut self.finder else {
            // F3 without the bar: it comes back with the last words
            if !self.last.words.is_empty() {
                let from = self.doc().main().range().end;
                self.find(cx, false);
                self.focus = Focus::Text;
                if let Some(finder) = &mut self.finder {
                    finder.words = Field::new(&self.last.words);
                    finder.from = Some(from);
                }
                self.searched(cx);
            } else {
                self.find(cx, false);
            }
            return;
        };
        finder.from = None;
        let everywhere = finder.everywhere;
        let sel = self.docs[self.at].main().range();
        let count = self.docs.len();
        for i in 0..=count {
            let step = if back { count - i } else { i };
            let at = (self.at + step) % count;
            if i > 0 && i < count && !everywhere {
                continue;
            }
            let doc = &self.docs[at];
            let Some(found) = doc.found.as_ref().filter(|f| f.version == doc.version) else { continue };
            let places = &found.places;
            let place = match (i, back) {
                (0, false) => {
                    places.get(found.from(if sel.is_empty() { sel.start } else { sel.end.max(sel.start + 1) }))
                }
                (0, true) => found.from(sel.start).checked_sub(1).and_then(|p| places.get(p)),
                (_, false) => places.first(),
                (_, true) => places.last(),
            };
            if let Some(place) = place.cloned() {
                if at != self.at {
                    self.show(cx, at);
                }
                self.doc().select(vec![Sel::new(place.start, place.end)]);
                self.editor.reveal = Reveal::Middle;
                return cx.redraw();
            }
        }
    }

    fn replace(&mut self, cx: Context) {
        let Some(finder) = &mut self.finder else { return };
        finder.from = None;
        let (query, with) = (finder.query.clone(), finder.with.text());
        let doc = &mut self.docs[self.at];
        let place = doc.main().range();
        if let Some(new) = query.replaced(&doc.text, place.clone(), &with, doc.ends) {
            let end = place.start + new.len();
            doc.change(vec![(place, new)], Kind::Other, None);
            doc.select(vec![Sel::at(end)]);
            self.search_on(cx);
        }
        self.next(cx, false);
    }

    fn replace_all(&mut self, cx: Context) {
        let Some(finder) = &mut self.finder else { return };
        finder.from = None;
        let (query, with, everywhere) = (finder.query.clone(), finder.with.text(), finder.everywhere);
        let front = self.docs[self.at].id;
        let wanted = self.docs.iter().filter(|d| !d.loading && (everywhere || d.id == front));
        let wanted: Vec<_> = wanted.map(|d| (d.id, d.version, d.text.clone(), d.ends)).collect();
        self.replacing = (wanted.len(), 0, Vec::new());
        for (id, version, text, ends) in wanted {
            let (query, with) = (query.clone(), with.clone());
            self.soon(cx, AT_ONCE, move || Message::Replaced {
                id,
                version,
                result: query.replace_all(&text, &with, ends),
            });
        }
    }

    fn replaced(&mut self, cx: Context, id: u64, version: u64, result: Option<(usize, Range<usize>, Text)>) {
        self.replacing.0 = self.replacing.0.saturating_sub(1);
        if let Some(doc) = self.of(id)
            && let Some((count, range, new)) = result
        {
            if doc.version != version {
                let words = format!("{} changed meanwhile: nothing was replaced there.", doc.title());
                return self.say(cx, words);
            }
            let name = put_there(doc, range, new);
            self.replacing.1 += count;
            self.replacing.2.push(name);
        }
        let (left, count, names) = &self.replacing;
        if *left == 0 {
            let words = match &names[..] {
                [] => "Nothing to replace.".into(),
                [one] => format!("{} replaced in {one}. Ctrl+Z undoes it.", plural(*count as u64, "place")),
                all => format!(
                    "{} replaced in {} tabs. Ctrl+Z undoes it in each.",
                    plural(*count as u64, "place"),
                    all.len()
                ),
            };
            self.say(cx, words);
        }
    }

    // ---- lines and letters ----

    fn tool(&mut self, cx: Context, tool: Tool) {
        self.found_it();
        let doc = &mut self.docs[self.at];
        if doc.loading {
            return;
        }
        if !tool.whole_lines() {
            if !doc.has_selection() {
                let word = doc.word_at(doc.main().head);
                doc.select(vec![Sel::new(word.start, word.end)]);
            }
            let (mut edits, mut sels, mut moved) = (Vec::new(), Vec::new(), 0);
            for sel in &doc.sels {
                let (range, new) = (sel.range(), tool.apply(&doc.text.string(sel.range()), layout::TAB));
                let start = (range.start as isize + moved) as usize;
                sels.push(Sel::new(start, start + new.len()));
                moved += new.len() as isize - range.len() as isize;
                edits.push((range, Text::new(new)));
            }
            return doc.change(edits, Kind::Other, Some(sels));
        }
        let all = 0..doc.text.len();
        let range = if doc.has_selection() {
            let (first, last) = (doc.selected_lines()[0].0, doc.selected_lines().last().unwrap().1);
            doc.text.line_start(first)..doc.text.line(last).end
        } else {
            all
        };
        let (id, version, text) = (doc.id, doc.version, doc.text.clone());
        self.soon(cx, AT_ONCE, move || {
            let new = Text::new(tool.apply(&text.string(range.clone()), layout::TAB));
            Message::Tool { id, version, range, new }
        });
    }

    fn tooled(&mut self, cx: Context, id: u64, version: u64, range: Range<usize>, new: Text) {
        let Some(doc) = self.of(id) else { return };
        if doc.version != version {
            return self.say(cx, "The text changed meanwhile: nothing was done.");
        }
        let (long, some) = (new.len(), doc.has_selection());
        let same = long == range.len() && doc.text.bytes(range.clone()) == new.bytes(0..long);
        if same {
            return self.say(cx, "There is nothing to do: it is like that already.");
        }
        let sel = if some { Sel::new(range.start, range.start + long) } else { Sel::at(range.start) };
        doc.change(vec![(range, new)], Kind::Other, Some(vec![sel]));
        self.editor.reveal = Reveal::Near;
        cx.redraw();
    }

    // ---- commands ----

    fn show_menu(&self, cx: Context, items: Vec<Item<Command>>) {
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(command) = window::menu(hwnd, items) {
                poster.post(Message::Chose(command));
            }
        });
    }

    fn main_menu(&mut self, cx: Context) {
        let (any, closed) = (!Self::recent().is_empty(), !self.closed.is_empty());
        let item = Item::new;
        self.show_menu(
            cx,
            vec![
                item("New\tCtrl+N", Command::New).symbol("\u{E710}"),
                item("Open…\tCtrl+O", Command::Open).symbol("\u{E8E5}"),
                item("Opened before…", Command::Recent).symbol("\u{E81C}").when(any),
                item("Closed tab again\tCtrl+Shift+T", Command::Reopen).symbol("\u{E7A7}").when(closed),
                Item::line(),
                item("Save\tCtrl+S", Command::Save).symbol("\u{E74E}"),
                item("Save as…\tCtrl+Shift+S", Command::SaveAs).symbol("\u{E792}"),
                item("Save all", Command::SaveAll).symbol("\u{EA35}"),
                Item::line(),
                item("Find\tCtrl+F", Command::Find).symbol("\u{E721}"),
                item("Replace\tCtrl+H", Command::Replace).symbol("\u{E8AB}"),
                item("Go to a line\tCtrl+G", Command::GoTo).symbol("\u{E751}"),
                item("Lines and letters…", Command::Tools).symbol("\u{E8FD}"),
                item("Date and time\tF5", Command::Date).symbol("\u{E787}"),
            ],
        );
    }

    fn text_menu(&mut self, cx: Context) {
        let doc = &self.docs[self.at];
        let (some, undo, redo) = (doc.has_selection(), doc.can_undo(), doc.can_redo());
        let item = Item::new;
        self.show_menu(
            cx,
            vec![
                item("Undo\tCtrl+Z", Command::Undo).symbol("\u{E7A7}").when(undo),
                item("Redo\tCtrl+Y", Command::Redo).symbol("\u{E7A6}").when(redo),
                Item::line(),
                item("Cut\tCtrl+X", Command::Cut).symbol("\u{E8C6}").when(some),
                item("Copy\tCtrl+C", Command::Copy).symbol("\u{E8C8}").when(some),
                item("Paste\tCtrl+V", Command::Paste).symbol("\u{E77F}").when(shell::has_clipboard_text()),
                item("Select all\tCtrl+A", Command::All).symbol("\u{E8B3}"),
                Item::line(),
                item("Lines and letters…", Command::Tools).symbol("\u{E8FD}"),
            ],
        );
    }

    fn tools_menu(&mut self, cx: Context) {
        let comments = !self.docs[self.at].lang.line.is_empty();
        let item = Item::new;
        let mut items = vec![
            item("Write the line once more\tCtrl+D", Command::Duplicate),
            item("Delete the line\tCtrl+L", Command::DeleteLines),
            item("Move the line up\tCtrl+Shift+↑", Command::Move(false)),
            item("Move the line down\tCtrl+Shift+↓", Command::Move(true)),
            item("Join lines\tCtrl+J", Command::Join),
            item("Comment, or no longer\tCtrl+Q", Command::Comment).when(comments),
            Item::line(),
            item("Capital letters\tCtrl+Shift+U", Command::Tool(Tool::Upper)),
            item("Small letters\tCtrl+U", Command::Tool(Tool::Lower)),
            item("Capitals At The Beginning", Command::Tool(Tool::Capitals)),
            Item::line(),
        ];
        items.extend(TOOLS.iter().map(|(tool, name)| item(name, Command::Tool(*tool))));
        self.show_menu(cx, items);
    }

    fn tab_menu(&mut self, cx: Context, at: usize) {
        let Some(doc) = self.docs.get(at) else { return };
        let (id, file) = (doc.id, doc.path.is_some());
        let item = Item::new;
        self.show_menu(
            cx,
            vec![
                item("Close\tCtrl+W", Command::Close(id)).symbol("\u{E711}"),
                item("Close the others", Command::Others(id)).when(self.docs.len() > 1),
                Item::line(),
                item("Copy the path", Command::CopyPath(id)).symbol("\u{E8C8}").when(file),
                item("Show in its folder", Command::Folder(id)).symbol("\u{E838}").when(file),
            ],
        );
    }

    /// A mark before the one that is chosen.
    fn choices(&self, cx: Context, all: Vec<(String, bool, Command)>) {
        let item = |(name, now, command): (String, bool, Command)| {
            Item::new(name, command).symbol(if now { "\u{E73E}" } else { "" })
        };
        self.show_menu(cx, all.into_iter().map(item).collect());
    }

    fn command(&mut self, cx: Context, command: Command) {
        match command {
            Command::New => {
                self.new_doc();
                self.show(cx, self.at);
            }
            Command::Open => {
                let latest = || Self::recent().into_iter().next();
                let near = self.doc().path.clone().or_else(latest);
                let ask = Ask {
                    title: "Open a file",
                    button: "Open",
                    start: near.and_then(|p| p.parent().map(Path::to_path_buf)),
                    create: false,
                    before: Vec::new(),
                    files: Some(Files { what: "files", kinds: &[], previews: false }),
                };
                self.hot = None;
                self.folders.ask(cx, Message::Folders, ask, ());
            }
            Command::Recent => {
                let mut items: Vec<_> = Self::recent()
                    .into_iter()
                    .map(|p| {
                        let folder = p.parent().map(|f| short(&f.to_string_lossy())).unwrap_or_default();
                        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        Item::new(format!("{}\t{folder}", short(&name)), Command::File(p))
                    })
                    .collect();
                items.extend([Item::line(), Item::new("Forget these", Command::Forget).symbol("\u{E74D}")]);
                self.show_menu(cx, items);
            }
            Command::File(path) => self.open(cx, vec![path]),
            Command::Forget => registry::delete_value(KEY, RECENT),
            Command::Save => {
                let id = self.doc().id;
                self.save(cx, id);
            }
            Command::SaveAs => {
                let id = self.doc().id;
                self.save_as(cx, id);
            }
            Command::SaveAll => self.save_all(cx),
            Command::Close(id) => self.close(cx, id),
            Command::Others(id) => {
                let others: Vec<u64> = self.docs.iter().filter(|d| d.id != id).map(|d| d.id).collect();
                let (ask, go): (Vec<u64>, Vec<u64>) =
                    others.into_iter().partition(|id| self.of(*id).is_some_and(|d| needs_saving(d)));
                go.into_iter().for_each(|id| self.remove(cx, id));
                if let Some(at) = self.docs.iter().position(|d| d.id == id) {
                    self.show(cx, at);
                }
                if !ask.is_empty() {
                    self.say(cx, "What isn’t saved stays open.");
                }
            }
            Command::Reopen => {
                let Some(mut doc) = self.closed.pop() else { return };
                // as another document, as the old number may be used again
                self.last_id += 1;
                doc.id = self.last_id;
                doc.edited = 0;
                if let Some(path) = &doc.path
                    && let Some(at) = self.docs.iter().position(|d| d.path.as_ref().is_some_and(|p| same_path(p, path)))
                {
                    self.closed.push(doc);
                    return self.show(cx, at);
                }
                self.docs.push(doc);
                self.show(cx, self.docs.len() - 1);
                self.ask_stamps(cx);
            }
            Command::Show(id) => {
                if let Some(at) = self.docs.iter().position(|d| d.id == id) {
                    self.show(cx, at);
                }
            }
            Command::CopyPath(id) => {
                if let Some(path) = self.of(id).and_then(|d| d.path.clone()) {
                    shell::copy_text(&path.to_string_lossy());
                }
            }
            Command::Folder(id) => {
                if let Some(path) = self.of(id).and_then(|d| d.path.clone()) {
                    cx.later(move |_| shell::show_in_folder(&path));
                }
            }
            Command::Find => self.find(cx, false),
            Command::Replace => self.find(cx, true),
            Command::GoTo => self.panel = Some(Panel::GoTo(Field::default())),
            Command::Undo => self.edit(|d| {
                d.undo();
            }),
            Command::Redo => self.edit(|d| {
                d.redo();
            }),
            Command::Cut => {
                let words = self.doc().copied();
                shell::copy_text(&words);
                self.edit(|d| if d.has_selection() { d.write("", Kind::Other) } else { d.delete_lines() });
            }
            Command::Copy => shell::copy_text(&self.doc().copied()),
            Command::Paste => {
                if let Some(words) = shell::clipboard_text() {
                    self.edit(|d| d.paste(&words));
                }
            }
            Command::All => {
                let doc = self.doc();
                doc.select(vec![Sel::new(0, doc.text.len())]);
            }
            Command::Date => {
                if let Some([y, mo, d, h, mi, _]) = fast_common::text::to_local(std::time::SystemTime::now()) {
                    self.edit(|doc| doc.write(&format!("{y}-{mo:02}-{d:02} {h:02}:{mi:02}"), Kind::Other));
                }
            }
            Command::Tools => self.tools_menu(cx),
            Command::Tool(tool) => self.tool(cx, tool),
            Command::Duplicate => self.edit(Doc::duplicate),
            Command::DeleteLines => self.edit(Doc::delete_lines),
            Command::Move(down) => self.edit(|d| {
                d.move_lines(down);
            }),
            Command::Comment => {
                let done = !self.doc().loading && self.doc().comment();
                if !done {
                    self.say(cx, "This language has no comments of that kind.");
                }
            }
            Command::Join => self.edit(Doc::join),
            Command::Lang(name) => self.doc().lang = lang::by_name(name),
            Command::Read(encoding) => {
                let id = self.doc().id;
                if self.doc().changed() {
                    return self.say(cx, "Save it first: what you wrote would be lost.");
                }
                self.reload(cx, id, Some(encoding));
            }
            Command::Write(encoding) => {
                let doc = self.doc();
                if doc.encoding != encoding {
                    doc.encoding = encoding;
                    doc.unsaved();
                }
            }
            Command::Ends(ends) => self.set_ends(ends),
            Command::Size(size) => self.zoom(size),
            Command::FieldKey(code) => {
                let edited = self.field().map(|f| f.edit(code));
                if edited == Some(Edited::Text) {
                    self.typed(cx);
                }
            }
        }
        cx.redraw();
    }

    /// Something that changes the text at the carets.
    fn edit(&mut self, how: impl FnOnce(&mut Doc)) {
        let doc = &mut self.docs[self.at];
        if !doc.loading {
            how(doc);
            self.editor.reveal = Reveal::Near;
        }
        self.found_it();
    }

    /// The caret is where the user wants it: the search shows nothing by itself anymore.
    fn found_it(&mut self) {
        if let Some(finder) = &mut self.finder {
            finder.from = None;
        }
    }

    fn set_ends(&mut self, ends: Ends) {
        let doc = self.doc();
        if doc.loading {
            return;
        }
        let other = doc.ends != ends;
        doc.ends = ends;
        // all lines, also if only some of them were different
        let whole = doc.text.string(0..doc.text.len());
        let new = ends.apply(&whole);
        if new != whole {
            let (line, all) = (doc.text.line_of(doc.main().head), 0..whole.len());
            doc.change(vec![(all, Text::new(new))], Kind::Other, None);
            let caret = doc.text.line_start(line);
            doc.select(vec![Sel::at(caret)]);
        } else if other {
            doc.unsaved();
        }
        self.editor.reveal = Reveal::Near;
    }

    fn zoom(&mut self, size: u32) {
        let size = size.clamp(SIZES.0, SIZES.2);
        if size != self.editor.size {
            self.editor.size = size;
            self.editor.reveal = Reveal::Stay;
            registry::write_number(KEY, ZOOM, size);
        }
    }

    /// What Tab writes: as the file does it already, or as the settings say.
    fn unit(&mut self) -> &'static str {
        let own = match TAB.value() {
            2 => "  ",
            4 => "    ",
            _ => "\t",
        };
        self.doc().unit.unwrap_or(own)
    }

    // ---- the keyboard ----

    /// The field that has the keyboard.
    fn field(&mut self) -> Option<&mut Field> {
        match (&mut self.panel, &mut self.finder, self.focus) {
            (Some(Panel::GoTo(field)), ..) => Some(field),
            (Some(_), ..) => None,
            (None, Some(finder), Focus::Find) => Some(&mut finder.words),
            (None, Some(finder), Focus::With) => Some(&mut finder.with),
            _ => None,
        }
    }

    /// What is in a field changed.
    fn typed(&mut self, cx: Context) {
        if self.panel.is_none() && self.focus == Focus::Find {
            self.searched(cx);
        }
    }

    fn go_to(&mut self, cx: Context) {
        let Some(Panel::GoTo(field)) = &self.panel else { return };
        let words = field.text();
        let mut numbers = words.split([':', ',', ' ']).filter(|p| !p.is_empty()).map(str::parse::<usize>);
        let doc = &mut self.docs[self.at];
        if let Some(Ok(line)) = numbers.next() {
            let line = doc.text.line(line.clamp(1, doc.text.lines()) - 1);
            let within = match numbers.next() {
                Some(Ok(column)) => {
                    let words = doc.text.string(line.clone());
                    words.char_indices().nth(column.saturating_sub(1)).map_or(words.len(), |c| c.0)
                }
                _ => 0,
            };
            doc.select(vec![Sel::at(line.start + within)]);
            self.editor.reveal = Reveal::Middle;
            self.panel = None;
            self.focus = Focus::Text;
        }
        cx.redraw();
    }

    fn key(&mut self, cx: Context, key: Key) {
        cx.redraw();
        // alone they do nothing, and the window hears of them all the time
        if matches!(key.code, VK_SHIFT | VK_CONTROL | VK_MENU) {
            return;
        }
        if self.panel.is_some() {
            return self.panel_key(cx, key);
        }
        if self.section.is_some() {
            match key.code {
                VK_ESCAPE => self.section = None,
                VK_TAB => self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift),
                VK_RETURN | VK_SPACE => {
                    if let Some(hit) = self.hot {
                        self.press(cx, hit);
                    }
                }
                _ => {}
            }
            return;
        }
        let command = match key.code {
            VK_N | VK_T if key.ctrl && !key.shift => Command::New,
            VK_T if key.ctrl => Command::Reopen,
            VK_O if key.ctrl => Command::Open,
            VK_S if key.ctrl && key.shift => Command::SaveAs,
            VK_S if key.ctrl => Command::Save,
            VK_W | VK_F4 if key.ctrl => Command::Close(self.doc().id),
            VK_F if key.ctrl => Command::Find,
            VK_H if key.ctrl => Command::Replace,
            VK_G if key.ctrl => Command::GoTo,
            VK_OEM_COMMA if key.ctrl => return self.section = Some(Section::General),
            VK_F3 => return self.next(cx, key.shift),
            VK_TAB if key.ctrl => return self.turn(cx, key.shift),
            VK_PRIOR | VK_NEXT if key.ctrl => return self.turn(cx, key.code == VK_PRIOR),
            VK_Z if key.alt => return self.switch_wrap(),
            VK_OEM_PLUS | VK_ADD if key.ctrl => Command::Size(self.editor.size + 1),
            VK_OEM_MINUS | VK_SUBTRACT if key.ctrl => Command::Size(self.editor.size - 1),
            VK_0 | VK_NUMPAD0 if key.ctrl => Command::Size(SIZES.1),
            _ => return if self.focus == Focus::Text { self.text_key(cx, key) } else { self.find_key(cx, key) },
        };
        self.command(cx, command);
    }

    fn panel_key(&mut self, cx: Context, key: Key) {
        if key.code == VK_ESCAPE {
            self.after = None;
            self.panel = None;
            return;
        }
        let first = match &self.panel {
            Some(Panel::Ask { answers, .. }) => answers[0].1,
            _ if key.code == VK_RETURN => return self.go_to(cx),
            _ => {
                if let Some(field) = self.field() {
                    field.key(&key);
                }
                return;
            }
        };
        match key.code {
            VK_TAB | VK_RIGHT | VK_LEFT => {
                let back = key.shift || key.code == VK_LEFT;
                self.hot = page::next_spot(&self.spots, self.hot.as_ref(), back);
            }
            VK_RETURN => match self.hot {
                Some(hit @ Hit::Answer(_)) => self.press(cx, hit),
                _ => self.answer(cx, first),
            },
            _ => {}
        }
    }

    fn find_key(&mut self, cx: Context, key: Key) {
        match key.code {
            VK_ESCAPE => self.end_find(cx),
            VK_RETURN if self.focus == Focus::With && !key.shift => self.replace(cx),
            VK_RETURN => self.next(cx, key.shift),
            VK_TAB => {
                let replacing = self.finder.as_ref().is_some_and(|f| f.replacing);
                self.focus = match self.focus {
                    Focus::Find if replacing && !key.shift => Focus::With,
                    Focus::With if key.shift => Focus::Find,
                    _ => Focus::Text,
                };
                if self.focus == Focus::Text {
                    self.found_it();
                }
                if let Some(field) = self.field() {
                    field.select_all();
                }
            }
            VK_DOWN | VK_UP => self.next(cx, key.code == VK_UP),
            _ => {
                if self.field().map(|f| f.key(&key)) == Some(Edited::Text) {
                    self.typed(cx);
                }
            }
        }
    }

    fn turn(&mut self, cx: Context, back: bool) {
        let count = self.docs.len();
        self.show(cx, (self.at + if back { count - 1 } else { 1 }) % count);
    }

    fn switch_wrap(&mut self) {
        self.editor.wrap = !self.editor.wrap;
        self.editor.reveal = Reveal::Stay;
        WRAP.write(self.editor.wrap as u32);
    }

    fn text_key(&mut self, cx: Context, key: Key) {
        let unit = self.unit();
        let (ctrl, shift) = (key.ctrl, key.shift);
        let command = match key.code {
            VK_ESCAPE => {
                let doc = self.doc();
                if doc.sels.len() > 1 {
                    let main = doc.main();
                    return doc.select(vec![main]);
                }
                if self.finder.is_some() {
                    self.end_find(cx);
                }
                return;
            }
            VK_Z if ctrl && !shift => Command::Undo,
            VK_Z | VK_Y if ctrl => Command::Redo,
            VK_X if ctrl => Command::Cut,
            VK_DELETE if shift && !ctrl => Command::Cut,
            VK_C | VK_INSERT if ctrl => Command::Copy,
            VK_V if ctrl => Command::Paste,
            VK_INSERT if shift => Command::Paste,
            VK_A if ctrl => Command::All,
            VK_D if ctrl && shift => {
                if !self.doc().add_next() {
                    self.say(cx, "There are no more of these.");
                }
                return self.editor.reveal = Reveal::Near;
            }
            VK_D if ctrl => Command::Duplicate,
            VK_L if ctrl => Command::DeleteLines,
            VK_UP | VK_DOWN if ctrl && shift => Command::Move(key.code == VK_DOWN),
            VK_Q if ctrl => Command::Comment,
            VK_J if ctrl => Command::Join,
            VK_U if ctrl => Command::Tool(if shift { Tool::Upper } else { Tool::Lower }),
            VK_F5 => Command::Date,
            VK_TAB if shift => return self.edit(|d| d.untab(if unit == "\t" { layout::TAB } else { unit.len() })),
            VK_TAB if !key.alt => return self.edit(|d| d.tab(unit)),
            VK_RETURN if !key.alt => return self.edit(Doc::enter),
            VK_BACK if !key.alt => {
                return self.edit(|d| d.erase(|d, at| if ctrl { d.word(at, false) } else { d.previous(at) }));
            }
            VK_DELETE => return self.edit(|d| d.erase(|d, at| if ctrl { d.word(at, true) } else { d.next(at) })),
            VK_APPS => Command::Tools,
            _ => return self.editor.key(&mut self.docs[self.at], key),
        };
        self.command(cx, command);
    }

    // ---- the mouse ----

    fn press(&mut self, cx: Context, hit: Hit) {
        match hit {
            Hit::Menu => self.main_menu(cx),
            Hit::Tab(at) => self.show(cx, at),
            Hit::CloseTab(at) => {
                if let Some(id) = self.docs.get(at).map(|d| d.id) {
                    self.close(cx, id);
                }
            }
            Hit::Tabs => {
                let front = self.doc().id;
                let all = self.docs.iter().map(|d| (short(&d.title()), d.id == front, Command::Show(d.id)));
                self.choices(cx, all.collect());
            }
            Hit::New => self.command(cx, Command::New),
            Hit::Search if self.finder.is_some() => self.end_find(cx),
            Hit::Search => self.find(cx, false),
            Hit::Settings => self.section = Some(Section::General),
            Hit::Place => self.command(cx, Command::GoTo),
            Hit::Lang => {
                let now = self.doc().lang.name;
                let all = lang::LANGS.iter().map(|l| (l.name.to_string(), l.name == now, Command::Lang(l.name)));
                self.choices(cx, all.collect());
            }
            Hit::Encoding => {
                let (now, file) = (self.doc().encoding, self.doc().path.is_some());
                let mut items = vec![Item::info("Save as")];
                let mark = |on| if on { "\u{E73E}" } else { "" };
                items.extend(ENCODINGS.iter().map(|e| Item::new(e.1, Command::Write(e.0)).symbol(mark(e.0 == now))));
                if file {
                    items.extend([Item::line(), Item::info("It looks wrong? Read it again as")]);
                    items.extend(ENCODINGS.iter().map(|e| Item::new(e.1, Command::Read(e.0))));
                }
                self.show_menu(cx, items);
            }
            Hit::Ends => {
                let now = self.doc().ends;
                let all = Ends::ALL.iter().map(|(e, name)| (name.to_string(), *e == now, Command::Ends(*e)));
                self.choices(cx, all.collect());
            }
            Hit::Zoom => {
                let now = self.editor.size;
                let all = [10, 12, 14, 16, 18, 20, 24, 28].map(|s| (percent(s), s == now, Command::Size(s)));
                self.choices(cx, all.into());
            }
            Hit::Wrap => self.switch_wrap(),
            Hit::Find => self.focus = Focus::Find,
            Hit::With => self.focus = Focus::With,
            Hit::Case | Hit::Whole | Hit::Regex | Hit::Everywhere => {
                let Some(finder) = &mut self.finder else { return };
                let what = match hit {
                    Hit::Case => &mut finder.query.case,
                    Hit::Whole => &mut finder.query.whole,
                    Hit::Regex => &mut finder.query.regex,
                    _ => &mut finder.everywhere,
                };
                *what = !*what;
                self.searched(cx);
            }
            Hit::Previous => self.next(cx, true),
            Hit::Next => self.next(cx, false),
            Hit::Replace => self.replace(cx),
            Hit::ReplaceAll => self.replace_all(cx),
            Hit::More => {
                if let Some(finder) = &mut self.finder {
                    finder.replacing = !finder.replacing;
                    self.focus = if finder.replacing { Focus::With } else { Focus::Find };
                }
            }
            Hit::EndFind => self.end_find(cx),
            Hit::Load => {
                let doc = self.doc();
                doc.outside = false;
                let id = doc.id;
                self.reload(cx, id, None);
            }
            Hit::Mine => {
                let doc = self.doc();
                doc.outside = false;
                doc.stamp = doc.path.as_deref().and_then(Stamp::of);
            }
            Hit::Answer(at) => {
                if let Some(Panel::Ask { answers, .. }) = &self.panel {
                    let answer = answers[at].1;
                    self.answer(cx, answer);
                }
            }
            Hit::Line | Hit::Nothing => {}
            Hit::Go => self.go_to(cx),
            Hit::Cancel => self.panel = None,
            Hit::Section(section) => self.section = Some(section),
            Hit::Close => self.section = None,
            Hit::Theme(choice) => cx.later(move |_| choice.save()),
            Hit::Set(at, value) => {
                view::SETTINGS[at].write(value);
                self.settings();
            }
            Hit::Notepad => {
                if notepad::replaced() {
                    notepad::give_back();
                } else if let Ok(program) = std::env::current_exe() {
                    notepad::replace(&program);
                }
            }
            Hit::Defaults => shell::open("ms-settings:defaultapps?registeredAppUser=Fast%20Notepad"),
            Hit::Author => shell::open(update::AUTHOR),
            Hit::Project => shell::open(update::PROJECT),
            Hit::Launcher => apps::open_launcher(),
        }
        cx.redraw();
    }

    fn down(&mut self, cx: Context, x: f32, y: f32, double: bool) {
        cx.redraw();
        if self.notice.as_ref().is_some_and(|n| n.1) && fast_common::canvas::inside(&self.notice_area, x, y) {
            self.notice = None;
            return apps::open_launcher();
        }
        if let Some(hit) = page::hit(&self.spots, x, y) {
            self.press(cx, hit);
            match hit {
                Hit::Tab(at) => {
                    self.moved = Some((at, x));
                    cx.capture();
                }
                Hit::Find | Hit::With | Hit::Line => {
                    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                    if let Some(field) = self.field() {
                        field.press(x, double, shift);
                        cx.capture();
                    }
                }
                _ => {}
            }
            return;
        }
        if self.panel.is_some() || self.section.is_some() {
            return;
        }
        if self.editor.down(&mut self.docs[self.at], x, y, double) {
            self.focus = Focus::Text;
            self.found_it();
            cx.capture();
            cx.timer(BEYOND, 30);
        }
    }

    fn mouse_moved(&mut self, cx: Context, x: f32, y: f32) {
        self.mouse = (x, y);
        if let Some((at, from)) = self.moved {
            let to = ((x - self.tab_left()) / self.tab_width).max(0.0) as usize + self.first_tab;
            let to = to.min(self.docs.len() - 1);
            if to != at && (x - from).abs() > 6.0 {
                let doc = self.docs.remove(at);
                self.docs.insert(to, doc);
                (self.at, self.moved) = (to, Some((to, x)));
                cx.redraw();
            }
            return;
        }
        if self.editor.drag(&mut self.docs[self.at], x, y) || self.field().is_some_and(|f| f.drag(x)) {
            return cx.redraw();
        }
        let hot = page::hit(&self.spots, x, y);
        if hot != self.hot || self.editor.line.point(x, y) {
            self.hot = hot;
            cx.redraw();
        }
    }

    fn let_go(&mut self, cx: Context) -> bool {
        cx.stop_timer(BEYOND);
        self.moved.take().is_some() | self.editor.let_go() | self.field().is_some_and(Field::let_go)
    }

    fn right_click(&mut self, cx: Context, x: f32, y: f32) {
        match page::hit(&self.spots, x, y) {
            Some(Hit::Tab(at) | Hit::CloseTab(at)) => self.tab_menu(cx, at),
            Some(hit @ (Hit::Find | Hit::With | Hit::Line)) => {
                self.press(cx, hit);
                let items = self.field().map(|f| f.menu(Command::FieldKey)).unwrap_or_default();
                self.show_menu(cx, items);
            }
            None if self.panel.is_none()
                && self.section.is_none()
                && self.editor.right_click(&mut self.docs[self.at], x, y) =>
            {
                self.focus = Focus::Text;
                self.text_menu(cx);
            }
            _ => {}
        }
        cx.redraw();
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Folders(message) => {
                if let Step::Chosen(file, ()) = self.folders.receive(message, cx, Message::Folders) {
                    self.receive(cx, Message::OpenFiles(vec![file]));
                }
            }
            Message::Loaded { id, result } => self.loaded(cx, id, result),
            Message::Restored { id, result } => self.restored(cx, id, result),
            Message::Saved { id, state, way, result } => self.saved(cx, id, state, way, result),
            Message::SaveTo(id, path) => {
                let other = |d: &Doc| d.id != id && d.path.as_ref().is_some_and(|p| same_path(p, &path));
                match self.docs.iter().find(|d| other(d)).map(|d| (d.id, needs_saving(d))) {
                    Some((_, true)) => {
                        self.after = None;
                        return self.say(cx, "That file is open in another tab, with changes of its own.");
                    }
                    Some((other, false)) => self.remove(cx, other),
                    None => {}
                }
                if let Some(at) = self.docs.iter().position(|d| d.id == id) {
                    self.at = at;
                    let (encoding, ends) = (self.docs[at].encoding, self.docs[at].ends);
                    self.write(cx, id, Way { path, encoding, ends }, None);
                }
            }
            Message::Stopped => self.after = None,
            Message::OpenFiles(files) => self.open(cx, files),
            Message::Found { id, found } => self.found(cx, id, found),
            Message::Replaced { id, version, result } => self.replaced(cx, id, version, result),
            Message::Tool { id, version, range, new } => self.tooled(cx, id, version, range, new),
            Message::Stamps(now) => self.stamps(cx, now),
            Message::Stored(Ok(())) => {}
            Message::Stored(Err(e)) => {
                self.say(cx, format!("What isn’t saved could not be written down: {}", plainly(&e)));
            }
            Message::Chose(command) => self.command(cx, command),
            Message::Update(update::State::Available(version)) => {
                self.notice = Some((format!("Version {version} is available"), true));
                cx.timer(NOTICE, 12_000);
                cx.redraw();
            }
            Message::Update(_) => {}
        }
    }

    /// After every event: what was changed is searched again, and written down in a while.
    fn keep_up(&mut self, cx: Context) {
        if self.finder.is_some() {
            self.search_on(cx);
        }
        if !self.waiting && self.signature() != self.told {
            self.waiting = true;
            cx.timer(KEEPING, 5000);
        }
        let doc = &self.docs[self.at];
        let title = format!("{}{} - Fast Notepad", if needs_saving(doc) { "• " } else { "" }, doc.title());
        if title != self.title {
            cx.title(&title);
            self.title = title;
        }
    }
}

impl App for Notepad {
    type Message = Message;

    fn draw(&mut self, c: &Canvas) -> Result<()> {
        self.notice_area = c.notice_box();
        self.paint(c)?;
        if self.timed && !self.docs[self.at].loading {
            println!("{:.0}", shell::since_launch());
            window::leave();
        }
        if let Some((words, _)) = &self.notice {
            c.notice(words)?;
        }
        self.folders.draw(c)
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        let event = match self.folders.event(event, cx, Message::Folders) {
            Step::App(event) => event,
            Step::Taken => return,
            Step::Chosen(file, ()) => return self.receive(cx, Message::OpenFiles(vec![file])),
        };
        match event {
            Event::Message(message) => self.receive(cx, message),
            Event::Key(key) => self.key(cx, key),
            Event::Char(ch) => {
                if self.panel.is_none() && self.section.is_none() && self.focus == Focus::Text {
                    if !ch.is_control() {
                        self.edit(|d| d.write(ch.encode_utf8(&mut [0; 4]), Kind::Typed));
                        cx.redraw();
                    }
                } else if self.field().is_some_and(|f| f.typed(ch)) {
                    self.typed(cx);
                    cx.redraw();
                }
            }
            Event::Move(x, y) => return self.mouse_moved(cx, x, y),
            Event::Leave => {
                self.hot = None;
                self.editor.line.point(-1.0, -1.0);
                cx.redraw();
            }
            Event::Down { button, x, y, double } => match button {
                Button::Left => self.down(cx, x, y, double),
                Button::Back if self.section.is_some() => self.press(cx, Hit::Close),
                Button::Middle if self.panel.is_none() => {
                    if let Some(Hit::Tab(at) | Hit::CloseTab(at)) = page::hit(&self.spots, x, y) {
                        self.press(cx, Hit::CloseTab(at));
                    }
                }
                _ => {}
            },
            Event::Up { button: Button::Left, .. } => {
                if self.let_go(cx) {
                    cx.release();
                    cx.redraw();
                }
            }
            Event::Lost => {
                self.let_go(cx);
            }
            Event::Up { button: Button::Right, x, y } => self.right_click(cx, x, y),
            Event::Wheel { by, ctrl } if self.section.is_none() && self.panel.is_none() => {
                if ctrl {
                    let step = self.editor.notch.steps(-by);
                    self.zoom(self.editor.size.saturating_add_signed(step as i32));
                } else {
                    let sideways = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                    self.editor.wheel(&mut self.docs[self.at], by, sideways);
                }
                cx.redraw();
            }
            Event::Active(true) => self.ask_stamps(cx),
            Event::Active(false) => {
                if self.signature() != self.told {
                    self.keep(cx);
                }
            }
            Event::Dropped(files) if self.panel.is_none() => {
                self.section = None;
                self.open(cx, files);
                cx.later(window::to_front);
            }
            Event::Handed(files) => {
                cx.later(|hwnd| {
                    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, ShowWindow};
                    unsafe {
                        if IsIconic(hwnd).as_bool() {
                            let _ = ShowWindow(hwnd, SW_RESTORE);
                        }
                    }
                    window::to_front(hwnd);
                });
                if self.panel.is_none() {
                    self.section = None;
                    if !files.is_empty() {
                        self.open(cx, files);
                    } else if !self.doc().untouched() {
                        self.command(cx, Command::New);
                    }
                }
            }
            Event::Timer(NOTICE) => {
                cx.stop_timer(NOTICE);
                self.notice = None;
                cx.redraw();
            }
            Event::Timer(KEEPING) => {
                cx.stop_timer(KEEPING);
                self.waiting = false;
                self.keep(cx);
            }
            Event::Timer(BEYOND) => {
                if self.editor.beyond(&mut self.docs[self.at], self.mouse) {
                    cx.redraw();
                }
            }
            Event::Settings => {
                self.settings();
                self.editor.reveal = Reveal::Stay;
                cx.redraw();
            }
            _ => {}
        }
        self.keep_up(cx);
    }

    fn closing(&mut self, cx: &Cx<Message>) -> bool {
        if self.discard {
            if let Some(session) = &self.session {
                let _ = session.store(u64::MAX, Vec::new(), 0);
            }
            return true;
        }
        if let Some(session) = self.session.clone().filter(|_| KEEP.on() || window::is_broken()) {
            self.orders += 1;
            match session.store(self.orders, self.snapshot(), self.front()) {
                Ok(()) => return true,
                Err(e) => self.say(cx, format!("What isn’t saved could not be written down: {}", plainly(&e))),
            }
        }
        let open = self.docs.iter().filter(|d| needs_saving(d)).count();
        if open == 0 {
            // nothing is to come back the next time
            if let Some(session) = &self.session {
                let _ = session.store(u64::MAX, Vec::new(), 0);
            }
            return true;
        }
        let one = self.docs.iter().find(|d| needs_saving(d)).map(Doc::title).unwrap_or_default();
        let title = if open == 1 { format!("Save {}?", short(&one)) } else { format!("Save {open} documents?") };
        let save = if open == 1 { "Save" } else { "Save all" };
        let words = "What you wrote is not in a file yet.".into();
        let answers = vec![(save, Answer::SaveAll), ("Don’t save", Answer::DiscardAll), ("Cancel", Answer::Cancel)];
        self.ask(&title, words, answers);
        cx.redraw();
        false
    }

    fn draggable(&self, x: f32, y: f32) -> bool {
        page::hit(&self.spots, x, y).is_none()
    }
}

/// Is there something in it that would be lost?
fn needs_saving(doc: &Doc) -> bool {
    doc.changed() && !(doc.path.is_none() && doc.text.is_empty() && !doc.loading)
}

/// Puts a new text in a place, and says what the document is called.
fn put_there(doc: &mut Doc, range: Range<usize>, new: Text) -> String {
    let caret = doc.main().head.min(range.start + new.len());
    doc.change(vec![(range, new)], Kind::Other, None);
    let caret = doc.text.round(caret);
    doc.select(vec![Sel::at(caret)]);
    doc.title()
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
        || a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// For a title.
fn short(name: &str) -> String {
    if name.chars().count() > 36 { name.chars().take(35).collect::<String>() + "…" } else { name.into() }
}

fn percent(size: u32) -> String {
    format!("{} %", size * 100 / SIZES.1)
}

fn plainly(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::NotFound => "It isn’t there anymore.".into(),
        io::ErrorKind::PermissionDenied => {
            "Windows doesn’t allow it. The file may be write-protected, or belong to the whole PC.".into()
        }
        io::ErrorKind::StorageFull => "The disk is full.".into(),
        _ if e.raw_os_error() == Some(32) => "Another program is using the file.".into(),
        _ => e.to_string(),
    }
}

/// What the program was started with.
#[derive(Default, Debug, PartialEq)]
struct Start {
    files: Vec<PathBuf>,
    timed: bool,
}

impl Start {
    /// `exists` and `here` are for the tests.
    fn of(arguments: Vec<String>, here: &Path, exists: impl Fn(&Path) -> bool) -> Start {
        let timed = arguments.first().is_some_and(|a| a == "--time");
        let arguments: Vec<String> = arguments.into_iter().skip(timed as usize).collect();
        let whole = here.join(arguments.join(" "));
        // other programs write it as they do for Windows' own: C:\My files\a.txt, without quotation marks
        let files = if arguments.len() > 1 && exists(&whole) && !arguments.iter().all(|a| exists(&here.join(a))) {
            vec![whole]
        } else {
            arguments.iter().filter(|a| !a.is_empty()).map(|a| here.join(a)).collect()
        };
        Start { files, timed }
    }
}

fn main() {
    let arguments = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    // it is about to be removed
    if std::env::args_os().nth(1).is_some_and(|a| a == "--remove") {
        notepad::give_back();
        return session::folder().into_iter().for_each(|f| session::remove(&f));
    }
    let here = std::env::current_dir().unwrap_or_default();
    let start = Start::of(arguments, &here, |p| p.exists());
    let alone = start.timed || window::aside().is_some();
    if !alone && window::hand_over("Fast Notepad", &start.files) {
        return;
    }
    let session = if start.timed { None } else { session::folder().and_then(Session::open) };
    let options = Options { name: "Fast Notepad", key: KEY, size: (1000, 720), smallest: (520, 320), video: false };
    window::run(options, |cx, canvas| Notepad::new(cx, canvas, start, session))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        let here = Path::new("C:\\here");
        let there = ["C:\\here\\a b.txt", "C:\\here\\a", "C:\\x.txt", "C:\\My files\\c d.txt"].map(Path::new);
        let of =
            |words: &[&str]| Start::of(words.iter().map(|w| w.to_string()).collect(), here, |p| there.contains(&p));
        assert_eq!(of(&["a", "b.txt"]).files, [there[0]]);
        assert_eq!(of(&["a", "C:\\x.txt"]).files, [there[1], there[2]]);
        assert_eq!(of(&["C:\\My", "files\\c", "d.txt"]).files, [there[3]]);
        assert_eq!(of(&["new.txt"]).files, [Path::new("C:\\here\\new.txt")]);
        assert_eq!(of(&["--time", "a"]), Start { files: vec![there[1].into()], timed: true });
        assert_eq!(of(&[]), Start::default());
    }
}
