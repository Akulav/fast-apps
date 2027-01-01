//! Choosing a folder, or a file, inside of the app's own window: no second window that can end up behind the first.
//!
//! An app keeps a `Folders`, draws it last, and gives it every event first. While it is open, the mouse and the keyboard
//! belong to it. `W` is what the app wants the folder for.

use std::ffi::OsStr;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

use crate::canvas::{Align, CONTROL, Canvas, PANEL, Rect, rect};
use crate::page::{self, Page, Spot};
use crate::pictures::{self, Pictures};
use crate::registry;
use crate::scroll::{Line, Wheel};
use crate::shell::{self, Pixels};
use crate::text::{self, Edited, Field};
use crate::window::{Button, Cx, Event, Key, TITLE, menu};

const ROW: f32 = 34.0;
/// With a small picture of each file, and how large that is.
const HIGH: f32 = 50.0;
const PICTURE: f32 = 40.0;
const SIDE: f32 = 190.0;

/// What is asked.
pub struct Ask {
    pub title: &'static str,
    /// The word on the button, before the name of the folder: "Share".
    pub button: &'static str,
    /// An empty path: at the drives, with nothing to take yet. None: the documents.
    pub start: Option<PathBuf>,
    /// May a new folder be made?
    pub create: bool,
    /// Folders from before. A click takes one at once.
    pub before: Vec<PathBuf>,
    /// A file is wanted, not a folder.
    pub files: Option<Files>,
}

/// Which files are shown.
#[derive(Clone)]
pub struct Files {
    /// What many of them are called: "pictures".
    pub what: &'static str,
    /// Their extensions, in small letters. None at all: every file.
    pub kinds: &'static [&'static str],
    /// Small pictures of what is in them, and not their icons.
    pub previews: bool,
}

impl Files {
    fn has(&self, name: &str) -> bool {
        let kind = Path::new(name).extension().unwrap_or_default();
        self.kinds.is_empty() || self.kinds.iter().any(|k| kind.eq_ignore_ascii_case(k))
    }
}

/// Where choosing a file begins: next to the one that is open, where the last one was, or in this folder of everybody's.
pub fn start(open: Option<&Path>, key: &str, name: &str) -> Option<PathBuf> {
    let last = || registry::read_text(key, LAST).map(PathBuf::from);
    let known = || shell::known_folders().into_iter().find(|k| k.0 == name).map(|k| k.2);
    // no drive is asked here if the folder is still there: that can take long
    open.map(Path::to_path_buf).or_else(last).or_else(known)
}

/// The next time it begins where this file was.
pub fn keep(key: &str, file: &Path) {
    if let Some(folder) = file.parent().and_then(|f| f.to_str()).filter(|_| crate::window::aside().is_none()) {
        registry::write_text(key, LAST, folder);
    }
}

const LAST: &str = "LastFolder";

/// What became of an event.
pub enum Step<M, W> {
    /// Not for the chooser.
    App(Event<M>),
    Taken,
    Chosen(PathBuf, W),
}

pub enum Message {
    Listed(u64, std::result::Result<Vec<Entry>, String>),
    Places(Vec<Place>),
    /// A path that was typed, if there is such a folder, or such a file where one is wanted.
    Typed(u64, Option<PathBuf>),
    Picture(pictures::Key, Option<Pixels>),
    Made(u64, std::result::Result<PathBuf, String>),
    Edit(VIRTUAL_KEY),
}

pub struct Entry {
    name: String,
    path: PathBuf,
    /// Of a file: its size and date, and what its picture is asked for by. Without that it would have to be downloaded.
    file: Option<(String, Option<Arc<str>>)>,
}

pub struct Place {
    symbol: &'static str,
    name: String,
    path: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    /// The card itself, and what is around it.
    Nothing,
    Field,
    Up,
    /// None: all drives.
    Go(Option<PathBuf>),
    Row(usize),
    Into(usize),
    Take(PathBuf),
    Choose,
    Cancel,
}

struct Chooser {
    ask: Ask,
    places: Vec<Place>,
    place: Option<PathBuf>,
    field: Field,
    /// None while it is read.
    entries: Option<std::result::Result<Vec<Entry>, String>>,
    /// Those that fit what is typed.
    rows: Vec<usize>,
    marked: Option<usize>,
    wrong: String,
    /// An answer for a folder from before is too late.
    number: u64,
    /// `number` when the mouse was pressed last.
    pressed: u64,
    scroll: usize,
    fit: usize,
    wheel: Wheel,
    line: Line,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    /// `hot` was reached with the Tab key.
    tabbed: bool,
    /// What is in the files.
    pictures: Option<Rc<Pictures>>,
    arrived: Vec<(pictures::Key, Option<Pixels>)>,
}

