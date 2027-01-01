//! Fast Settings: every setting of Windows and everything about the PC, found as you type. `own.rs` has the settings that
//! are changed right here, `catalog.rs` knows where all others are, and opens them. `gather.rs`, `devices.rs` and
//! `smbios.rs` find out about the PC, which only looks, and `facts.rs` is what they found. `find.rs` is the search in all
//! of it. This file and `view.rs` are the window.
#![windows_subsystem = "windows"]

mod catalog;
mod devices;
mod facts;
mod find;
mod gather;
mod own;
mod smbios;
mod view;

use std::path::PathBuf;

use fast_common::canvas::{Canvas, Image, Rect, inside};
use fast_common::page::{self, Spot};
use fast_common::scroll::{Line, Wheel};
use fast_common::text::{Edited, Field};
use fast_common::theme::Choice;
use fast_common::window::{self, App, Button, Cx, Event, Item, Key, Options};
use fast_common::{apps, dialog, shell, update};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

use catalog::{Entry, Opens};
use facts::{Fact, Section};
use find::{Care, Question};
use own::Kind;

const KEY: &str = "Software\\Akulav\\Fast Settings";
const NOTICE: usize = 1;

/// What is shown in the middle.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Page {
    /// What is changed right here.
    Own,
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
            Page::Top | Page::Section(_) => Some(Page::Own),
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
    Theme(Choice),
    Author,
    Project,
    Launcher,
}

#[derive(Clone, Copy, Debug)]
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
    Edit(VIRTUAL_KEY),
}

enum Message {
    Facts(Vec<Fact>),
    Entries(Vec<Entry>, Source),
    /// One of `own::ALL` was changed: its number, and if it is as wanted.
    Changed(usize, bool),
    Chose(Command),
    Told(String),
    SaveTo(PathBuf, bool),
    Update(update::State),
}

/// Where settings come from. Each is looked for by itself, and is there as soon as it is found.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    Own,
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

struct System {
    facts: Vec<Fact>,
    /// For each source; None while it is looked for.
    entries: [Option<Vec<Entry>>; 4],
    /// The pages of Windows' settings app and how many settings are on them.
    pages: Vec<(String, usize)>,
    words: Field,
    page: Page,
    rows: Vec<Row>,
    marked: Option<usize>,
    scroll: usize,
    fit: usize,
    list_area: Rect,
    wheel: Wheel,
    line: Line,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    icon: Option<Image>,
    /// Words, and if a click opens the launcher.
    notice: Option<(String, bool)>,
    notice_area: Rect,
}

impl System {
    fn new(cx: Context, canvas: &Canvas, words: String) -> Self {
        cx.poster.run(|| Message::Facts(gather::all()));
        cx.poster.run(|| Message::Entries(catalog::panel(), Source::Panel));
        cx.poster.run(|| Message::Entries(catalog::windows(), Source::Windows));
        cx.poster.run(|| Message::Update(update::soon()));
        let mut new = System {
            facts: Vec::new(),
            // these two are known at once
            entries: [Some(catalog::own()), Some(catalog::tools()), None, None],
            pages: Vec::new(),
            words: Field::new(&words),
            page: Page::Own,
            rows: Vec::new(),
            marked: None,
            scroll: 0,
            fit: 1,
            list_area: Rect::default(),
            wheel: Wheel::default(),
            line: Line::default(),
            spots: Vec::new(),
            hot: None,
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-settings.ico")),
            notice: None,
            notice_area: Rect::default(),
        };
        new.fill();
        new
    }

    fn list(&self, source: Source) -> &[Entry] {
        self.entries[source as usize].as_deref().unwrap_or_default()
    }

    fn searching(&self) -> bool {
        !self.words.text().trim().is_empty()
    }

