//! Fast Settings: every setting of Windows and everything about the PC, found as you type. `own.rs` has the settings that
//! are changed right here and are the same on any PC, `live` those that depend on what this one has, `catalog.rs` knows where all others are, and opens them. `gather.rs`, `devices.rs` and
//! `smbios.rs` find out about the PC, which only looks, and `facts.rs` is what they found. `find.rs` is the search in all
//! of it. `instead.rs` takes the place of Windows' settings app, if the user wants that. This file and `view.rs` are the window.
#![windows_subsystem = "windows"]

mod catalog;
mod devices;
mod facts;
mod find;
mod gather;
mod instead;
mod live;
mod look;
mod own;
mod smbios;
mod view;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use fast_common::canvas::{Canvas, Image, Rect, inside};
use fast_common::folders::{self, Ask, Files, Folders, Step};
use fast_common::page::{self, Spot};
use fast_common::scroll::Line;
use fast_common::text::{Edited, Field};
use fast_common::theme::Choice;
use fast_common::window::{self, App, Button, Cx, Event, Item, Key, Options};
use fast_common::{apps, dialog, settings, shell, update};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, ShowWindow};
use windows::core::Result;

use catalog::{Entry, Opens};
use facts::{Fact, Section};
use find::{Care, Question};
use live::{Live, Part};
use own::Kind;

const KEY: &str = "Software\\Akulav\\Fast Settings";
const NOTICE: usize = 1;
const KEEP: usize = 2;
/// Windows said that something changed, and once more some time after a change.
const SOON: usize = 3;
const LATER: usize = 4;
/// So long it is said if Windows takes something back.
const WATCH: Duration = Duration::from_secs(20);
/// So many seconds a new picture on a screen has to be confirmed. Otherwise the old one comes back.
const TRY: u32 = 15;
/// More choices than that are searched, not picked from a menu.
const MANY: usize = 24;

/// What is shown in the middle.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Page {
    /// What is changed right here: one of `look::TOPICS_HERE`.
    Own(usize),
    /// The pages of Windows' settings app.
    Windows,
    /// One of them, by its number in `System::pages`.
    Group(usize),
    Panel,
    Tools,
    /// About the PC: what is asked for most.
    Top,
    Section(Section),
    Settings,
    About,
}

impl Page {
    /// The pages about the PC have a side bar of their own.
    fn about_pc(self) -> bool {
        matches!(self, Page::Top | Page::Section(_))
    }