pub struct Folders<W> {
    open: Option<(Chooser, W)>,
    number: u64,
    /// Its threads stay, so it is made only once.
    pictures: Option<Rc<Pictures>>,
    /// What of the window's top is left free, for its buttons.
    top: f32,
}

impl<W> Default for Folders<W> {
    fn default() -> Self {
        Folders { open: None, number: 0, pictures: None, top: TITLE }
    }
}

const HIDDEN: u32 = 2;
/// Also one that is only a link to another.
const FOLDER: u32 = 16;
/// The file is only in the cloud: offline, or recalled when it is opened or read.
const ONLINE: u32 = 0x1000 | 0x4_0000 | 0x40_0000;

fn entry(e: std::fs::DirEntry, files: Option<&Files>) -> Option<Entry> {
    let (name, about) = (e.file_name().to_string_lossy().into_owned(), e.metadata().ok()?);
    let attributes = about.file_attributes();
    let folder = attributes & FOLDER != 0;
    if attributes & HIDDEN != 0 || !(folder || files.is_some_and(|f| f.has(&name))) {
        return None;
    }
    let path = e.path();
    let file = (!folder).then(|| {
        let words = format!("{} · {}", text::size(about.file_size()), text::date(about.last_write_time()));
        (words, (attributes & ONLINE == 0).then(|| path.to_string_lossy().into()))
    });
    Some(Entry { name, path, file })
}

fn list(folder: &Path, files: Option<&Files>) -> std::result::Result<Vec<Entry>, String> {
    let all = std::fs::read_dir(folder).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => "Windows doesn’t let you in here.".to_string(),
        std::io::ErrorKind::NotFound => "This folder isn’t there.".to_string(),
        _ => format!("This folder can’t be opened: {e}"),
    })?;
    let mut entries: Vec<Entry> = all.flatten().filter_map(|e| entry(e, files)).collect();
    shell::sort_by_name(&mut entries, |e| OsStr::new(&e.name));
    entries.sort_by_key(|e| e.file.is_some());
    Ok(entries)
}

/// What a folder is called: a drive has no name.
fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(|| path.to_string_lossy(), |n| n.to_string_lossy()).into_owned()
}

/// Is it a whole path, and not only a name to look for?
fn is_path(text: &str) -> bool {
    text.contains(':') || text.starts_with(['\\', '/'])
}

fn fits_as_name(text: &str) -> bool {
    !text.is_empty()
        && text.len() < 240
        && !text.ends_with('.')
        && !text.contains(|c: char| c.is_control() || "<>:\"/\\|?*".contains(c))
}

/// The parts of an address, each with where it leads.
fn crumbs(path: &Path) -> Vec<(String, PathBuf)> {
    let (mut all, mut whole) = (Vec::new(), PathBuf::new());
    for part in path.components() {
        whole.push(part);
        match part {
            Component::Prefix(prefix) => {
                let name = prefix.as_os_str().to_string_lossy().into_owned();
                let root = format!("{name}\\");
                all.push((name, root.into()));
            }
            Component::Normal(name) => all.push((name.to_string_lossy().into_owned(), whole.clone())),
            _ => {}
        }
    }
    all
}

fn places(network: bool) -> Vec<Place> {
    let known = shell::known_folders().into_iter();
    let mut all: Vec<Place> = known.map(|(name, symbol, path)| Place { symbol, name: name.into(), path }).collect();
    let drives = if network { shell::drives() } else { shell::own_drives() };
    all.extend(drives.into_iter().map(|d| {
        let letter = d.path.to_string_lossy().trim_end_matches('\\').to_string();
        let name = if d.label.is_empty() { letter } else { format!("{} ({letter})", d.label) };
        let symbol = match () {
            _ if d.network => "\u{E8CE}",
            _ if d.removable => "\u{E88E}",
            _ => "\u{EDA2}",
        };
        Place { symbol, name, path: d.path }
    }));
    all
}

fn is_drive(path: &Path) -> bool {
    path.parent().is_none()
}

