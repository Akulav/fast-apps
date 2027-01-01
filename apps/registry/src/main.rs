//! Fast Registry: a registry explorer. `change.rs` changes things and undoes it, `find.rs` searches, `data.rs` is what
//! values look like. This file is the window; `view.rs` draws it.
#![windows_subsystem = "windows"]

mod change;
mod data;
mod find;
mod view;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use fast_common::canvas::{Canvas, Image, Rect, inside};
use fast_common::folders::{self, Ask, Files, Folders, Step};
use fast_common::hive::{self, Error, Place, ROOTS, Tree, Value};
use fast_common::page::{self, Spot};
use fast_common::scroll::{Line, Wheel};
use fast_common::text::{Edited, Field};
use fast_common::theme::Choice;
use fast_common::window::{self, App, Button, Cx, Event, Item, Key, Options};
use fast_common::{apps, dialog, registry, shell, text, update};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

use change::Change;
use data::Way;
use find::{Found, Progress};

const KEY: &str = "Software\\Akulav\\Fast Registry";
const LAST: &str = "Last";
const FAVOURITES: &str = "Favourites";
const NOTICE: usize = 1;
const SEARCHING: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Section {
    General,
    About,
}

/// Which part has the keyboard.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Focus {
    Tree,
    Values,
    Address,
    Search,
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Back,
    Forward,
    Up,
    Star,
    Administrator,
    Settings,
    Address,
    Search,
    /// A search only below the open key, or everywhere.
    Here,
    /// Ends the search and shows the key again.
    EndSearch,
    /// A line of the tree, and the arrow in front of it.
    Node(usize),
    Arrow(usize),
    Value(usize),
    Found(usize),
    // the panel over the window
    Name,
    Data(usize),
    Kind(u32),
    Ok,
    Cancel,
    Section(Section),
    Close,
    Theme(Choice),
    Copies,
    Author,
    Project,
    Launcher,
}

#[derive(Clone, Copy, Debug)]
enum Command {
    NewKey,
    NewValue(u32),
    Edit,
    Rename,
    Delete,
    CopyPlace,
    CopyName,
    CopyData,
    Export,
    Import,
    Again,
    AddFavourite,
    RemoveFavourite,
    Favourite(usize),
    FieldKey(VIRTUAL_KEY),
}

enum Message {
    Folders(folders::Message),
    /// The keys in some keys, and with `Some` the one to show.
    Read {
        number: u64,
        keys: Vec<(Place, Vec<(String, bool)>)>,
        open: Option<Opened>,
    },
    Changed {
        change: Change,
        result: hive::Result<()>,
        back: Option<bool>,
    },
    /// What is in a key that shall be deleted.
    Asked(Place, hive::Result<Tree>),
    Searched(u64, Vec<Found>),
    SearchDone(u64),
    Chose(Command),
    Told(String),
    Imported(std::result::Result<(), String>),
    ImportFrom(PathBuf),
    Update(update::State),
}

/// A key that was read to be shown.
struct Opened {
    place: Place,
    values: hive::Result<Vec<Value>>,
    /// The value to mark.
    mark: Option<String>,
}

type Context<'a> = &'a Cx<Message>;

/// A line of the tree.
struct Node {
    place: Place,
    depth: usize,
    /// Are there keys in it?
    more: bool,
}

/// The panel over the window.
enum Panel {
    /// A value is changed or made (without `before`).
    Value {
        before: Option<Value>,
        kind: u32,
        way: Way,
        name: Field,
        data: Vec<Field>,
        at: usize,
        wrong: String,
    },
    /// A new name for a key, or for the value called so.
    Name {
        value: Option<String>,
        name: Field,
        wrong: String,
    },
    NewKey {
        name: Field,
        wrong: String,
    },
    /// Delete this key? None while it is being counted.
    Delete {
        place: Place,
        tree: Option<Tree>,
    },
    DeleteValue(String),
    Import(PathBuf),
}

struct Search {
    number: u64,
    found: Vec<Found>,
    progress: Arc<Progress>,
    done: bool,
    marked: usize,
    scroll: usize,
}

struct Explorer {
    children: HashMap<Place, Vec<(String, bool)>>,
    open: HashSet<Place>,
    nodes: Vec<Node>,
    place: Place,
    /// The key that `values` are from: another one than `place` while that is being read.
    shown: Place,
    values: Vec<Value>,
    error: Option<Error>,
    marked: Option<usize>,
    back: Vec<Place>,
    forward: Vec<Place>,
    /// Counts what is asked for: older answers are not wanted.
    number: u64,
    /// Counts the searches.
    searches: u64,
    undo: Vec<Change>,
    redo: Vec<Change>,
    busy: bool,
    focus: Focus,
    address: Field,
    words: Field,
    here: bool,
    search: Option<Search>,
    panel: Option<Panel>,
    favourites: Vec<Place>,
    section: Option<Section>,
    // the lists: rows scrolled away, rows that fit, the line at the edge
    tree_scroll: usize,
    tree_fit: usize,
    tree_line: Line,
    tree_area: Rect,
    scroll: usize,
    fit: usize,
    line: Line,
    wheel: Wheel,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    mouse: (f32, f32),
    icon: Option<Image>,
    folders: Folders<()>,
    notice: Option<(String, bool)>,
    notice_area: Rect,
    elevated: bool,
}

/// The keys in one, by name, and if there are others in those.
fn keys_of(place: &Place) -> Vec<(String, bool)> {
    let mut keys = hive::keys(place).unwrap_or_default();
    keys.sort_by_cached_key(|k| k.to_lowercase());
    keys.into_iter().map(|k| (k.clone(), hive::has_keys(&place.join(&k)))).collect()
}