    /// Where the arrow leads, if there is one.
    fn back(self) -> Option<Page> {
        match self {
            Page::Group(_) => Some(Page::Windows),
            Page::Top | Page::Section(_) => Some(Page::Own(0)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Words,
    Clear,
    Page(Page),
    Row(usize),
    /// Copies the value of a line.
    Copy(usize),
    More,
    /// In what lies over the page: the field, one of the choices, and the buttons.
    Typing,
    Choose(usize),
    Save,
    No,
    Keep,
    /// Win+I opens this app.
    Instead,
    Theme(Choice),
    Author,
    Project,
    Launcher,
}

#[derive(Clone, Debug)]
enum Command {
    Value(usize),
    Whole(usize),
    Group(usize),
    /// Everything, with what is private or without.
    All(bool),
    Save(bool),
    Again,
    /// Sets one of `own::ALL` to a value.
    Set(usize, u32),
    /// The same for one of `live`, by its id.
    SetLive(String, String),
    Edit(VIRTUAL_KEY),
}

enum Message {
    Facts(Vec<Fact>),
    Entries(Vec<Entry>, Source),
    /// One of `own::ALL` was changed: its number, and if it is as wanted.
    /// What it was before comes last.
    Changed(usize, bool, Option<u32>),
    /// What there is in a part, and the how manieth question that was.
    Live(Part, u32, Vec<Live>),
    /// What it is called, its id, and what takes it back, or why it is as before. Nothing: it was like that already.
    LiveDone(String, String, std::result::Result<Option<(String, String)>, String>),
    Folders(folders::Message),
    Chose(Command),
    Told(String),
    SaveTo(PathBuf, bool),
    Update(update::State),
}

/// Where settings come from. Each is looked for by itself, and is there as soon as it is found.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    Own,
    Live,
    Tools,
    Panel,
    Windows,
}

/// A line of the list.
#[derive(Clone, Debug, PartialEq)]
enum Row {
    Head(String),
    Fact(usize),
    /// The source, and its number there.
    Entry(Source, usize),
    /// A page of Windows' settings app.
    Page(usize),
}

type Context<'a> = &'a Cx<Message>;

/// What lies over the page, and has to be answered first.
enum Over {
    /// Something is written, or chosen from a long list.
    Ask {
        live: Box<Live>,
        field: Field,
        /// How many of the choices are above what can be seen, and which one is marked.
        scroll: usize,
        marked: usize,
        why: String,
    },
    /// Can the new picture be seen? So many seconds are left to say so.
    Keep {
        left: u32,
        /// Was it written down for Ctrl+Z?
        written: bool,
    },
}

/// To what Ctrl+Z takes something back.
enum Before {
    Own(usize, u32),
    Live(String, String),
}

/// What is being changed now. One after the other: two at once could take back each other's work.
#[derive(Clone, PartialEq)]
enum Change {
    Own(usize, u32),
    Live(String, String),
}

impl Change {
    fn same(&self, other: &Change) -> bool {
        match (self, other) {
            (Change::Own(a, _), Change::Own(b, _)) => a == b,
            (Change::Live(a, _), Change::Live(b, _)) => a == b,
            _ => false,
        }
    }
}

/// A page of Windows' settings app.
struct Group {
    name: String,
    /// How many settings are on it.
    count: usize,
    badge: look::Badge,
    topic: usize,
}

struct System {
    facts: Vec<Fact>,
    /// For each source; None while it is looked for.
    entries: [Option<Vec<Entry>>; 5],
    live: [Vec<Live>; Part::ALL.len()],
    /// How often each part was asked. Only the last answer counts: an older one can come later.
    asked: [u32; Part::ALL.len()],
    /// What waits to be changed, the first one is at work, and if it only takes something back.
    changes: VecDeque<(Change, bool)>,
    /// What was changed last: its name, its id, its value, and when. Should Windows take it back, it is said.
    last: Option<(String, String, String, Instant)>,
    over: Option<Over>,
    /// For a picture: what it is for.
    folders: Folders<String>,
    pages: Vec<Group>,
    words: Field,
    page: Page,
    rows: Vec<Row>,
    marked: Option<usize>,
    /// How far the page is scrolled, and where it is on its way there. In units of 96 dpi, like all of these.
    scroll: f32,
    shown: f32,
    /// The heading that was asked for. What is on a page comes bit by bit, so it is looked for until the user moves.
    heading: &'static str,
    /// It is another page: nothing glides there.
    jump: bool,
    /// Where each of `rows` is, how long the page is, and how much of it can be seen.
    places: Vec<(f32, f32)>,
    long: f32,
    view: f32,
    line: Line,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    icon: Option<Image>,
    /// Words, and if a click opens the launcher.
    notice: Option<(String, bool)>,
    notice_area: Rect,
    /// What was changed since this window is open, and what each was before.
    before: Vec<Before>,
}

impl System {
    fn new(cx: Context, canvas: &Canvas, words: String) -> Self {
        cx.poster.run(|| Message::Facts(gather::all()));
        cx.poster.run(|| Message::Entries(catalog::panel(), Source::Panel));
        cx.poster.run(|| Message::Entries(catalog::windows(), Source::Windows));
        cx.poster.run(|| Message::Update(update::soon()));
        let mut new = System {
            live: Default::default(),
            asked: Default::default(),
            changes: VecDeque::new(),
            last: None,
            over: None,
            folders: Folders::default(),
            facts: Vec::new(),
            // some are known at once
            entries: [Some(catalog::own()), None, Some(catalog::tools()), None, None],
            pages: Vec::new(),
            words: Field::default(),
            page: Page::Own(0),
            rows: Vec::new(),
            marked: None,
            scroll: 0.0,
            shown: 0.0,
            heading: "",
            jump: true,
            places: Vec::new(),
            long: 0.0,
            view: 600.0,
            line: Line::default(),
            spots: Vec::new(),
            hot: None,
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-settings.ico")),
            notice: None,
            notice_area: Rect::default(),
            before: Vec::new(),
        };
        Part::ALL.into_iter().for_each(|part| new.look(cx, part));
        new.fill();
        new.ask(&words);
        new
    }

    /// What the app was started with: an address of Windows' settings, or words to search for.
    fn ask(&mut self, words: &str) {
        let Some((topic, heading)) = instead::page(words) else {
            if !words.is_empty() {
                self.words = Field::new(words);
                self.fill();
            }
            return;
        };
        // for Win+I alone, everything stays where the user left it
        if !heading.is_empty() || topic != 0 {
            self.page = Page::Own(topic);
            self.words = Field::default();
            self.fill();
            self.heading = heading;
            self.show_heading();
        }
    }

    fn show_heading(&mut self) {
        if self.heading.is_empty() {
            return;
        }
        let head = self.rows.iter().position(|r| matches!(r, Row::Head(name) if name == self.heading));
        self.place_rows();
        self.scroll = head.and_then(|h| self.places.get(h)).map_or(0.0, |p| (p.0 - 8.0).max(0.0));
    }

    fn list(&self, source: Source) -> &[Entry] {
        self.entries[source as usize].as_deref().unwrap_or_default()
    }

    fn searching(&self) -> bool {
        !self.words.text().trim().is_empty()
    }

    /// Puts together what the list shows.
    fn fill(&mut self) {
        (self.marked, self.scroll, self.jump) = (None, 0.0, true);
        self.rows.clear();
        if self.searching() {
            self.rows = self.search();
            if !self.rows.is_empty() {
                self.rows.insert(0, Row::Head(view::found(self.rows.len())));
                self.marked = Some(1);
            }
            return;
        }
        match self.page {
            Page::Top => {
                self.rows.extend((0..self.facts.len()).filter(|i| self.facts[*i].top.is_some()).map(Row::Fact));
            }
            Page::Section(section) => {
                let mut last = None;
                for (i, fact) in self.facts.iter().enumerate().filter(|f| f.1.section == section) {
                    if last != Some(&fact.group) {
                        self.rows.push(Row::Head(fact.group.clone()));
                        last = Some(&fact.group);
                    }
                    self.rows.push(Row::Fact(i));
                }
            }
            Page::Own(topic) => {
                let Some(topic) = look::TOPICS_HERE.get(topic) else { return };
                // each heading once, where it came first
                let mut cards: Vec<(&str, Vec<Row>)> = Vec::new();
                for group in topic.groups {
                    let own = self.list(Source::Own).iter().enumerate().filter(|e| e.1.place == *group);
                    let live = self.list(Source::Live).iter().enumerate();
                    let live = live.filter(|e| e.1.live().is_some_and(|l| l.group == *group));
                    // what this PC has comes first: the speakers before what happens to them during a call
                    let all = live.map(|e| (Source::Live, e)).chain(own.map(|e| (Source::Own, e)));
                    for (source, (at, entry)) in all {
                        let row = Row::Entry(source, at);
                        match cards.iter_mut().find(|c| c.0 == entry.place) {
                            Some(card) => card.1.push(row),
                            None => cards.push((&entry.place, vec![row])),
                        }
                    }
                }
                // the page is called like that already
                let heads = cards.len() > 1;
                let card = |(name, rows): (&str, Vec<Row>)| {
                    heads.then(|| Row::Head(name.to_string())).into_iter().chain(rows).collect::<Vec<_>>()
                };
                self.rows = cards.into_iter().flat_map(card).collect();
            }
            Page::Panel => {
                // by what it is about, like the pages of Windows' settings: whole windows first
                let all = self.list(Source::Panel).iter().enumerate();
                let mut all: Vec<(usize, usize, bool)> =
                    all.map(|(at, e)| (look::panel(e).1, at, !e.whole())).collect();
                all.sort_by_key(|(topic, at, part)| (*topic, *part, *at));
                let mut last = None;
                for (topic, at, _) in all {
                    if last.replace(topic) != Some(topic) {
                        let name = look::TOPICS.get(topic).unwrap_or(&look::SYSTEM);
                        self.rows.push(Row::Head(name.to_string()));
                    }
                    self.rows.push(Row::Entry(Source::Panel, at));
                }
            }
            Page::Tools => self.fill_by_place(Source::Tools),
            Page::Windows => {
                for topic in 0..=look::REST {
                    let pages = self.pages.iter().enumerate().filter(|p| p.1.topic == topic).map(|p| Row::Page(p.0));
                    let pages: Vec<Row> = pages.collect();
                    if !pages.is_empty() {
                        let name = look::TOPICS.get(topic).unwrap_or(&look::SYSTEM);
                        self.rows.push(Row::Head(name.to_string()));
                        self.rows.extend(pages);
                    }
                }
            }
            Page::Group(page) => {
                let Some(name) = self.pages.get(page).map(|p| &p.name) else { return };
                let all = self.list(Source::Windows).iter().enumerate().filter(|e| e.1.place == *name);
                self.rows = all.map(|e| Row::Entry(Source::Windows, e.0)).collect();
            }
            Page::Settings | Page::About => {}
        }
    }

    fn fill_by_place(&mut self, source: Source) {
        let (mut rows, mut last) = (Vec::new(), None);
        for (at, entry) in self.list(source).iter().enumerate() {
            if last != Some(&entry.place) {
                rows.push(Row::Head(entry.place.clone()));
                last = Some(&entry.place);
            }
            rows.push(Row::Entry(source, at));
        }
        self.rows = rows;
    }

    /// Everything that fits what was typed, the best first. Words with a letter wrong, or only some of the words, count
    /// when there is nothing else.
    fn search(&self) -> Vec<Row> {
        for care in [Care::Exact, Care::Typos, Care::Some] {
            let Some(question) = Question::new(&self.words.text(), care) else { break };
            let mut found: Vec<(u32, usize, Row)> = Vec::new();
            for source in [Source::Own, Source::Live, Source::Tools, Source::Panel, Source::Windows] {
                let list = self.list(source).iter().enumerate();
                found.extend(
                    list.filter_map(|(at, e)| Some((e.score(&question)?, e.name.len(), Row::Entry(source, at)))),
                );
            }
            found.extend(facts::scored(&self.facts, &question).map(|(score, at)| (score, 0, Row::Fact(at))));
            if !found.is_empty() {
                // the Control Panel names some windows two or three times, and a tool may be the same
                let mut names = std::collections::HashSet::new();
                found.retain(|(.., row)| match row {
                    Row::Entry(source @ (Source::Panel | Source::Tools), at) => {
                        names.insert(self.list(*source)[*at].name.to_lowercase())
                    }
                    _ => true,
                });
                // of two that fit as well, the one with the shorter name says it better
                found.sort_by_key(|(score, long, _)| (std::cmp::Reverse(*score), *long));
                return found.into_iter().map(|f| f.2).collect();
            }
        }
        Vec::new()
    }

    fn entry(&self, row: usize) -> Option<&Entry> {
        match self.rows.get(row)? {
            Row::Entry(source, at) => self.list(*source).get(*at),
            _ => None,
        }
    }

    /// Can this line be marked?
    fn is_head(&self, row: usize) -> bool {
        matches!(self.rows.get(row), None | Some(Row::Head(_)))
    }

    /// What a click on a line does.
    fn act(&mut self, cx: Context, row: usize) {
        self.marked = Some(row);
        if let Some(Row::Page(page)) = self.rows.get(row) {
            return self.press(cx, Hit::Page(Page::Group(*page)));
        }
        if self.fact(row).is_some() {
            return;
        }
        let Some(entry) = self.entry(row) else { return };
        if let Some(live) = entry.live().cloned() {
            return self.act_live(cx, live);
        }
        let (Opens::Own(at), Some(own)) = (&entry.opens, entry.own()) else {
            let (opens, name) = (entry.opens.clone(), entry.name.clone());
            return cx.poster.run(move || {
                Message::Told(match catalog::open(&opens) {
                    true => format!("Opened in Windows: {name}"),
                    false => format!("Windows could not open this: {name}"),
                })
            });
        };
        let (at, now) = (*at, own.read());
        match own.kind {
            Kind::Switch(on, off) => self.chose(cx, Command::Set(at, if now == Some(on) { off } else { on })),
            Kind::Pick(all) => {
                let item = |(value, words): &(u32, &str)| {
                    let item = Item::new(*words, Command::Set(at, *value));
                    if now == Some(*value) { item.symbol("\u{E73E}") } else { item }
                };
                self.menu(cx, all.iter().map(item).collect());
            }
        }
    }

    fn act_live(&mut self, cx: Context, live: Live) {
        match &live.kind {
            live::Kind::Switch(on) => {
                self.chose(cx, Command::SetLive(live.id.clone(), if *on { "0" } else { "1" }.into()));
            }
            live::Kind::Pick(all, now) if all.len() <= MANY => {
                let item = |(value, words): &(String, String)| {
                    let item = Item::new(words.clone(), Command::SetLive(live.id.clone(), value.clone()));
                    if now == value { item.symbol("\u{E73E}") } else { item }
                };
                self.menu(cx, all.iter().map(item).collect());
            }
            live::Kind::Picture(now) => {
                let ask = Ask {
                    title: "Which picture?",
                    button: "Take",
                    start: folders::start(Some(std::path::Path::new(now)).filter(|p| p.is_file()), KEY, "Pictures"),
                    create: false,
                    before: Vec::new(),
                    files: Some(Files {
                        what: "pictures",
                        kinds: &["jpg", "jpeg", "png", "bmp", "gif", "tif", "tiff", "webp", "heic", "avif"],
                        previews: true,
                    }),
                };
                self.hot = None;
                self.folders.ask(cx, Message::Folders, ask, live.id);
            }
            kind => {
                let (words, marked) = match kind {
                    live::Kind::Pick(all, now) => (String::new(), all.iter().position(|a| a.0 == *now).unwrap_or(0)),
                    _ => (live.value(), 0),
                };
                let mut field = Field::new(&words);
                field.select_all();
                let scroll = marked.saturating_sub(view::CHOICES / 2);
                self.over = Some(Over::Ask { live: Box::new(live), field, scroll, marked, why: String::new() });
                self.hot = None;
            }
        }
    }

    /// The choices of a long list that fit what is typed.
    fn fitting(live: &Live, field: &Field) -> Vec<(String, String)> {
        let live::Kind::Pick(all, _) = &live.kind else { return Vec::new() };
        let words = field.text().to_lowercase();
        let fits = |a: &&(String, String)| words.split_whitespace().all(|w| a.1.to_lowercase().contains(w));
        all.iter().filter(fits).cloned().collect()
    }

    /// What is written or marked is taken.
    fn save(&mut self, cx: Context) {
        let Some(Over::Ask { live, field, marked, .. }) = &self.over else { return };
        let value = match &live.kind {
            live::Kind::Pick(..) => match Self::fitting(live, field).get(*marked) {
                Some(one) => one.0.clone(),
                None => return,
            },
            _ => field.text().trim().to_string(),
        };
        if value == live.value() {
            self.over = None;
            return cx.redraw();
        }
        let id = live.id.clone();
        self.chose(cx, Command::SetLive(id, value));
    }

    /// The key is for what lies over the page.
    fn key_over(&mut self, cx: Context, key: Key) {
        match &mut self.over {
            Some(Over::Keep { .. }) => match key.code {
                VK_RETURN => self.press(cx, Hit::Keep),
                VK_ESCAPE => self.press(cx, Hit::No),
                _ => {}
            },
            Some(Over::Ask { live, field, scroll, marked, .. }) => match key.code {
                VK_ESCAPE => self.press(cx, Hit::No),
                VK_RETURN => self.save(cx),
                VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT => {
                    let last = Self::fitting(live, field).len().saturating_sub(1);
                    let by = if matches!(key.code, VK_PRIOR | VK_NEXT) { view::CHOICES } else { 1 };
                    let down = matches!(key.code, VK_DOWN | VK_NEXT);
                    *marked = if down { *marked + by } else { marked.saturating_sub(by) }.min(last);
                    *scroll = (*scroll).min(*marked).max((*marked + 1).saturating_sub(view::CHOICES));
                }
                _ => {
                    if field.key(&key) == Edited::Text {
                        (*scroll, *marked) = (0, 0);
                    }
                }
            },
            None => {}
        }
        cx.redraw();
    }

    /// Asks Windows about a part, after something else was done. What it said before no longer counts.
    fn look_after(&mut self, cx: Context, part: Part, first: impl FnOnce() + Send + 'static) {
        let asked = &mut self.asked[part as usize];
        *asked += 1;
        let number = *asked;
        cx.poster.run(move || {
            first();
            Message::Live(part, number, part.list())
        });
    }

    fn look(&mut self, cx: Context, part: Part) {
        self.look_after(cx, part, || ());
    }

    /// To what this is being changed right now, if it is.
    fn changing(&self, entry: &Entry) -> Option<String> {
        self.changes.iter().rev().find_map(|(change, _)| match (change, &entry.opens) {
            (Change::Own(at, value), Opens::Own(own)) if at == own => Some(value.to_string()),
            (Change::Live(id, value), Opens::Live(live)) if *id == live.id => Some(value.clone()),
            _ => None,
        })
    }

    /// One change after the other. Of two for the same setting that still wait, only the last one counts.
    fn change(&mut self, cx: Context, change: Change, back: bool) {
        let waiting = self.changes.len().min(1);
        let same = self.changes.iter().skip(waiting).position(|c| c.0.same(&change));
        match same {
            Some(at) => self.changes[waiting + at] = (change, back),
            None => self.changes.push_back((change, back)),
        }
        if waiting == 0 {
            self.work(cx);
        }
    }

    /// Begins with the first one that waits.
    fn work(&mut self, cx: Context) {
        // the question if a picture can be seen comes first: the answer may take back what is on the screens
        if matches!(self.over, Some(Over::Keep { .. })) {
            return;
        }
        match self.changes.front().map(|c| c.0.clone()) {
            Some(Change::Own(at, value)) => cx.poster.run(move || {
                let before = own::ALL[at].read();
                let done = before == Some(value) || own::ALL[at].write(value);
                Message::Changed(at, done, before.filter(|b| *b != value))
            }),
            Some(Change::Live(id, value)) => {
                let name = self.live.iter().flatten().find(|l| l.id == id).map(|l| l.name.clone()).unwrap_or_default();
                cx.poster.run(move || {
                    let done = live::set(&id, &value);
                    Message::LiveDone(name, id, done)
                });
            }
            None => {}
        }
    }

    /// Says so if Windows takes back what was changed a short while ago.
    fn watch(&mut self, cx: Context, part: Part) {
        let Some((name, id, value, when)) = &self.last else { return };
        if when.elapsed() > WATCH {
            self.last = None;
        } else if let Some(now) = self.live[part as usize].iter().find(|l| l.id == *id)
            && now.value() != *value
            && part != Part::Light
        {
            let words = format!("{name}: Windows has put it back to {}", now.shown());
            self.last = None;
            self.notify(cx, words);
        }
    }

    /// Asks Windows again about what is shown now.
    fn look_again(&mut self, cx: Context) {
        let mut parts: Vec<Part> = self.last.iter().filter_map(|l| Part::of(&l.1)).collect();
        for row in &self.rows {
            if let Row::Entry(Source::Live, at) = row
                && let Some(part) = self.list(Source::Live)[*at].live().and_then(|l| Part::of(&l.id))
                && !parts.contains(&part)
            {
                parts.push(part);
            }
        }
        // what the buttons on a screen do is not worth a question each time: that can make its picture flicker
        parts.retain(|p| *p != Part::Light);
        parts.into_iter().for_each(|part| self.look(cx, part));
    }

    fn fact(&self, row: usize) -> Option<&Fact> {
        match self.rows.get(row)? {
            Row::Fact(i) => self.facts.get(*i),
            _ => None,
        }
    }

    /// Marks the next line in a direction that is no heading.
    fn step(&mut self, by: isize) {
        let mut at = self.marked.map_or(if by > 0 { -1 } else { self.rows.len() as isize }, |m| m as isize);
        let end = self.rows.len() as isize;
        let mut left = by.abs();
        while left > 0 {
            let mut next = at + by.signum();
            while (0..end).contains(&next) && self.is_head(next as usize) {
                next += by.signum();
            }
            if !(0..end).contains(&next) {
                break;
            }
            (at, left) = (next, left - 1);
        }
        if !(0..end).contains(&at) {
            return;
        }
        let at = at as usize;
        self.marked = Some(at);
        self.see(at);
    }

    /// Scrolls until a line can be seen, and what is right above it: a heading, or the top of the page.
    fn see(&mut self, at: usize) {
        let Some((top, bottom)) = self.places.get(at).copied() else { return };
        let above = match at.checked_sub(1) {
            Some(head) if self.is_head(head) => self.places[head].0 - 8.0,
            None => 0.0,
            _ => top - 8.0,
        };
        self.scroll = self.scroll.min(above).max(bottom + 12.0 - self.view);
    }

    /// How far the page can be scrolled.
    fn most(&self) -> f32 {
        (self.long - self.view).max(0.0)
    }

    /// Lines that fit into the window.
    fn fit(&self) -> isize {
        (self.view / 46.0).max(1.0) as isize
    }

    fn copy(&mut self, cx: Context, text: &str, said: &str) {
        shell::copy_text(text);
        self.notify(cx, said.into());
    }

    fn chose(&mut self, cx: Context, command: Command) {
        match command {
            Command::Value(row) => {
                if let Some(value) = self.fact(row).map(|f| f.value.clone()) {
                    self.copy(cx, &value, &format!("Copied: {value}"));
                }
            }
            Command::Whole(row) => {
                if let Some(whole) = self.fact(row).map(|f| format!("{}: {}", f.name, f.value)) {
                    self.copy(cx, &whole, "Copied");
                }
            }
            Command::Group(row) => {
                if let Some(one) = self.fact(row) {
                    let same = |f: &&Fact| f.section == one.section && f.group == one.group;
                    let text = facts::as_text(self.facts.iter().filter(same), true);
                    self.copy(cx, &text, "Copied");
                }
            }
            Command::All(private) => {
                let text = facts::as_text(self.facts.iter(), private);
                self.copy(cx, &text, "Everything is copied");
            }
            Command::Save(private) => {
                let poster = cx.poster.clone();
                cx.later(move |hwnd| {
                    if let Some(path) = dialog::save(hwnd, "Save everything", "This PC.txt", &[("Text", "*.txt")]) {
                        poster.post(Message::SaveTo(path, private));
                    }
                });
            }
            Command::Again => {
                cx.poster.run(|| Message::Facts(gather::all()));
                Part::ALL.into_iter().for_each(|part| self.look(cx, part));
            }
            Command::Set(at, value) => self.change(cx, Change::Own(at, value), false),
            Command::SetLive(id, value) => self.change(cx, Change::Live(id, value), false),
            Command::Edit(code) if let Some(Over::Ask { field, scroll, marked, .. }) = &mut self.over => {
                if field.edit(code) == Edited::Text {
                    (*scroll, *marked) = (0, 0);
                }
            }
            Command::Edit(code) => {
                if self.words.edit(code) == Edited::Text {
                    self.fill();
                }
            }
        }
    }

    fn menu(&self, cx: Context, items: Vec<Item<Command>>) {
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(command) = window::menu(hwnd, items) {
                poster.post(Message::Chose(command));
            }
        });
    }