impl<W> Folders<W> {
    /// For a window whose buttons aren't ours.
    pub fn below(top: f32) -> Self {
        Folders { top, ..Folders::default() }
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn close(&mut self) {
        self.open = None;
        if let Some(pictures) = &self.pictures {
            pictures.clear();
        }
    }

    pub fn ask<M: Send + 'static>(&mut self, cx: &Cx<M>, wrap: fn(Message) -> M, ask: Ask, what_for: W) {
        self.number += 1000; // no answer to the last one fits anymore
        if let Some(files) = ask.files.as_ref().filter(|_| self.pictures.is_none()) {
            let poster = cx.poster.clone();
            let loaded = move |key, pixels| {
                poster.post(wrap(Message::Picture(key, pixels)));
            };
            let new = if files.previews { Pictures::previews(2, loaded) } else { Pictures::new(1, loaded) };
            self.pictures = Some(Rc::new(new));
        }
        let pictures = self.pictures.clone().filter(|_| ask.files.is_some());
        let start = ask.start.clone();
        let mut chooser = Chooser {
            ask,
            places: Vec::new(),
            place: None,
            field: Field::default(),
            entries: None,
            rows: Vec::new(),
            marked: None,
            wrong: String::new(),
            number: self.number,
            pressed: 0,
            scroll: 0,
            fit: 1,
            wheel: Wheel::default(),
            line: Line::default(),
            spots: Vec::new(),
            hot: None,
            tabbed: false,
            pictures,
            arrived: Vec::new(),
        };
        cx.part(wrap, |cx| {
            // the disks don't wait for a NAS that sleeps
            cx.poster.run(|| Message::Places(places(false)));
            cx.poster.run(|| Message::Places(places(true)));
            let documents = || shell::known_folders().into_iter().find(|k| k.0 == "Documents").map(|k| k.2);
            chooser.go(cx, start.or_else(documents).filter(|s| !s.as_os_str().is_empty()));
        });
        self.open = Some((chooser, what_for));
        cx.redraw();
    }

    pub fn event<M: Send + 'static>(&mut self, event: Event<M>, cx: &Cx<M>, wrap: fn(Message) -> M) -> Step<M, W> {
        let Some((chooser, _)) = &mut self.open else { return Step::App(event) };
        let event = match event.input() {
            Ok(event) => event,
            Err(event) => return Step::App(event),
        };
        let end = cx.part(wrap, |cx| chooser.event(event, cx));
        self.end(cx, end)
    }

    /// `Step::Chosen` if that was a file whose path was typed.
    pub fn receive<M: Send + 'static>(&mut self, message: Message, cx: &Cx<M>, wrap: fn(Message) -> M) -> Step<M, W> {
        let Some((chooser, _)) = &mut self.open else { return Step::Taken };
        cx.redraw();
        let end = cx.part(wrap, |cx| chooser.receive(message, cx));
        self.end(cx, end)
    }

    fn end<M: Send + 'static>(&mut self, cx: &Cx<M>, end: Option<End>) -> Step<M, W> {
        let Some(end) = end else { return Step::Taken };
        cx.redraw();
        if let Some(pictures) = &self.pictures {
            pictures.clear();
        }
        match (end, self.open.take()) {
            (End::Chosen(folder), Some((_, what_for))) => Step::Chosen(folder, what_for),
            _ => Step::Taken,
        }
    }

    /// Over everything else.
    pub fn draw(&mut self, c: &Canvas) -> Result<()> {
        self.open.as_mut().map_or(Ok(()), |(chooser, _)| chooser.draw(c, self.top))
    }
}

enum End {
    Cancelled,
    Chosen(PathBuf),
}

type Context<'a> = &'a Cx<Message>;

impl Chooser {
    fn go(&mut self, cx: Context, place: Option<PathBuf>) {
        (self.place, self.entries, self.marked, self.scroll) = (place.clone(), None, None, 0);
        self.field = Field::default();
        self.rows.clear();
        self.wrong.clear();
        self.number += 1;
        if let Some(pictures) = &self.pictures {
            pictures.clear();
        }
        if let Some(place) = place {
            let (number, files) = (self.number, self.ask.files.clone());
            cx.poster.run(move || Message::Listed(number, list(&place, files.as_ref())));
        } else {
            self.show_drives();
        }
        cx.redraw();
    }

    fn show_drives(&mut self) {
        let drives = self.places.iter().filter(|p| is_drive(&p.path));
        let drives: Vec<_> = drives.map(|p| Entry { name: p.name.clone(), path: p.path.clone(), file: None }).collect();
        self.entries = Some(Ok(drives));
        self.filter();
    }

    fn up(&mut self, cx: Context) {
        if let Some(place) = self.place.clone() {
            self.go(cx, place.parent().map(Path::to_path_buf));
        }
    }

    fn all(&self) -> &[Entry] {
        self.entries.as_ref().and_then(|e| e.as_ref().ok()).map_or(&[], |e| e)
    }