fn values_of(place: &Place) -> hive::Result<Vec<Value>> {
    if place.path.is_empty() && !hive::exists(place) {
        return Ok(Vec::new());
    }
    let mut values = hive::values(place)?;
    values.sort_by_cached_key(|v| v.name.to_lowercase()); // the key's own has no name and comes first
    Ok(values)
}

/// The nearest key above that is there.
fn nearest(place: &Place) -> Place {
    let mut place = place.clone();
    while !place.path.is_empty() && !hive::exists(&place) {
        place = place.parent().unwrap_or_default();
    }
    place
}

/// The keys that a key is in, from the top.
fn above(place: &Place) -> Vec<Place> {
    let mut all: Vec<Place> = std::iter::successors(place.parent(), Place::parent).collect();
    all.reverse();
    all
}

impl Explorer {
    fn new(cx: Context, canvas: &Canvas, start: Option<Place>) -> Self {
        let last = start.or_else(|| Place::parse(&registry::read_text(KEY, LAST)?));
        let favourites = registry::read_text(KEY, FAVOURITES).unwrap_or_default();
        let mut app = Explorer {
            children: HashMap::new(),
            open: HashSet::new(),
            nodes: Vec::new(),
            place: Place::new(hive::USER, ""),
            shown: Place::default(),
            values: Vec::new(),
            error: None,
            marked: None,
            back: Vec::new(),
            forward: Vec::new(),
            number: 0,
            searches: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            busy: false,
            focus: Focus::Tree,
            address: Field::default(),
            words: Field::default(),
            here: false,
            search: None,
            panel: None,
            favourites: favourites.lines().filter_map(Place::parse).collect(),
            section: None,
            tree_scroll: 0,
            tree_fit: 1,
            tree_line: Line::default(),
            tree_area: Rect::default(),
            scroll: 0,
            fit: 1,
            line: Line::default(),
            wheel: Wheel::default(),
            spots: Vec::new(),
            hot: None,
            mouse: (-1.0, -1.0),
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-registry.ico")),
            folders: Folders::default(),
            notice: None,
            notice_area: canvas.notice_box(),
            elevated: shell::elevated(),
        };
        app.read(cx, last.unwrap_or(Place::new(hive::USER, "Software")), None);
        cx.poster.run(|| Message::Update(update::soon()));
        app
    }

    // ---- reading ----

    /// Shows a key: reads it and those above it. It is the open one at once: a held key must not wait for the reading.
    fn read(&mut self, cx: Context, place: Place, mark: Option<String>) {
        self.place = place.clone();
        self.number += 1;
        let number = self.number;
        cx.poster.run(move || {
            let there = nearest(&place);
            let keys = above(&there).into_iter().chain([there.clone()]).map(|p| (p.clone(), keys_of(&p))).collect();
            let values = values_of(&there);
            Message::Read { number, keys, open: Some(Opened { place: there, values, mark }) }
        });
    }

    /// Goes to another key, which can be gone back from.
    fn go(&mut self, cx: Context, place: Place) {
        if place != self.place {
            self.back.push(self.place.clone());
            self.forward.clear();
        }
        self.read(cx, place, None);
    }

    fn history(&mut self, cx: Context, back: bool) {
        let (from, to) = if back { (&mut self.back, &mut self.forward) } else { (&mut self.forward, &mut self.back) };
        if let Some(place) = from.pop() {
            to.push(self.place.clone());
            self.read(cx, place, None);
        }
    }

    /// Reads everything that is shown again.
    fn again(&mut self, cx: Context) {
        let mark = self.marked.and_then(|m| self.values.get(m)).map(|v| v.name.clone());
        self.read(cx, self.place.clone(), mark);
        let open: Vec<Place> = self.open.iter().cloned().collect();
        let number = self.number;
        cx.poster.run(move || {
            let keys = open.into_iter().filter(hive::exists).map(|p| (p.clone(), keys_of(&p))).collect();
            Message::Read { number, keys, open: None }
        });
    }

    fn toggle(&mut self, cx: Context, at: usize) {
        let Some(node) = self.nodes.get(at).filter(|n| n.more) else { return };
        let place = node.place.clone();
        if !self.open.remove(&place) {
            self.open.insert(place.clone());
            if !self.children.contains_key(&place) {
                let number = self.number;
                cx.poster.run(move || Message::Read {
                    number,
                    keys: vec![(place.clone(), keys_of(&place))],
                    open: None,
                });
            }
        }
        self.lay_out();
    }

    /// The lines of the tree: what is open, and what is in that.
    fn lay_out(&mut self) {
        fn add(app: &Explorer, place: Place, depth: usize, more: bool, out: &mut Vec<Node>) {
            let open = app.open.contains(&place);
            out.push(Node { place: place.clone(), depth, more });
            if open {
                for (name, more) in app.children.get(&place).into_iter().flatten() {
                    add(app, place.join(name), depth + 1, *more, out);
                }
            }
        }
        let mut nodes = Vec::new();
        for root in 0..ROOTS.len() {
            add(self, Place::new(root, ""), 0, true, &mut nodes);
        }
        self.nodes = nodes;
    }

    fn node(&self) -> Option<usize> {
        self.nodes.iter().position(|n| n.place == self.place)
    }

    /// Scrolls the tree so that the open key can be seen.
    fn show_node(&mut self) {
        if let Some(at) = self.node()
            && !(self.tree_scroll..self.tree_scroll + self.tree_fit).contains(&at)
        {
            self.tree_scroll = at.saturating_sub(self.tree_fit / 3);
        }
    }

    fn show_value(&mut self) {
        if let Some(at) = self.marked {
            self.scroll = self.scroll.clamp((at + 1).saturating_sub(self.fit), at);
        }
    }

    // ---- searching ----