    /// What can be done with all of it.
    fn everything() -> Vec<Item<Command>> {
        vec![
            Item::new("Copy everything", Command::All(true)),
            Item::new("Copy it without names, addresses and serial numbers", Command::All(false)),
            Item::new("Save everything as a text file…", Command::Save(true)),
            Item::new("Save it without names, addresses and serial numbers…", Command::Save(false)),
            Item::line(),
            Item::new("Look again\tF5", Command::Again),
        ]
    }

    fn right_click(&mut self, cx: Context) {
        match self.hot {
            Some(Hit::Words) => self.menu(cx, self.words.menu(Command::Edit)),
            Some(Hit::Typing) => {
                if let Some(Over::Ask { field, .. }) = &self.over {
                    self.menu(cx, field.menu(Command::Edit));
                }
            }
            Some(Hit::Row(row) | Hit::Copy(row)) if self.fact(row).is_some() => {
                self.marked = Some(row);
                let mut items = vec![
                    Item::new("Copy\tEnter", Command::Value(row)),
                    Item::new("Copy with its name", Command::Whole(row)),
                    Item::new("Copy this group", Command::Group(row)),
                    Item::line(),
                ];
                items.extend(Self::everything());
                self.menu(cx, items);
            }
            _ => {}
        }
        cx.redraw();
    }