    fn filter(&mut self) {
        let text = self.field.text().trim().to_lowercase();
        let some = if is_path(&text) { "" } else { &*text };
        let fits: Vec<(usize, bool)> = self
            .all()
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                let name = e.name.to_lowercase();
                name.contains(some).then(|| (i, name.starts_with(some)))
            })
            .collect();
        // those that begin with it first
        self.rows = fits.iter().filter(|f| f.1).chain(fits.iter().filter(|f| !f.1)).map(|f| f.0).collect();
        // Enter goes into the first one, or makes it
        self.marked = (!some.is_empty() && self.count() > 0).then_some(0);
        self.scroll = 0;
    }

    /// The name of the folder that could be made: what is typed, unless there is one already.
    fn new_name(&self) -> Option<String> {
        let text = self.field.text().trim().to_string();
        let there = |e: &Entry| e.name.to_lowercase() == text.to_lowercase();
        let can = self.ask.create && self.place.is_some() && matches!(self.entries, Some(Ok(_)));
        (can && fits_as_name(&text) && !self.all().iter().any(there)).then_some(text)
    }

    fn count(&self) -> usize {
        self.rows.len() + self.new_name().is_some() as usize
    }

    fn entry(&self, row: usize) -> Option<&Entry> {
        self.all().get(*self.rows.get(row)?)
    }

    /// What the button would take: the marked folder, or the one that is open.
    fn meant(&self) -> Option<&Path> {
        match self.marked {
            _ if self.ask.files.is_some() => self.entry(self.marked?).filter(|e| e.file.is_some()).map(|e| &*e.path),
            Some(row) => self.entry(row).map(|e| &*e.path),
            None if matches!(self.entries, Some(Err(_))) => None,
            None => self.place.as_deref(),
        }
    }

    /// Takes a file, goes into a folder, or makes the one that is offered.
    fn enter(&mut self, cx: Context, row: usize) -> Option<End> {
        if let Some((path, file)) = self.entry(row).map(|e| (e.path.clone(), e.file.is_some())) {
            if file {
                return Some(End::Chosen(path));
            }
            self.go(cx, Some(path));
            return None;
        }
        let (Some(name), Some(place)) = (self.new_name().filter(|_| row == self.rows.len()), &self.place) else {
            return None;
        };
        let (path, number) = (place.join(name), self.number);
        cx.poster.run(move || {
            let made = std::fs::create_dir(&path);
            Message::Made(number, made.map(|()| path).map_err(|e| format!("The folder couldn’t be made: {e}")))
        });
        None
    }

    fn mark(&mut self, row: usize) {
        let row = row.min(self.count().saturating_sub(1));
        self.marked = (self.count() > 0).then_some(row);
        self.scroll = self.scroll.clamp((row + 1).saturating_sub(self.fit), row);
    }

    fn press(&mut self, cx: Context, hit: Hit, double: bool) -> Option<End> {
        match hit {
            Hit::Nothing | Hit::Field => {}
            Hit::Up => self.up(cx),
            Hit::Go(place) => self.go(cx, place),
            // the offer to make one has no second meaning
            // and a click on a file can only mean that one
            Hit::Row(row) if double || row == self.rows.len() || self.ask.files.is_some() => {
                cx.redraw();
                return self.enter(cx, row);
            }
            Hit::Row(row) => self.mark(row),
            Hit::Into(row) => {
                cx.redraw();
                return self.enter(cx, row);
            }
            Hit::Take(folder) if self.ask.files.is_some() => self.go(cx, Some(folder)),
            Hit::Take(folder) => return Some(End::Chosen(folder)),
            Hit::Choose => return self.meant().map(|p| End::Chosen(p.into())),
            Hit::Cancel => return Some(End::Cancelled),
        }
        cx.redraw();
        None
    }

    fn key(&mut self, cx: Context, key: Key) -> Option<End> {
        cx.redraw();
        let row = self.marked;
        match key.code {
            VK_ESCAPE if !self.field.is_empty() => {
                self.field = Field::default();
                self.filter();
            }
            VK_ESCAPE => return Some(End::Cancelled),
            VK_TAB => {
                self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift);
                self.tabbed = true;
            }
            VK_RETURN if key.ctrl => return self.press(cx, Hit::Choose, false),
            VK_RETURN if self.tabbed && self.hot.is_some() => {
                let hit = self.hot.take()?;
                self.tabbed = false;
                return self.press(cx, hit, false);
            }
            VK_RETURN => {
                let text = self.field.text().trim().trim_matches('"').to_string();
                if is_path(&text) {
                    let (number, files) = (self.number, self.ask.files.is_some());
                    cx.poster.run(move || {
                        let path = PathBuf::from(if text.ends_with(':') { text + "\\" } else { text });
                        let fits = |p: &PathBuf| p.is_dir() || (files && p.is_file());
                        Message::Typed(number, std::path::absolute(path).ok().filter(fits))
                    });
                    return None;
                }
                match row {
                    Some(row) => return self.enter(cx, row),
                    None if text.is_empty() => return self.press(cx, Hit::Choose, false),
                    None => {} // nothing is called like this: not the folder around it instead
                }
            }
            VK_UP if key.alt => self.up(cx),
            VK_BACK if self.field.is_empty() => self.up(cx),
            VK_UP => self.mark(row.unwrap_or(0).saturating_sub(1)),
            VK_DOWN => self.mark(row.map_or(0, |r| r + 1)),
            VK_PRIOR => self.mark(row.unwrap_or(0).saturating_sub(self.fit)),
            VK_NEXT => self.mark(row.unwrap_or(0) + self.fit),
            _ => {
                if self.field.key(&key) == Edited::Text {
                    self.typed();
                }
            }
        }
        None
    }

    fn typed(&mut self) {
        self.wrong.clear();
        self.tabbed = false;
        self.filter();
    }

    fn event(&mut self, event: Event<Message>, cx: Context) -> Option<End> {
        match event {
            Event::Key(key) => return self.key(cx, key),
            Event::Char(c) => {
                if self.field.typed(c) {
                    self.typed();
                    cx.redraw();
                }
            }
            Event::Move(x, y) => {
                if let Some(part) = self.line.drag(y) {
                    self.scroll = (part * self.count().saturating_sub(self.fit) as f32).round() as usize;
                    cx.redraw();
                } else if self.field.drag(x) {
                    cx.redraw();
                } else {
                    let line = self.line.point(x, y);
                    let hot = if self.line.is_hot() { None } else { page::hit(&self.spots, x, y) };
                    if hot != self.hot || line {
                        (self.hot, self.tabbed) = (hot, false);
                        cx.redraw();
                    }
                }
            }
            Event::Leave => {
                self.line.point(-1.0, -1.0);
                self.hot = None;
                cx.redraw();
            }
            Event::Down { button: Button::Left, x, y, double } => {
                if let Some(part) = self.line.grab(x, y) {
                    self.scroll = (part * self.count().saturating_sub(self.fit) as f32).round() as usize;
                    cx.capture();
                    cx.redraw();
                    return None;
                }
                let hit = page::hit(&self.spots, x, y)?;
                // the second half of a double click that has already gone into a folder
                let late = double && self.pressed != self.number && matches!(hit, Hit::Row(_) | Hit::Into(_));
                self.pressed = self.number;
                if late {
                    return None;
                }
                if hit == Hit::Field {
                    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                    self.field.press(x, double, shift);
                    cx.capture();
                }
                return self.press(cx, hit, double);
            }
            Event::Down { button: Button::Back, .. } => self.up(cx),
            Event::Up { button: Button::Left, .. } => {
                if self.line.let_go() | self.field.let_go() {
                    cx.release();
                    cx.redraw();
                }
            }
            Event::Up { button: Button::Right, x, y } if page::hit(&self.spots, x, y) == Some(Hit::Field) => {
                let (items, poster) = (self.field.menu(Message::Edit), cx.poster.clone());
                cx.later(move |hwnd| {
                    if let Some(message) = menu(hwnd, items) {
                        poster.post(message);
                    }
                });
            }
            Event::Lost => {
                self.line.let_go();
                self.field.let_go();
            }
            Event::Wheel { by, .. } => {
                self.scroll = self.wheel.scroll(by, self.scroll, self.count(), self.fit);
                cx.redraw();
            }
            _ => {}
        }
        None
    }

    fn receive(&mut self, message: Message, cx: Context) -> Option<End> {
        match message {
            Message::Picture(key, pixels) => self.arrived.push((key, pixels)),
            Message::Listed(number, entries) if number == self.number => {
                self.entries = Some(entries);
                self.filter();
            }
            Message::Places(places) => {
                // the slower answer has more in it
                if places.len() >= self.places.len() {
                    self.places = places;
                    if self.place.is_none() {
                        self.show_drives();
                    }
                }
            }
            Message::Typed(number, folder) if number == self.number => match folder {
                Some(file) if self.ask.files.is_some() && !file.is_dir() => return Some(End::Chosen(file)),
                Some(folder) => self.go(cx, Some(folder)),
                None if self.ask.files.is_some() => self.wrong = "There is nothing with this name.".into(),
                None => self.wrong = "There is no such folder.".into(),
            },
            Message::Made(number, made) if number == self.number => match made {
                Ok(folder) => self.go(cx, Some(folder)),
                Err(why) => self.wrong = why,
            },
            Message::Edit(code) if self.field.edit(code) == Edited::Text => self.typed(),
            _ => {}
        }
        None
    }

    // ---- drawing ----

    fn draw(&mut self, c: &Canvas, strip: f32) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        for (key, pixels) in self.arrived.drain(..) {
            if let Some(pictures) = &self.pictures {
                pictures.loaded(c, key, pixels);
            }
        }
        let around = rect(0.0, strip * d, c.width, c.height);
        c.covered();
        c.fill(around, 0x000000, 0.45);
        let wide = (c.width - 32.0 * d).min(820.0 * d);
        let high = (c.height - strip * d - 28.0 * d).min(600.0 * d);
        let (left, top) = (((c.width - wide) / 2.0).round(), ((c.height + strip * d - high) / 2.0).round());
        let card = rect(left, top, left + wide, top + high);
        c.panel(card, PANEL);
        let mut p = Page {
            canvas: c,
            hot: self.hot.clone(),
            spots: vec![(around, Hit::Nothing)],
            left: card.left + 18.0 * d,
            right: card.right - 18.0 * d,
            y: card.top + 14.0 * d,
        };
        let head = rect(p.left, p.y, p.right - 40.0 * d, p.y + 28.0 * d);
        c.line_in(self.ask.title, head, 18.0, true, Align::Left, t.text)?;
        let close = rect(p.right - 30.0 * d, p.y, p.right, p.y + 28.0 * d);
        self.small(&mut p, close, "\u{E711}", Hit::Cancel)?;

        // the button at the bottom says what it takes
        let foot = card.bottom - 48.0 * d;
        let new = self.marked.filter(|row| *row == self.rows.len()).and_then(|row| Some((row, self.new_name()?)));
        let (words, hit) = match (new, self.meant().map(name_of)) {
            (Some((row, name)), _) => (format!("Make “{}”", shortened(&name)), Some(Hit::Into(row))),
            (_, Some(name)) => (format!("{} “{}”", self.ask.button, shortened(&name)), Some(Hit::Choose)),
            _ => (self.ask.button.to_string(), None),
        };
        let width = p.button_width(&words)?;
        if let Some(hit) = hit {
            p.button_of(width, &words, p.right - width, foot, true, hit)?;
        } else {
            let area = rect(p.right - width, foot, p.right, foot + 34.0 * d);
            c.round_box(area, 10.0, t.raised, 1.0);
            c.line_in(&words, area, 13.0, true, Align::Centre, t.dim)?;
        }
        let cancel = p.button_width("Cancel")?;
        let at = p.right - width - 10.0 * d - cancel;
        p.button_of(cancel, "Cancel", at, foot, false, Hit::Cancel)?;
        if !self.wrong.is_empty() {
            let area = rect(p.left, foot, at - 12.0 * d, foot + 34.0 * d);
            c.line_in(&self.wrong, area, 13.0, true, Align::Left, t.bad)?;
        }

        let body = rect(p.left, p.y + 40.0 * d, p.right, foot - 14.0 * d);
        let side = if wide > 560.0 * d { SIDE * d } else { 0.0 };
        if side > 0.0 {
            self.side(&mut p, rect(body.left - 6.0 * d, body.top, body.left + side - 12.0 * d, body.bottom))?;
        }
        self.address(&mut p, rect(body.left + side, body.top, body.right, body.top + 30.0 * d))?;
        let field = rect(body.left + side, body.top + 36.0 * d, body.right, body.top + 72.0 * d);
        c.field(field, true);
        let find = rect(field.left + 4.0 * d, field.top, field.left + 34.0 * d, field.bottom);
        c.symbol("\u{E721}", find, 14.0, t.dim)?;
        p.spots.push((field, Hit::Field));
        let hint = if self.ask.create { "Find, make a new one, or paste a path" } else { "Find, or paste a path" };
        let inner = rect(field.left + 36.0 * d, field.top, field.right - 10.0 * d, field.bottom);
        self.field.draw(c, inner, 14.0, true, hint)?;
        self.list(&mut p, rect(body.left + side, field.bottom + 8.0 * d, body.right, body.bottom))?;
        self.spots = p.spots;
        Ok(())
    }

    fn small(&self, p: &mut Page<Hit>, area: Rect, symbol: &str, hit: Hit) -> Result<()> {
        let (c, t) = (p.canvas, p.canvas.theme);
        c.round_box(area, 7.0, t.raised, c.fade(("small", symbol), area, p.is_hot(&hit)));
        c.symbol(symbol, area, 12.0, t.dim)?;
        p.spots.push((area, hit));
        Ok(())
    }

    /// Folders from before, those everybody has, and the drives: as many as there is room for.
    fn side(&self, p: &mut Page<Hit>, area: Rect) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let mut y = area.top;
        let mut line = |p: &mut Page<Hit>, symbol: &str, name: &str, open: bool, hit: Hit| -> Result<()> {
            let row = rect(area.left, y, area.right, y + 30.0 * d);
            if row.bottom <= area.bottom {
                c.round_box(row, 7.0, t.raised, 0.8 * c.fade(("side", &symbol, name), row, p.is_hot(&hit)));
                c.round_box(row, 7.0, t.accent, if open { 0.18 } else { 0.0 });
                c.symbol(symbol, rect(row.left + 2.0 * d, y, row.left + 30.0 * d, row.bottom), 14.0, t.accent)?;
                let words = rect(row.left + 34.0 * d, y, row.right - 6.0 * d, row.bottom);
                c.line_in(name, words, 13.0, open, Align::Left, t.text)?;
                p.spots.push((row, hit));
                y = row.bottom;
            }
            Ok(())
        };
        for folder in self.ask.before.iter().take(4) {
            line(p, "\u{E81C}", &name_of(folder), false, Hit::Take(folder.clone()))?;
        }
        for place in &self.places {
            let open = self.place.as_ref() == Some(&place.path);
            line(p, place.symbol, &place.name, open, Hit::Go(Some(place.path.clone())))?;
        }
        Ok(())
    }

    /// Where one is. Each part can be pressed; the first ones go when there is no room.
    fn address(&self, p: &mut Page<Hit>, area: Rect) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        self.small(p, rect(area.left, area.top, area.left + 32.0 * d, area.bottom), "\u{E74A}", Hit::Up)?;
        let mut parts = self.place.as_deref().map(crumbs).unwrap_or_default();
        let mut widths = Vec::new();
        for part in &parts {
            widths.push(c.measure(&part.0, 13.0, true)?.min(180.0 * d) + 14.0 * d);
        }
        let room = area.right - area.left - 40.0 * d - 60.0 * d;
        while parts.len() > 1 && widths.iter().sum::<f32>() + widths.len() as f32 * 12.0 * d > room {
            parts.remove(0);
            widths.remove(0);
        }
        let mut x = area.left + 38.0 * d;
        let all = c.measure("This PC", 13.0, true)? + 14.0 * d;
        let first = std::iter::once(("This PC".to_string(), None, all));
        let rest = parts.into_iter().zip(widths).map(|((name, path), width)| (name, Some(path), width));
        for (at, (name, path, width)) in first.chain(rest).enumerate() {
            if at > 0 {
                c.symbol("\u{E76C}", rect(x, area.top, x + 12.0 * d, area.bottom), 8.0, t.dim)?;
                x += 12.0 * d;
            }
            let part = rect(x, area.top + 2.0 * d, (x + width).min(area.right), area.bottom - 2.0 * d);
            let (hit, here) = (Hit::Go(path.clone()), path == self.place);
            c.round_box(part, 6.0, t.raised, c.fade(("crumb", at), part, p.is_hot(&hit)));
            c.line_in(&name, part, 13.0, true, Align::Centre, if here { t.text } else { t.dim })?;
            p.spots.push((part, hit));
            x = part.right;
        }
        Ok(())
    }

    fn list(&mut self, p: &mut Page<Hit>, area: Rect) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let high = if self.pictures.is_some() { HIGH } else { ROW } * d;
        c.card(area, CONTROL);
        let inner = rect(area.left, area.top + 4.0 * d, area.right, area.bottom - 4.0 * d);
        self.fit = (((inner.bottom - inner.top) / high) as usize).max(1);
        let (count, new) = (self.count(), self.new_name());
        if count == 0 {
            self.line.hide();
            let words = match &self.entries {
                None => "",
                Some(Err(why)) => why,
                Some(Ok(all)) => match &self.ask.files {
                    Some(files) if all.is_empty() => &format!("No {} in here", files.what),
                    Some(_) => "Nothing has this name",
                    None if all.is_empty() => "No folders in here",
                    None => "No folder has this name",
                },
            };
            return c.line_in(words, area, 13.0, false, Align::Centre, t.dim);
        }
        self.scroll = self.scroll.min(count.saturating_sub(self.fit));
        let roll = c.roll(("folders", &self.place), self.scroll, high);
        let (spots, clip) = (p.spots.len(), c.clip(inner));
        for row in roll.first..(roll.first + self.fit + 1).min(count) {
            let y = inner.top + (row - roll.first) as f32 * high - roll.up;
            let line = rect(area.left + 4.0 * d, y, area.right - 12.0 * d, y + high);
            let (hit, into) = (Hit::Row(row), Hit::Into(row));
            if self.marked == Some(row) {
                c.round_box(line, 7.0, t.accent, 0.2);
            }
            let over = p.is_hot(&hit) || p.is_hot(&into);
            c.round_box(line, 7.0, t.raised, 0.7 * c.fade(("row", row), line, over));
            let sign = rect(line.left + 4.0 * d, y, line.left + 34.0 * d, line.bottom);
            let words = rect(line.left + 38.0 * d, y, line.right - 40.0 * d, line.bottom);
            p.spots.push((line, hit));
            let Some(entry) = self.entry(row) else {
                c.symbol("\u{E8F4}", sign, 15.0, t.accent)?;
                let name = format!("Make a new folder “{}”", new.as_deref().unwrap_or_default());
                c.line_in(&name, words, 13.0, true, Align::Left, t.text)?;
                continue;
            };
            if let Some((about, picture)) = &entry.file {
                let side = (PICTURE * d).round();
                let place = rect(line.left + 4.0 * d, (y + 5.0 * d).round(), line.left + 4.0 * d + side, 0.0);
                let place = rect(place.left, place.top, place.right, place.top + side);
                let picture = picture.as_ref().zip(self.pictures.as_ref());
                match picture.and_then(|(name, all)| all.get(name, side as u32)) {
                    Some(image) => {
                        let (w, h) = (image.width, image.height);
                        let scale = (side / w.max(h).max(1.0)).min(1.0);
                        let (w, h) = ((w * scale).round(), (h * scale).round());
                        let (x, y) = ((place.left + (side - w) / 2.0).round(), (place.top + (side - h) / 2.0).round());
                        c.draw_image(&image, rect(x, y, x + w, y + h), 1.0);
                    }
                    None => c.symbol("\u{E8A5}", place, 18.0, t.dim)?,
                }
                let words = rect(place.right + 12.0 * d, y + 5.0 * d, line.right - 8.0 * d, y + 26.0 * d);
                c.line_in(&entry.name, words, 13.0, false, Align::Left, t.text)?;
                let below = rect(words.left, words.bottom - 2.0 * d, words.right, line.bottom - 5.0 * d);
                c.line_in(about, below, 12.0, false, Align::Left, t.dim)?;
                continue;
            }
            let sign =
                if self.pictures.is_some() { rect(sign.left, y, sign.left + PICTURE * d, line.bottom) } else { sign };
            let words = rect(sign.right + 8.0 * d, y, words.right, line.bottom);
            c.symbol(if is_drive(&entry.path) { "\u{EDA2}" } else { "\u{E8B7}" }, sign, 15.0, t.accent)?;
            c.line_in(&entry.name, words, 13.0, false, Align::Left, t.text)?;
            let arrow = rect(line.right - 34.0 * d, y + 3.0 * d, line.right - 4.0 * d, line.bottom - 3.0 * d);
            c.round_box(arrow, 6.0, t.text, 0.1 * c.fade(("into", row), arrow, p.is_hot(&into)));
            c.symbol("\u{E76C}", arrow, 10.0, t.dim)?;
            p.spots.push((arrow, into));
        }
        drop(clip);
        page::within(&mut p.spots, spots, inner);
        let most = count.saturating_sub(self.fit).max(1) as f32;
        let part = self.fit as f32 / count as f32;
        self.line.draw(c, inner, area.right - 6.0 * d, part, roll.at / most, t.dim);
        Ok(())
    }
}