    fn start_search(&mut self, cx: Context) {
        let wanted = self.words.text().trim().to_string();
        self.end_search(cx);
        if wanted.is_empty() {
            return;
        }
        self.searches += 1;
        let (number, progress) = (self.searches, Arc::new(Progress::default()));
        let start = if self.here { vec![self.place.clone()] } else { find::everywhere() };
        let search =
            Search { number, found: Vec::new(), progress: progress.clone(), done: false, marked: 0, scroll: 0 };
        self.search = Some(search);
        let poster = cx.poster.clone();
        cx.poster.run(move || {
            find::find(&start, &wanted, &progress, &|found| {
                poster.post(Message::Searched(number, found));
            });
            Message::SearchDone(number)
        });
        cx.timer(SEARCHING, 100);
        self.focus = Focus::Values;
    }

    fn end_search(&mut self, cx: Context) {
        if let Some(search) = self.search.take() {
            search.progress.stop.store(true, Relaxed);
            cx.stop_timer(SEARCHING);
        }
    }

    fn open_found(&mut self, cx: Context, at: usize) {
        let Some(found) = self.search.as_ref().and_then(|s| s.found.get(at)).cloned() else { return };
        self.end_search(cx);
        self.focus = if found.value.is_some() { Focus::Values } else { Focus::Tree };
        if found.place != self.place {
            self.back.push(self.place.clone());
            self.forward.clear();
        }
        self.read(cx, found.place, found.value.map(|v| v.0));
    }

    // ---- changing ----

    /// Carries out a change on another thread. `back`: it undoes one (true), or does it again (false).
    fn change(&mut self, cx: Context, change: Change, back: Option<bool>) {
        if std::mem::replace(&mut self.busy, true) {
            return self.notify(cx, "The last change isn’t done yet. This one was not made.".into());
        }
        cx.poster.run(move || {
            // a key never goes without a copy on the disk
            let kept = match &change {
                Change::Key { place, before: Some(tree), after: None } if *tree != Tree::default() => {
                    change::keep_copy(place, tree)
                }
                _ => Ok(()),
            };
            let result = kept.map_err(Error::Other).and_then(|_| change.carry_out());
            Message::Changed { change, result, back }
        });
    }

    fn undo(&mut self, cx: Context, back: bool) {
        let from = if back { &self.undo } else { &self.redo };
        match from.last() {
            Some(change) => {
                let change = if back { change.opposite() } else { change.clone() };
                self.change(cx, change, Some(back));
            }
            None => self.notify(cx, if back { "Nothing to undo." } else { "Nothing to do again." }.into()),
        }
    }

    fn changed(&mut self, cx: Context, change: Change, result: hive::Result<()>, back: Option<bool>) {
        self.busy = false;
        if let Err(e) = result {
            return self.notify(cx, e.to_string());
        }
        match back {
            None => {
                self.undo.push(change.clone());
                self.redo.clear();
            }
            Some(true) => self.redo.extend(self.undo.pop()),
            Some(false) => self.undo.extend(self.redo.pop()),
        }
        if back == Some(true) {
            self.notify(cx, "Undone. Ctrl+Y does it again.".into());
        } else if matches!(change, Change::Key { after: None, .. } | Change::Value { after: None, .. }) {
            self.notify(cx, "Deleted. Ctrl+Z brings it back.".into());
        }
        if let Change::KeyName { place, .. } = &change {
            // what was open below the old name isn't there any more
            let old = format!("{}\\", place.path);
            self.open.retain(|p| p != place && !(p.root == place.root && p.path.starts_with(&old)));
        }
        self.read(cx, change.place(), change.value().map(String::from));
    }

    /// What was typed into the panel is wanted.
    fn finish(&mut self, cx: Context) {
        let place = self.place.clone();
        let taken = |values: &[Value], name: &str| values.iter().any(|v| v.name.eq_ignore_ascii_case(name));
        let change = match &mut self.panel {
            None => return,
            Some(Panel::Value { before, kind, way, name, data, wrong, .. }) => {
                let typed: Vec<String> = data.iter().map(Field::text).collect();
                let bytes = match data::from_edit(*kind, *way, &typed) {
                    Ok(bytes) => bytes,
                    Err(e) => return *wrong = e,
                };
                let name = before.as_ref().map_or_else(|| name.text(), |b| b.name.clone());
                if before.is_none() && taken(&self.values, &name) {
                    return *wrong = "There is a value with this name already.".into();
                }
                let after = Value { name: name.clone(), kind: *kind, data: bytes };
                if before.as_ref() == Some(&after) {
                    self.panel = None;
                    return;
                }
                Change::Value { place, name, before: before.clone(), after: Some(after) }
            }
            Some(Panel::Name { value, name, wrong }) => {
                let to = name.text();
                match value {
                    Some(from) if *from == to => return self.panel = None,
                    Some(from) if taken(&self.values, &to) && !from.eq_ignore_ascii_case(&to) => {
                        return *wrong = "There is a value with this name already.".into();
                    }
                    Some(from) => Change::ValueName { place, from: from.clone(), to },
                    None if to == place.name() => return self.panel = None,
                    None if to.is_empty() || to.contains('\\') => {
                        return *wrong = "It needs a name without \\ in it.".into();
                    }
                    None => Change::KeyName { place, to },
                }
            }
            Some(Panel::NewKey { name, wrong }) => {
                let name = name.text();
                if name.is_empty() || name.contains('\\') {
                    return *wrong = "It needs a name without \\ in it.".into();
                }
                Change::Key { place: place.join(&name), before: None, after: Some(Tree::default()) }
            }
            Some(Panel::Delete { tree: None, .. }) => return,
            Some(Panel::Delete { place, tree }) => {
                Change::Key { place: place.clone(), before: tree.take(), after: None }
            }
            Some(Panel::DeleteValue(name)) => {
                let before = self.values.iter().find(|v| v.name == *name).cloned();
                Change::Value { place, name: name.clone(), before, after: None }
            }
            Some(Panel::Import(file)) => {
                let file = file.clone();
                self.busy = true;
                cx.poster.run(move || Message::Imported(hive::load(&file).map_err(|e| e.to_string())));
                self.panel = None;
                return;
            }
        };
        self.panel = None;
        self.change(cx, change, None);
    }