    fn press(&mut self, cx: Context, hit: Hit) {
        self.heading = "";
        match hit {
            Hit::Words | Hit::Typing => {}
            Hit::Choose(at) => {
                if let Some(Over::Ask { marked, .. }) = &mut self.over {
                    *marked = at;
                }
                self.save(cx);
            }
            Hit::Save => self.save(cx),
            Hit::Keep => {
                cx.stop_timer(KEEP);
                self.over = None;
                cx.poster.run(|| {
                    live::keep_screens();
                    Message::Told("It stays like this.".into())
                });
                self.work(cx);
            }
            Hit::No => {
                if let Some(Over::Keep { written, .. }) = self.over.take() {
                    cx.stop_timer(KEEP);
                    if written {
                        self.before.pop();
                    }
                    self.last = None;
                    self.look_after(cx, Part::Screens, live::undo_screens);
                    self.work(cx);
                }
            }
            Hit::Clear => {
                self.words = Field::default();
                self.fill();
            }
            Hit::Page(page) => {
                self.page = page;
                self.words = Field::default();
                self.fill();
            }
            Hit::Row(row) => self.act(cx, row),
            Hit::Copy(row) => {
                self.marked = Some(row);
                self.chose(cx, Command::Value(row));
            }
            Hit::More => self.menu(cx, Self::everything()),
            Hit::Instead => {
                settings::SETTINGS_INSTEAD.write(!instead::is_on() as u32); // shows it at once
                cx.poster.run(|| {
                    instead::follow();
                    Message::Told(match instead::is_on() {
                        true => "Win+I opens Fast Settings now.".into(),
                        false => "Win+I opens Windows’ own settings again.".into(),
                    })
                });
            }
            Hit::Theme(choice) => cx.later(move |_| choice.save()),
            Hit::Author => shell::open(update::AUTHOR),
            Hit::Project => shell::open(update::PROJECT),
            Hit::Launcher => apps::open_launcher(),
        }
        cx.redraw();
    }