    /// Puts together what the list shows.
    fn fill(&mut self) {
        (self.marked, self.scroll) = (None, 0);
        self.rows.clear();
        if self.searching() {
            self.rows = self.search();
            self.marked = (!self.rows.is_empty()).then_some(0);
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
            Page::Own => self.fill_by_place(Source::Own),
            Page::Panel => self.fill_by_place(Source::Panel),
            Page::Tools => self.fill_by_place(Source::Tools),
            Page::Windows => self.rows.extend((0..self.pages.len()).map(Row::Page)),
            Page::Group(page) => {
                let Some((name, _)) = self.pages.get(page).cloned() else { return };
                let all = self.list(Source::Windows).iter().enumerate();
                let rows = all.filter(|e| e.1.place == name).map(|e| Row::Entry(Source::Windows, e.0));
                let rows: Vec<Row> = [Row::Head(name.clone())].into_iter().chain(rows).collect();
                self.rows = rows;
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
            for source in [Source::Own, Source::Tools, Source::Panel, Source::Windows] {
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
        // the head of the group stays in sight
        let top = if at > 0 && self.is_head(at - 1) { at - 1 } else { at };
        self.scroll = self.scroll.min(top).max((at + 1).saturating_sub(self.fit));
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
            Command::Again => cx.poster.run(|| Message::Facts(gather::all())),
            Command::Set(at, value) => cx.poster.run(move || Message::Changed(at, own::ALL[at].write(value))),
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
        match hit {
            Hit::Words => {}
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
            Message::Entries(entries, source) => {
                if source == Source::Windows {
                    self.pages.clear();
                    for entry in &entries {
                        match self.pages.last_mut().filter(|p| p.0 == entry.place) {
                            Some(page) => page.1 += 1,
                            None => self.pages.push((entry.place.clone(), 1)),
                        }
                    }
                }
                self.entries[source as usize] = Some(entries);
                let scroll = self.scroll;
                self.fill();
                self.scroll = scroll;
            }
            Message::Changed(at, done) => {
                let own = &own::ALL[at];
                let now = own.read().map(|v| own.words_for(v)).unwrap_or_default();
                let note = if own.note.is_empty() { String::new() } else { format!(" ({})", own.note) };
                self.notify(
                    cx,
                    match done {
                        true => format!("{}: {now}{note}", own.name),
                        false => format!("Windows did not change it. {}: {now}", own.name),
                    },
                );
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

    fn key(&mut self, cx: Context, key: Key) {
        match key.code {
            VK_ESCAPE if self.searching() => self.press(cx, Hit::Clear),
            VK_ESCAPE if self.page.back().is_some() => self.back(cx),
            VK_ESCAPE if self.page != Page::Own => self.press(cx, Hit::Page(Page::Own)),
            VK_ESCAPE => cx.close(),
            VK_F5 => self.chose(cx, Command::Again),
            VK_F | VK_L if key.ctrl => self.words.select_all(),
            VK_OEM_COMMA if key.ctrl => self.press(cx, Hit::Page(Page::Settings)),
            VK_TAB => self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift),
            VK_UP => self.step(-1),
            VK_DOWN => self.step(1),
            VK_PRIOR => self.step(-(self.fit as isize)),
            VK_NEXT => self.step(self.fit as isize),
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
                self.marked = Some(at);
                self.scroll = at.saturating_sub(self.fit / 2);
            }
        }
    }

    fn dragged(&mut self, cx: Context, x: f32, y: f32) -> bool {
        if let Some(part) = self.line.drag(y) {
            self.scroll = (part * self.rows.len().saturating_sub(self.fit) as f32).round() as usize;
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
        match &self.notice {
            Some((words, _)) => c.notice(words),
            None => Ok(()),
        }
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        match event {
            Event::Message(message) => self.receive(cx, message),
            Event::Key(key) => self.key(cx, key),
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
                if self.line.grab(x, y).is_some() {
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
                self.press(cx, hit);
                if let (Hit::Row(row), true) = (hit, double)
                    && self.fact(row).is_some()
                {
                    self.chose(cx, Command::Value(row));
                }
            }
            Event::Up { button: Button::Left, .. } => {
                if self.line.let_go() | self.words.let_go() {
                    cx.release();
                    cx.redraw();
                }
            }
            Event::Lost => {
                self.line.let_go();
                self.words.let_go();
            }
            Event::Down { button: Button::Back, .. } => {
                if self.searching() {
                    self.press(cx, Hit::Clear);
                } else {
                    self.back(cx);
                }
            }
            // something else may have changed what is shown
            Event::Active(true) => cx.redraw(),
            Event::Up { button: Button::Right, x, y } => {
                self.hot = page::hit(&self.spots, x, y);
                self.right_click(cx);
            }
            Event::Wheel { by, .. } => {
                self.scroll = self.wheel.scroll(by, self.scroll, self.rows.len(), self.fit);
                cx.redraw();
            }
            Event::Timer(NOTICE) => {
                cx.stop_timer(NOTICE);
                self.notice = None;
                cx.redraw();
            }
            Event::Settings => cx.redraw(),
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
        let entries = [catalog::own(), catalog::tools(), catalog::panel(), catalog::windows()].concat();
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
    apps::renamed("Fast System Info", "Fast Settings");
    let options = Options { name: "Fast Settings", key: KEY, size: (1040, 740), smallest: (760, 540), video: false };
    window::run(options, |cx, canvas| System::new(cx, canvas, words.join(" ")))
}