    fn command(&mut self, cx: Context, command: Command) {
        let value = self.marked.and_then(|m| self.values.get(m)).filter(|_| self.shown == self.place).cloned();
        let on_value = self.focus == Focus::Values && self.search.is_none();
        match command {
            Command::NewKey => self.panel = Some(Panel::NewKey { name: Field::default(), wrong: String::new() }),
            Command::NewValue(kind) => {
                let way = data::way_of(kind);
                let data = vec![Field::new(if way == Way::Number { "0" } else { "" })];
                let (name, wrong) = (Field::default(), String::new());
                self.panel = Some(Panel::Value { before: None, kind, way, name, data, at: 0, wrong });
            }
            Command::Edit => {
                if let Some(value) = value {
                    let (way, texts) = data::to_edit(&value);
                    let mut fields: Vec<Field> = texts.iter().map(|t| Field::new(t)).collect();
                    if way == Way::Lines {
                        fields.push(Field::default());
                    }
                    fields[0].select_all();
                    let (name, kind) = (Field::new(&value.name), value.kind);
                    let wrong = String::new();
                    self.panel =
                        Some(Panel::Value { before: Some(value), kind, way, name, data: fields, at: 1, wrong });
                }
            }
            Command::Rename => {
                let old = match (on_value, value) {
                    (true, Some(v)) if !v.name.is_empty() => Some(v.name),
                    (false, _) if !self.place.path.is_empty() && self.search.is_none() => None,
                    _ => return,
                };
                let mut name = Field::new(old.as_deref().unwrap_or(self.place.name()));
                name.select_all();
                self.panel = Some(Panel::Name { value: old, name, wrong: String::new() });
            }
            Command::Delete => {
                if on_value {
                    self.panel = value.map(|v| Panel::DeleteValue(v.name));
                } else if !self.place.path.is_empty() && self.search.is_none() {
                    let place = self.place.clone();
                    self.panel = Some(Panel::Delete { place: place.clone(), tree: None });
                    cx.poster.run(move || {
                        let tree = hive::read_tree(&place);
                        Message::Asked(place, tree)
                    });
                }
            }
            Command::CopyPlace => shell::copy_text(&self.place.to_string()),
            Command::CopyName => shell::copy_text(&value.map_or_else(String::new, |v| v.name)),
            Command::CopyData => {
                let text = value.map_or_else(String::new, |v| data::to_edit(&v).1.join("\r\n"));
                shell::copy_text(&text);
            }
            Command::Export => {
                let (place, poster) = (self.place.clone(), cx.poster.clone());
                cx.later(move |hwnd| {
                    let name = format!("{}.reg", place.name());
                    let Some(file) = dialog::save(hwnd, "Save this key", &name, &[("Registry file", "*.reg")]) else {
                        return;
                    };
                    std::thread::spawn(move || poster.post(Message::Told(export(&place, &file))));
                });
            }
            Command::Import => {
                let ask = Ask {
                    title: "Read a registry file",
                    button: "Read",
                    start: None,
                    create: false,
                    before: Vec::new(),
                    files: Some(Files { what: "registry files", kinds: &["reg"], previews: false }),
                };
                self.hot = None;
                self.folders.ask(cx, Message::Folders, ask, ());
            }
            Command::Again => self.again(cx),
            Command::AddFavourite => {
                self.favourites.push(self.place.clone());
                self.save_favourites();
            }
            Command::RemoveFavourite => {
                let place = self.place.clone();
                self.favourites.retain(|f| *f != place);
                self.save_favourites();
            }
            Command::Favourite(at) => {
                if let Some(place) = self.favourites.get(at).cloned() {
                    self.end_search(cx);
                    self.go(cx, place);
                }
            }
            Command::FieldKey(code) => {
                if let Some(field) = self.field() {
                    field.edit(code);
                }
            }
        }
        cx.redraw();
    }

    fn save_favourites(&self) {
        let all: Vec<String> = self.favourites.iter().map(Place::to_string).collect();
        registry::write_text(KEY, FAVOURITES, &all.join("\n"));
    }