    fn notify(&mut self, cx: Context, words: String) {
        self.notice = Some((words, false));
        cx.timer(NOTICE, 3000);
        cx.redraw();
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Facts(facts) => {
                let (marked, scroll) = (self.marked, self.scroll);
                let again = !self.facts.is_empty();
                self.facts = facts;
                self.fill();
                if again {
                    (self.marked, self.scroll) = (marked.filter(|m| !self.is_head(*m)), scroll);
                }
            }
            Message::Live(part, number, all) => {
                let at = part as usize;
                // asked before something was changed, or in the middle of it
                let busy = |c: &(Change, bool)| matches!(&c.0, Change::Live(id, _) if Part::of(id) == Some(part));
                if number != self.asked[at] || self.changes.front().is_some_and(busy) {
                    return;
                }
                if self.live[at] == all && self.entries[Source::Live as usize].is_some() {
                    return cx.redraw();
                }
                self.live[at] = all;
                self.watch(cx, part);
                self.entries[Source::Live as usize] = Some(catalog::live(&self.live.concat()));
                let (marked, scroll) = (self.marked, self.scroll);
                let asked = self.over.is_none();
                self.fill();
                self.scroll = scroll;
                self.show_heading();
                if asked && !self.searching() {
                    self.marked = marked.filter(|m| *m < self.rows.len() && !self.is_head(*m));
                }
            }
            Message::LiveDone(name, id, done) => {
                let (change, undone) =
                    self.changes.pop_front().unwrap_or((Change::Live(id.clone(), String::new()), false));
                match done {
                    Ok(None) => {
                        self.over = None;
                        self.notify(cx, format!("{name}: it is like that already"));
                    }
                    Ok(Some(before)) => {
                        if !undone {
                            self.before.push(Before::Live(before.0, before.1));
                        }
                        let words = if undone { "As before" } else { "Done  ·  Ctrl+Z takes it back" };
                        self.notify(cx, format!("{name}: {words}"));
                        self.over = live::is_risky(&id).then_some(Over::Keep { left: TRY, written: !undone });
                        if self.over.is_some() {
                            cx.timer(KEEP, 1000);
                        }
                        // what is written down once more in other words would look as if it was taken back
                        let plain = self
                            .live
                            .iter()
                            .flatten()
                            .any(|l| l.id == id && matches!(l.kind, live::Kind::Switch(_) | live::Kind::Pick(..)));
                        self.last = match change {
                            Change::Live(_, value) if plain => Some((name, id.clone(), value, Instant::now())),
                            _ => None,
                        };
                        cx.timer(LATER, 4000);
                    }
                    Err(words) => match &mut self.over {
                        Some(Over::Ask { why, .. }) => *why = words,
                        _ => self.notify(cx, format!("{name}: {words}")),
                    },
                }
                if let Some(part) = Part::of(&id) {
                    self.look(cx, part);
                }
                self.work(cx);
            }
            Message::Folders(message) => {
                if let Step::Chosen(file, id) = self.folders.receive(message, cx, Message::Folders) {
                    self.took(cx, file, id);
                }
            }
            Message::Entries(entries, source) => {
                if source == Source::Windows {
                    self.pages.clear();
                    for entry in &entries {
                        match self.pages.last_mut().filter(|p| p.name == entry.place) {
                            Some(page) => page.count += 1,
                            None => {
                                let id = if let Opens::Page(id, _) = &entry.opens { id } else { "" };
                                let (badge, topic) = look::page(&entry.place, id);
                                self.pages.push(Group { name: entry.place.clone(), count: 1, badge, topic });
                            }
                        }
                    }
                }
                self.entries[source as usize] = Some(entries);
                let scroll = self.scroll;
                self.fill();
                self.scroll = scroll;
                self.show_heading();
            }
            Message::Changed(at, done, before) => {
                let own = &own::ALL[at];
                let undone = self.changes.pop_front().is_some_and(|c| c.1);
                if let Some(before) = before.filter(|_| done && !undone) {
                    self.before.push(Before::Own(at, before));
                }
                let now = own.read().map(|v| own.words_for(v)).unwrap_or_default();
                let note = if own.note.is_empty() { String::new() } else { format!(" ({})", own.note) };
                self.notify(
                    cx,
                    match done {
                        true if undone => format!("As before: {}: {now}{note}", own.name),
                        true if before.is_none() => format!("{}: it is like that already", own.name),
                        true => format!("{}: {now}{note}  ·  Ctrl+Z takes it back", own.name),
                        false => format!("Windows did not change it. {}: {now}", own.name),
                    },
                );
                self.work(cx);
            }
            Message::Chose(command) => self.chose(cx, command),
            Message::Told(words) => self.notify(cx, words),
            Message::SaveTo(path, private) => {
                let text = facts::as_text(self.facts.iter(), private);
                cx.poster.run(move || {
                    Message::Told(match std::fs::write(&path, text) {
                        Ok(()) => "Saved".into(),
                        Err(e) => format!("It couldn’t be saved: {e}"),
                    })
                });
            }
            Message::Update(update::State::Available(version)) => {
                self.notify(cx, format!("Version {version} is available"));
                self.notice.as_mut().unwrap().1 = true;
            }
            Message::Update(_) => return,
        }
        cx.redraw();
    }

    fn took(&mut self, cx: Context, file: PathBuf, id: String) {
        folders::keep(KEY, &file);
        self.chose(cx, Command::SetLive(id, file.to_string_lossy().into_owned()));
    }

    fn key(&mut self, cx: Context, key: Key) {
        self.heading = "";
        if self.over.is_some() {
            return self.key_over(cx, key);
        }
        match key.code {
            VK_ESCAPE if self.searching() => self.press(cx, Hit::Clear),
            VK_ESCAPE if self.page.back().is_some() => self.back(cx),
            VK_ESCAPE if self.page != Page::Own(0) => self.press(cx, Hit::Page(Page::Own(0))),
            VK_ESCAPE => cx.close(),
            VK_F5 => self.chose(cx, Command::Again),
            // in the search it belongs to the words
            VK_Z if key.ctrl && !self.searching() => match self.before.pop() {
                Some(Before::Own(at, value)) => self.change(cx, Change::Own(at, value), true),
                Some(Before::Live(id, value)) => self.change(cx, Change::Live(id, value), true),
                None => self.notify(cx, "Nothing was changed here since the window is open.".into()),
            },
            VK_F | VK_L if key.ctrl => self.words.select_all(),
            VK_OEM_COMMA if key.ctrl => self.press(cx, Hit::Page(Page::Settings)),
            VK_TAB => self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift),
            VK_UP => self.step(-1),
            VK_DOWN => self.step(1),
            VK_PRIOR => self.step(-self.fit()),
            VK_NEXT => self.step(self.fit()),
            VK_RETURN => match (self.marked, self.hot) {
                (_, Some(hit @ (Hit::Page(_) | Hit::Theme(_) | Hit::More | Hit::Launcher | Hit::Project))) => {
                    self.press(cx, hit)
                }
                (Some(row), _) if self.fact(row).is_some() => self.chose(cx, Command::Value(row)),
                (Some(row), _) => self.act(cx, row),
                _ => {}
            },
            VK_C if key.ctrl && self.marked.is_some_and(|m| self.fact(m).is_some()) && !self.words.has_selection() => {
                if let Some(row) = self.marked {
                    self.chose(cx, Command::Value(row));
                }
            }
            _ => {
                if self.words.key(&key) == Edited::Text {
                    self.fill();
                }
            }
        }
        cx.redraw();
    }

    fn back(&mut self, cx: Context) {
        if let Some(page) = self.page.back() {
            let from = self.page;
            self.press(cx, Hit::Page(page));
            if let Page::Group(at) = from {
                // the page one comes from is in sight again
                self.marked = self.rows.iter().position(|r| *r == Row::Page(at));
                self.place_rows();
                if let Some(at) = self.marked {
                    self.scroll = self.places[at].0 - self.view / 2.0;
                }
            }
        }
    }

    fn dragged(&mut self, cx: Context, x: f32, y: f32) -> bool {
        if let Some(part) = self.line.drag(y) {
            (self.scroll, self.jump) = (part * self.most(), true);
        } else if let Some(Over::Ask { field, .. }) = &mut self.over {
            if !field.drag(x) {
                return false;
            }
        } else if !self.words.drag(x) {
            return false;
        }
        cx.redraw();
        true
    }
}