/// A name that fits on a button.
fn shortened(name: &str) -> String {
    if name.chars().count() <= 28 {
        return name.into();
    }
    name.chars().take(26).chain(['…']).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let parts = crumbs(Path::new("C:\\Users\\Ana"));
        let names: Vec<_> = parts.iter().map(|p| &*p.0).collect();
        assert_eq!(names, ["C:", "Users", "Ana"]);
        assert_eq!((parts[0].1.to_str(), parts[2].1.to_str()), (Some("C:\\"), Some("C:\\Users\\Ana")));
        let parts = crumbs(Path::new(r"\\nas\films\new"));
        assert_eq!(parts.len(), 2);
        assert_eq!((name_of(Path::new("D:\\")), name_of(Path::new("D:\\a b"))), ("D:\\".into(), "a b".into()));
    }

    #[test]
    fn names_and_paths() {
        assert!(is_path("D:\\x") && is_path(r"\\nas\films") && !is_path("films"));
        assert!(fits_as_name("My films 2") && !fits_as_name("a/b") && !fits_as_name("a.") && !fits_as_name(""));
    }

    #[test]
    fn only_folders() {
        let home = std::env::temp_dir().join(format!("fast-folders-{}", std::process::id()));
        for name in ["b10", "b2", "a"] {
            std::fs::create_dir_all(home.join(name)).unwrap();
        }
        std::fs::write(home.join("file.txt"), "x").unwrap();
        std::fs::write(home.join("a.JPG"), "x").unwrap();
        let names = |files: Option<Files>| -> Vec<String> {
            list(&home, files.as_ref()).unwrap().into_iter().map(|e| e.name).collect()
        };
        let pictures = Files { what: "pictures", kinds: &["png", "jpg"], previews: false };
        let all =
            [names(None), names(Some(pictures)), names(Some(Files { what: "files", kinds: &[], previews: false }))];
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(all[0], ["a", "b2", "b10"]);
        assert_eq!(all[1], ["a", "b2", "b10", "a.JPG"], "folders first");
        assert_eq!(all[2], ["a", "b2", "b10", "a.JPG", "file.txt"]);
        assert!(list(&home, None).is_err());
    }
}