    fn notify(&mut self, cx: Context, words: String) {
        self.notice = Some((words, false));
        cx.timer(NOTICE, 6000);
        cx.redraw();
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Folders(message) => {
                if let Step::Chosen(file, ()) = self.folders.receive(message, cx, Message::Folders) {
                    self.receive(cx, Message::ImportFrom(file));
                }
            }
            Message::Read { number, keys, open } => {
                if number != self.number && open.is_some() {
                    return;
                }
                self.children.extend(keys);
                if let Some(Opened { place, values, mark }) = open {
                    self.open.extend(above(&place));
                    if place != self.place {
                        self.panel = None; // the key it was about is gone
                    }
                    let moved = place != self.shown;
                    (self.shown, self.place) = (place.clone(), place);
                    (self.values, self.error) = match values {
                        Ok(values) => (values, None),
                        Err(e) => (Vec::new(), Some(e)),
                    };
                    self.marked = mark.and_then(|m| self.values.iter().position(|v| v.name.eq_ignore_ascii_case(&m)));
                    if self.marked.is_none() && self.focus == Focus::Values && !self.values.is_empty() {
                        self.marked = Some(0);
                    }
                    if moved {
                        self.scroll = 0;
                    }
                    if self.focus != Focus::Address {
                        self.address = Field::new(&self.place.to_string());
                    }
                    cx.title(&format!("{} – Fast Registry", self.place.name()));
                    self.lay_out();
                    self.show_node();
                    self.show_value();
                } else {
                    self.lay_out();
                }
            }
            Message::Changed { change, result, back } => self.changed(cx, change, result, back),
            Message::Asked(place, tree) => {
                if let Some(Panel::Delete { place: asked, tree: slot }) = &mut self.panel
                    && *asked == place
                {
                    match tree {
                        Ok(tree) => *slot = Some(tree),
                        Err(e) => {
                            self.panel = None;
                            self.notify(cx, e.to_string());
                        }
                    }
                }
            }
            Message::Searched(number, found) => {
                if let Some(search) = self.search.as_mut().filter(|s| s.number == number) {
                    search.found.extend(found);
                    search.found.truncate(find::MOST);
                }
            }
            Message::SearchDone(number) => {
                if let Some(search) = self.search.as_mut().filter(|s| s.number == number) {
                    search.done = true;
                    cx.stop_timer(SEARCHING);
                }
            }
            Message::Chose(command) => self.command(cx, command),
            Message::Told(words) => self.notify(cx, words),
            Message::Imported(result) => {
                self.busy = false;
                self.notify(cx, result.map_or_else(|e| e, |_| "It is in the registry now.".into()));
                self.again(cx);
            }
            Message::ImportFrom(file) => self.panel = Some(Panel::Import(file)),
            Message::Update(update::State::Available(version)) => {
                self.notify(cx, format!("Version {version} is available"));
                self.notice.as_mut().unwrap().1 = true;
            }
            Message::Update(_) => {}
        }
        cx.redraw();
    }

    // ---- mouse and keys ----

    /// The text that is written into now.
    fn field(&mut self) -> Option<&mut Field> {
        match &mut self.panel {
            Some(Panel::Value { name, data, at, .. }) => {
                if *at == 0 {
                    Some(name)
                } else {
                    data.get_mut(*at - 1)
                }
            }
            Some(Panel::Name { name, .. } | Panel::NewKey { name, .. }) => Some(name),
            Some(_) => None,
            None if self.section.is_some() => None,
            None => match self.focus {
                Focus::Address => Some(&mut self.address),
                Focus::Search => Some(&mut self.words),
                _ => None,
            },
        }
    }

    fn show_menu(&self, cx: Context, items: Vec<Item<Command>>) {
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(command) = window::menu(hwnd, items) {
                poster.post(Message::Chose(command));
            }
        });
    }

    fn new_items() -> Vec<Item<Command>> {
        let mut items = vec![Item::new("New key\tCtrl+N", Command::NewKey).symbol("\u{E8F4}")];
        items.extend(data::KINDS.iter().map(|(kind, name, words)| {
            Item::new(format!("New value: {}\t{name}", words.to_lowercase()), Command::NewValue(*kind))
                .symbol("\u{E710}")
        }));
        items
    }

    fn key_menu(&self, cx: Context) {
        let inside = !self.place.path.is_empty();
        let mut items = Self::new_items();
        items.extend([
            Item::line(),
            Item::new("Rename\tF2", Command::Rename).symbol("\u{E8AC}").when(inside),
            Item::new("Delete\tDel", Command::Delete).symbol("\u{E74D}").when(inside),
            Item::line(),
            Item::new("Copy the path", Command::CopyPlace).symbol("\u{E8C8}"),
            Item::new("Save as a file…", Command::Export).symbol("\u{E74E}").when(inside),
            Item::new("Read a file…", Command::Import).symbol("\u{E8E5}"),
            Item::new("Read again\tF5", Command::Again).symbol("\u{E72C}"),
        ]);
        self.show_menu(cx, items);
    }

    fn value_menu(&self, cx: Context) {
        let Some(value) = self.marked.and_then(|m| self.values.get(m)) else { return self.key_menu(cx) };
        let mut items = vec![
            Item::new("Change\tEnter", Command::Edit).symbol("\u{E70F}"),
            Item::new("Rename\tF2", Command::Rename).symbol("\u{E8AC}").when(!value.name.is_empty()),
            Item::new("Delete\tDel", Command::Delete).symbol("\u{E74D}"),
            Item::line(),
            Item::new("Copy what it says\tCtrl+C", Command::CopyData).symbol("\u{E8C8}"),
            Item::new("Copy its name", Command::CopyName).symbol("\u{E8C8}"),
            Item::line(),
        ];
        items.extend(Self::new_items());
        self.show_menu(cx, items);
    }

    fn star_menu(&self, cx: Context) {
        let mut items: Vec<Item<Command>> = self
            .favourites
            .iter()
            .enumerate()
            .map(|(i, f)| Item::new(f.to_string().replace('&', "&&"), Command::Favourite(i)).symbol("\u{E735}"))
            .collect();
        if !items.is_empty() {
            items.push(Item::line());
        }
        items.push(if self.favourites.contains(&self.place) {
            Item::new("Remove this key from the favourites", Command::RemoveFavourite).symbol("\u{E8D9}")
        } else {
            Item::new("Add this key to the favourites", Command::AddFavourite).symbol("\u{E734}")
        });
        self.show_menu(cx, items);
    }

    fn press(&mut self, cx: Context, hit: Hit, double: bool) {
        match hit {
            Hit::Back => self.history(cx, true),
            Hit::Forward => self.history(cx, false),
            Hit::Up => {
                if let Some(above) = self.place.parent() {
                    self.go(cx, above);
                }
            }
            Hit::Star => self.star_menu(cx),
            Hit::Administrator => {
                let arguments = format!("\"{}\"", self.place);
                cx.later(move |hwnd| {
                    if shell::restart_elevated(hwnd, &arguments) {
                        window::leave(); // the other window has taken over
                    }
                });
            }
            Hit::Settings => self.section = Some(Section::General),
            Hit::Address => self.focus = Focus::Address,
            Hit::Search => self.focus = Focus::Search,
            Hit::Here => {
                self.here = !self.here;
                if self.search.is_some() {
                    self.start_search(cx);
                }
            }
            Hit::EndSearch => {
                self.end_search(cx);
                self.words = Field::default();
                self.focus = Focus::Tree;
            }
            Hit::Node(at) => {
                self.focus = Focus::Tree;
                self.end_search(cx);
                if let Some(place) = self.nodes.get(at).map(|n| n.place.clone()) {
                    self.go(cx, place);
                }
                if double {
                    self.toggle(cx, at);
                }
            }
            Hit::Arrow(at) => self.toggle(cx, at),
            Hit::Value(at) => {
                (self.focus, self.marked) = (Focus::Values, Some(at));
                if double {
                    self.command(cx, Command::Edit);
                }
            }
            Hit::Found(at) => {
                self.focus = Focus::Values;
                if let Some(search) = &mut self.search {
                    search.marked = at;
                }
                if double {
                    self.open_found(cx, at);
                }
            }
            Hit::Name | Hit::Data(_) => {
                if let Some(Panel::Value { at, .. }) = &mut self.panel {
                    *at = if let Hit::Data(row) = hit { row + 1 } else { 0 };
                }
            }
            Hit::Kind(new) => {
                if let Some(Panel::Value { kind, way, data, at, wrong, .. }) = &mut self.panel {
                    *kind = new;
                    if data::way_of(new) != *way {
                        *way = data::way_of(new);
                        *data = vec![Field::new(if *way == Way::Number { "0" } else { "" })];
                        *at = (*at).min(1);
                    }
                    wrong.clear();
                }
            }
            Hit::Ok => self.finish(cx),
            Hit::Cancel => self.panel = None,
            Hit::Section(section) => self.section = Some(section),
            Hit::Close => self.section = None,
            Hit::Theme(choice) => cx.later(move |_| choice.save()),
            Hit::Copies => {
                if let Some(folder) = change::copies() {
                    let _ = std::fs::create_dir_all(&folder);
                    shell::open_plainly(&folder.to_string_lossy());
                }
            }
            Hit::Author => shell::open(update::AUTHOR),
            Hit::Project => shell::open(update::PROJECT),
            Hit::Launcher => apps::open_launcher(),
        }
        cx.redraw();
    }

    fn panel_key(&mut self, cx: Context, key: Key) {
        match key.code {
            VK_ESCAPE => self.panel = None,
            VK_RETURN if key.ctrl => self.finish(cx),
            VK_RETURN => {
                // Enter begins another line, and is done in the empty one at the end
                if let Some(Panel::Value { way: Way::Lines, data, at, .. }) = &mut self.panel
                    && *at > 0
                    && !data[*at - 1].is_empty()
                {
                    data.insert(*at, Field::default());
                    *at += 1;
                } else {
                    self.finish(cx);
                }
            }
            VK_TAB | VK_UP | VK_DOWN => {
                if let Some(Panel::Value { before, data, at, .. }) = &mut self.panel {
                    // the name of a value that is there is changed with F2
                    let first = before.is_some() as usize;
                    let back = key.code == VK_UP || (key.code == VK_TAB && key.shift);
                    let count = data.len() + 1;
                    *at = if back { (*at + count - 1) % count } else { (*at + 1) % count };
                    if *at < first {
                        *at = if back { count - 1 } else { first };
                    }
                }
            }
            _ => {
                let edited = self.field().map(|f| f.key(&key));
                if edited == Some(Edited::Text) {
                    self.typed();
                }
            }
        }
        cx.redraw();
    }

    /// Something was typed: what was wrong before may be right now.
    fn typed(&mut self) {
        if let Some(Panel::Value { wrong, .. } | Panel::Name { wrong, .. } | Panel::NewKey { wrong, .. }) =
            &mut self.panel
        {
            wrong.clear();
        }
    }

    fn key(&mut self, cx: Context, key: Key) {
        if self.panel.is_some() {
            return self.panel_key(cx, key);
        }
        if self.section.is_some() {
            match key.code {
                VK_ESCAPE => self.section = None,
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
        let writing = matches!(self.focus, Focus::Address | Focus::Search);
        match key.code {
            VK_F if key.ctrl => {
                self.focus = Focus::Search;
                self.words.select_all();
            }
            VK_L if key.ctrl => self.write_address(),
            VK_D if key.alt => self.write_address(),
            VK_F5 => self.again(cx),
            VK_LEFT if key.alt => self.history(cx, true),
            VK_RIGHT if key.alt => self.history(cx, false),
            VK_UP if key.alt => self.press(cx, Hit::Up, false),
            VK_OEM_COMMA if key.ctrl => self.section = Some(Section::General),
            VK_TAB => {
                self.focus = match (self.focus, key.shift) {
                    (Focus::Tree, false) | (Focus::Address, true) => Focus::Values,
                    (Focus::Values, false) | (Focus::Search, true) => Focus::Address,
                    (Focus::Address, false) | (Focus::Tree, true) => Focus::Search,
                    _ => Focus::Tree,
                };
                if self.focus == Focus::Values && self.marked.is_none() && !self.values.is_empty() {
                    self.marked = Some(0);
                }
            }
            VK_ESCAPE if self.search.is_some() => self.press(cx, Hit::EndSearch, false),
            VK_ESCAPE if writing => {
                self.address = Field::new(&self.place.to_string());
                self.focus = Focus::Tree;
            }
            VK_RETURN if self.focus == Focus::Search => self.start_search(cx),
            VK_RETURN if self.focus == Focus::Address => {
                self.focus = Focus::Tree;
                match Place::parse(&self.address.text()) {
                    Some(place) => {
                        self.end_search(cx);
                        self.go(cx, place);
                    }
                    None => self.notify(cx, "Begin with HKCU, HKLM, HKCR, HKU or HKCC.".into()),
                }
            }
            _ if writing => {
                if let Some(field) = self.field() {
                    field.key(&key);
                }
            }
            VK_Z if key.ctrl && !key.shift => self.undo(cx, true),
            VK_Y | VK_Z if key.ctrl => self.undo(cx, false),
            VK_N if key.ctrl => self.command(cx, Command::NewKey),
            VK_C if key.ctrl && self.focus == Focus::Tree => self.command(cx, Command::CopyPlace),
            VK_C if key.ctrl && self.search.is_none() => self.command(cx, Command::CopyData),
            VK_F2 => self.command(cx, Command::Rename),
            VK_DELETE => self.command(cx, Command::Delete),
            VK_APPS if self.focus == Focus::Tree => self.key_menu(cx),
            VK_APPS if self.search.is_none() => self.value_menu(cx),
            _ if self.focus == Focus::Tree => self.tree_key(cx, key),
            _ => self.list_key(cx, key),
        }
        cx.redraw();
    }

    fn write_address(&mut self) {
        self.focus = Focus::Address;
        self.address.select_all();
    }

    fn tree_key(&mut self, cx: Context, key: Key) {
        let Some(at) = self.node() else { return };
        let last = self.nodes.len() - 1;
        let node = &self.nodes[at];
        let open = self.open.contains(&node.place);
        let to = match key.code {
            VK_UP => at.saturating_sub(1),
            VK_DOWN => (at + 1).min(last),
            VK_PRIOR => at.saturating_sub(self.tree_fit),
            VK_NEXT => (at + self.tree_fit).min(last),
            VK_HOME => 0,
            VK_END => last,
            VK_RIGHT if !open => return self.toggle(cx, at),
            VK_RIGHT => (at + 1).min(last),
            VK_LEFT if open => return self.toggle(cx, at),
            VK_LEFT | VK_BACK => return self.press(cx, Hit::Up, false),
            VK_RETURN => return self.toggle(cx, at),
            _ => return,
        };
        let place = self.nodes[to].place.clone();
        if place != self.place {
            self.read(cx, place, None);
            self.show_node();
        }
    }

    /// The next place in a list for a key.
    fn step(key: &Key, at: usize, count: usize, fit: usize) -> Option<usize> {
        let last = count.checked_sub(1)?;
        Some(match key.code {
            VK_UP => at.saturating_sub(1),
            VK_DOWN => (at + 1).min(last),
            VK_PRIOR => at.saturating_sub(fit),
            VK_NEXT => (at + fit).min(last),
            VK_HOME => 0,
            VK_END => last,
            _ => return None,
        })
    }

    fn list_key(&mut self, cx: Context, key: Key) {
        let fit = self.fit;
        if let Some(search) = &mut self.search {
            if key.code == VK_RETURN {
                let at = search.marked;
                return self.open_found(cx, at);
            }
            if let Some(to) = Self::step(&key, search.marked, search.found.len(), fit) {
                search.marked = to;
                search.scroll = search.scroll.clamp((to + 1).saturating_sub(fit), to);
            }
            return;
        }
        if key.code == VK_RETURN {
            return self.command(cx, Command::Edit);
        }
        if let Some(to) = Self::step(&key, self.marked.unwrap_or(0), self.values.len(), fit) {
            self.marked = Some(to);
            self.show_value();
        }
    }

    /// The mouse is held on a line at the edge of a list, or on a text.
    fn dragged(&mut self, cx: Context, x: f32, y: f32) -> bool {
        if let Some(part) = self.tree_line.drag(y) {
            self.tree_scroll = (part * self.nodes.len().saturating_sub(self.tree_fit) as f32).round() as usize;
        } else if let Some(part) = self.line.drag(y) {
            let of = |count: usize| (part * count.saturating_sub(self.fit) as f32).round() as usize;
            match &mut self.search {
                Some(search) => search.scroll = of(search.found.len()),
                None => self.scroll = of(self.values.len()),
            }
        } else if !self.field().is_some_and(|f| f.drag(x)) {
            return false;
        }
        cx.redraw();
        true
    }

    fn down(&mut self, cx: Context, x: f32, y: f32, double: bool) {
        if self.notice.as_ref().is_some_and(|n| n.1) && inside(&self.notice_area, x, y) {
            self.notice = None;
            return apps::open_launcher();
        }
        if self.panel.is_none()
            && self.section.is_none()
            && (self.tree_line.grab(x, y).is_some() || self.line.grab(x, y).is_some())
        {
            cx.capture();
            self.dragged(cx, x, y);
            return;
        }
        let Some(hit) = page::hit(&self.spots, x, y) else { return };
        let text = matches!(hit, Hit::Address | Hit::Search | Hit::Name | Hit::Data(_));
        let fresh = hit == Hit::Address && self.focus != Focus::Address;
        self.press(cx, hit, double);
        if fresh {
            self.address.select_all(); // as in a browser: the first click takes all of it
        } else if text {
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            if let Some(field) = self.field() {
                field.press(x, double, shift);
                cx.capture();
            }
        }
    }

    fn right_click(&mut self, cx: Context, x: f32, y: f32) {
        let hit = page::hit(&self.spots, x, y);
        match hit {
            Some(Hit::Address | Hit::Search | Hit::Name | Hit::Data(_)) => {
                self.press(cx, hit.unwrap(), false);
                let items = self.field().map(|f| f.menu(Command::FieldKey)).unwrap_or_default();
                self.show_menu(cx, items);
            }
            _ if self.panel.is_some() || self.section.is_some() => {}
            Some(Hit::Node(at) | Hit::Arrow(at)) => {
                if let Some(place) = self.nodes.get(at).map(|n| n.place.clone()) {
                    self.focus = Focus::Tree;
                    if place != self.place {
                        self.go(cx, place);
                    }
                    self.key_menu(cx);
                }
            }
            Some(Hit::Value(at)) => {
                (self.focus, self.marked) = (Focus::Values, Some(at));
                self.value_menu(cx);
            }
            None if self.search.is_none() && x > self.tree_area.right => {
                self.focus = Focus::Tree;
                self.key_menu(cx);
            }
            _ => {}
        }
        cx.redraw();
    }
}

fn export(place: &Place, file: &std::path::Path) -> String {
    let tree = match hive::read_tree(place) {
        Ok(tree) => tree,
        Err(e) => return e.to_string(),
    };
    let mut words = hive::HEAD.to_string();
    hive::write_out(place, &tree, &mut words);
    // Windows has asked already if another file should be replaced
    let _ = std::fs::remove_file(file);
    match hive::save(file, &words) {
        Ok(()) => format!("Saved as {}", file.display()),
        Err(e) => format!("It could not be saved: {e}"),
    }
}

impl App for Explorer {
    type Message = Message;

    fn draw(&mut self, c: &Canvas) -> Result<()> {
        self.notice_area = c.notice_box();
        self.paint(c)?;
        if let Some((words, _)) = &self.notice {
            c.notice(words)?;
        }
        self.folders.draw(c)
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        let event = match self.folders.event(event, cx, Message::Folders) {
            Step::App(event) => event,
            Step::Taken => return,
            Step::Chosen(file, ()) => return self.receive(cx, Message::ImportFrom(file)),
        };
        match event {
            Event::Message(message) => self.receive(cx, message),
            Event::Key(key) => self.key(cx, key),
            Event::Char(ch) => {
                if self.field().is_some_and(|f| f.typed(ch)) {
                    self.typed();
                    cx.redraw();
                }
            }
            Event::Move(x, y) => {
                self.mouse = (x, y);
                if self.dragged(cx, x, y) {
                    return;
                }
                let lines = self.tree_line.point(x, y) | self.line.point(x, y);
                let hot = page::hit(&self.spots, x, y);
                if hot != self.hot || lines {
                    self.hot = hot;
                    cx.redraw();
                }
            }
            Event::Leave => {
                self.tree_line.point(-1.0, -1.0);
                self.line.point(-1.0, -1.0);
                self.hot = None;
                cx.redraw();
            }
            Event::Down { button, x, y, double } => match button {
                Button::Left => self.down(cx, x, y, double),
                // nothing moves behind a panel: what it does would happen to another key
                _ if self.panel.is_some() => {}
                Button::Back if self.section.is_some() => self.press(cx, Hit::Close, false),
                _ if self.section.is_some() => {}
                Button::Back => self.history(cx, true),
                Button::Forward => self.history(cx, false),
                _ => {}
            },
            Event::Up { button: Button::Left, .. } => {
                let text = self.field().is_some_and(Field::let_go);
                if self.tree_line.let_go() | self.line.let_go() | text {
                    cx.release();
                    cx.redraw();
                }
            }
            Event::Lost => {
                self.tree_line.let_go();
                self.line.let_go();
                if let Some(field) = self.field() {
                    field.let_go();
                }
            }
            Event::Up { button: Button::Right, x, y } => self.right_click(cx, x, y),
            Event::Wheel { by, .. } if self.section.is_none() && self.panel.is_none() => {
                if inside(&self.tree_area, self.mouse.0, self.mouse.1) {
                    self.tree_scroll = self.wheel.scroll(by, self.tree_scroll, self.nodes.len(), self.tree_fit);
                } else if let Some(search) = &mut self.search {
                    search.scroll = self.wheel.scroll(by, search.scroll, search.found.len(), self.fit);
                } else {
                    self.scroll = self.wheel.scroll(by, self.scroll, self.values.len(), self.fit);
                }
                cx.redraw();
            }
            // another program may have changed what is shown
            Event::Active(true) if self.panel.is_none() && !self.busy && !self.nodes.is_empty() => self.again(cx),
            Event::Active(false) => registry::write_text(KEY, LAST, &self.place.to_string()),
            Event::Timer(NOTICE) => {
                cx.stop_timer(NOTICE);
                self.notice = None;
                cx.redraw();
            }
            Event::Timer(SEARCHING) | Event::Settings => cx.redraw(),
            _ => {}
        }
    }

    fn draggable(&self, x: f32, y: f32) -> bool {
        page::hit(&self.spots, x, y).is_none()
    }
}

/// "3 keys and 12 values" in a tree.
fn counted(tree: &Tree) -> String {
    fn count(tree: &Tree) -> (u64, u64) {
        tree.keys.iter().map(|k| count(&k.1)).fold((0, tree.values.len() as u64), |a, b| (a.0 + 1 + b.0, a.1 + b.1))
    }
    let (keys, values) = count(tree);
    format!("{} and {}", text::plural(keys, "key"), text::plural(values, "value"))
}

fn main() {
    let start = std::env::args().nth(1).and_then(|a| Place::parse(&a));
    let options = Options { name: "Fast Registry", key: KEY, size: (1180, 760), smallest: (820, 500), video: false };
    window::run(options, |cx, canvas| Explorer::new(cx, canvas, start))
}