impl App for System {
    type Message = Message;

    fn draw(&mut self, c: &Canvas) -> Result<()> {
        self.paint(c)?;
        self.paint_over(c)?;
        if let Some((words, _)) = &self.notice {
            c.notice(words)?;
        }
        self.folders.draw(c)
    }

    /// A picture nobody has confirmed does not outlive the window.
    fn closing(&mut self, _: &Cx<Message>) -> bool {
        if let Some(Over::Keep { .. }) = self.over.take() {
            live::undo_screens();
        }
        true
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        let event = match self.folders.event(event, cx, Message::Folders) {
            Step::App(event) => event,
            Step::Taken => return,
            Step::Chosen(file, id) => return self.took(cx, file, id),
        };
        match event {
            Event::Message(message) => self.receive(cx, message),
            Event::Key(key) => self.key(cx, key),
            Event::Char(ch) if let Some(over) = &mut self.over => {
                if let Over::Ask { field, scroll, marked, .. } = over
                    && field.typed(ch)
                {
                    (*scroll, *marked) = (0, 0);
                    cx.redraw();
                }
            }
            Event::Char(c) => {
                if self.words.typed(c) {
                    self.fill();
                    cx.redraw();
                }
            }
            Event::Move(x, y) => {
                if self.dragged(cx, x, y) {
                    return;
                }
                let line = self.line.point(x, y);
                let hot = if self.line.is_hot() { None } else { page::hit(&self.spots, x, y) };
                if hot != self.hot || line {
                    self.hot = hot;
                    cx.redraw();
                }
            }
            Event::Leave => {
                self.line.point(-1.0, -1.0);
                self.hot = None;
                cx.redraw();
            }
            Event::Down { button: Button::Left, x, y, double } => {
                if self.notice.as_ref().is_some_and(|n| n.1) && inside(&self.notice_area, x, y) {
                    self.notice = None;
                    return apps::open_launcher();
                }
                if self.over.is_none() && self.line.grab(x, y).is_some() {
                    cx.capture();
                    self.dragged(cx, x, y);
                    return;
                }
                let Some(hit) = page::hit(&self.spots, x, y) else { return };
                if hit == Hit::Typing
                    && let Some(Over::Ask { field, .. }) = &mut self.over
                {
                    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                    field.press(x, double, shift);
                    cx.capture();
                }
                if hit == Hit::Words {
                    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                    self.words.press(x, double, shift);
                    cx.capture();
                }
                self.press(cx, hit);
                if let (Hit::Row(row), true) = (hit, double)
                    && self.fact(row).is_some()
                {
                    self.chose(cx, Command::Value(row));
                }
            }
            Event::Up { button: Button::Left, .. } => {
                let typing = if let Some(Over::Ask { field, .. }) = &mut self.over { field.let_go() } else { false };
                if self.line.let_go() | self.words.let_go() | typing {
                    cx.release();
                    cx.redraw();
                }
            }
            Event::Lost => {
                self.line.let_go();
                self.words.let_go();
                if let Some(Over::Ask { field, .. }) = &mut self.over {
                    field.let_go();
                }
            }
            Event::Down { button: Button::Back, .. } => {
                if self.over.is_some() {
                    self.press(cx, Hit::No);
                } else if self.searching() {
                    self.press(cx, Hit::Clear);
                } else {
                    self.back(cx);
                }
            }
            // something else may have changed what is shown
            Event::Active(true) => {
                self.look_again(cx);
                cx.redraw();
            }
            Event::Up { button: Button::Right, x, y } => {
                self.hot = page::hit(&self.spots, x, y);
                self.right_click(cx);
            }
            Event::Wheel { by, .. } if let Some(over) = &mut self.over => {
                if let Over::Ask { live, field, scroll, .. } = over {
                    let most = Self::fitting(live, field).len().saturating_sub(view::CHOICES);
                    *scroll = (*scroll as f32 - by * 3.0).round().clamp(0.0, most as f32) as usize;
                    cx.redraw();
                }
            }
            Event::Wheel { by, .. } => {
                self.heading = "";
                self.scroll = (self.scroll - by * 120.0).clamp(0.0, self.most());
                cx.redraw();
            }
            Event::Timer(NOTICE) => {
                cx.stop_timer(NOTICE);
                self.notice = None;
                cx.redraw();
            }
            Event::Timer(KEEP) => {
                match &mut self.over {
                    Some(Over::Keep { left, .. }) if *left > 1 => *left -= 1,
                    _ => self.press(cx, Hit::No),
                }
                cx.redraw();
            }
            Event::Settings => cx.redraw(),
            Event::Handed(words) => {
                cx.later(|hwnd| {
                    if unsafe { IsIconic(hwnd) }.as_bool() {
                        let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
                    }
                    window::to_front(hwnd);
                });
                // what was asked last has to be answered first
                if self.over.is_none() {
                    self.ask(&words.first().map(|w| w.to_string_lossy()).unwrap_or_default());
                }
                cx.redraw();
            }
            // many come one after the other: a moment after the last one Windows is asked
            Event::Changed => cx.timer(SOON, 500),
            Event::Timer(timer @ (SOON | LATER)) => {
                cx.stop_timer(timer);
                // the change itself asks when it is done, and a window nobody sees when it is in front again
                if self.changes.is_empty() && !unsafe { IsIconic(cx.hwnd) }.as_bool() {
                    self.look_again(cx);
                }
                cx.redraw();
            }
            _ => {}
        }
    }

    fn draggable(&self, x: f32, y: f32) -> bool {
        page::hit(&self.spots, x, y).is_none()
    }
}

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    if let [switch, id, value] = &words[..]
        && switch == "--set"
    {
        std::process::exit(own::obey(id, value));
    }
    if let [switch, id, value] = &words[..]
        && switch == "--live"
    {
        std::process::exit(live::obey(id, value));
    }
    if let [switch, question @ ..] = &words[..]
        && switch == "--text"
    {
        // for a terminal: everything about the PC, or whatever fits the words, and how long that took
        let begun = std::time::Instant::now();
        let facts = gather::all();
        if question.is_empty() {
            println!("{}\nin {:.1?}", facts::as_text(facts.iter(), true), begun.elapsed());
            return;
        }
        let here: Vec<Live> = Part::ALL.into_iter().flat_map(Part::list).collect();
        let entries =
            [catalog::own(), catalog::live(&here), catalog::tools(), catalog::panel(), catalog::windows()].concat();
        let (read, begun) = (begun.elapsed(), std::time::Instant::now());
        let Some(question) = Question::new(&question.join(" "), Care::Exact) else { return };
        let mut found: Vec<(u32, String)> = Vec::new();
        found.extend(entries.iter().filter_map(|e| Some((e.score(&question)?, format!("{} › {}", e.place, e.name)))));
        found.extend(
            facts::scored(&facts, &question)
                .map(|(score, at)| (score, format!("{} › {}: {}", facts[at].group, facts[at].name, facts[at].value))),
        );
        let took = begun.elapsed();
        found.sort_by_key(|f| std::cmp::Reverse(f.0));
        found.iter().for_each(|(score, line)| println!("{score:4} {line}"));
        println!("{} settings and {} facts, read in {read:.1?}, searched in {took:.1?}", entries.len(), facts.len());
        return;
    }
    match words.first().map(String::as_str) {
        Some("--keys") => return drop(instead::stay()),
        // the launcher changed a setting
        Some("--follow") => return instead::follow(),
        // called by the uninstaller and by the launcher
        Some("--give-back") => return instead::give_back(),
        // a page that has nothing in it here
        Some(address) if address.starts_with(instead::SCHEME) && instead::page(address).is_none() => {
            return shell::open(address);
        }
        _ => {}
    }
    let words = words.join(" ");
    let asked: Vec<PathBuf> = (!words.is_empty()).then(|| PathBuf::from(&words)).into_iter().collect();
    // one window for all: two could take back each other's work
    if window::aside().is_none() && window::hand_over("Fast Settings", &asked) {
        return;
    }
    apps::renamed("Fast System Info", "Fast Settings");
    let options = Options { name: "Fast Settings", key: KEY, size: (1040, 760), smallest: (800, 600), video: false };
    window::run(options, |cx, canvas| System::new(cx, canvas, words))
}
