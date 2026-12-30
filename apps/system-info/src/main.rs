//! Fast System Info: everything about the PC, found as you type. `gather.rs`, `devices.rs` and `smbios.rs` find it out,
//! `facts.rs` searches in it. This file and `view.rs` are the window. It only looks, and changes nothing.
#![windows_subsystem = "windows"]

mod devices;
mod facts;
mod gather;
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

use facts::{Fact, Section};

const KEY: &str = "Software\\Akulav\\Fast System Info";
const NOTICE: usize = 1;

/// What is shown in the middle.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Page {
    /// What is asked for most.
    Top,
    Section(Section),
    Settings,
    About,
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
    Edit(VIRTUAL_KEY),
}

enum Message {
    Facts(Vec<Fact>),
    Chose(Command),
    Told(String),
    SaveTo(PathBuf, bool),
    Update(update::State),
}

/// A line of the list.
#[derive(Clone, Debug, PartialEq)]
enum Row {
    Head(String),
    Fact(usize),
}

type Context<'a> = &'a Cx<Message>;

struct System {
    facts: Vec<Fact>,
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
        cx.poster.run(|| Message::Update(update::soon()));
        System {
            facts: Vec::new(),
            words: Field::new(&words),
            page: Page::Top,
            rows: Vec::new(),
            marked: None,
            scroll: 0,
            fit: 1,
            list_area: Rect::default(),
            wheel: Wheel::default(),
            line: Line::default(),
            spots: Vec::new(),
            hot: None,
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-system-info.ico")),
            notice: None,
            notice_area: Rect::default(),
        }
    }

    fn searching(&self) -> bool {
        !self.words.text().trim().is_empty()
    }

    /// Puts together what the list shows.
    fn fill(&mut self) {
        (self.marked, self.scroll) = (None, 0);
        self.rows.clear();
        if self.searching() {
            self.rows.extend(facts::find(&self.facts, &self.words.text()).into_iter().map(Row::Fact));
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
            Page::Settings | Page::About => {}
        }
    }

    fn fact(&self, row: usize) -> Option<&Fact> {
        match self.rows.get(row)? {
            Row::Fact(i) => self.facts.get(*i),
            Row::Head(_) => None,
        }
    }

    /// Marks the next line in a direction that has something to copy.
    fn step(&mut self, by: isize) {
        let mut at = self.marked.map_or(if by > 0 { -1 } else { self.rows.len() as isize }, |m| m as isize);
        let end = self.rows.len() as isize;
        let mut left = by.abs();
        while left > 0 {
            let mut next = at + by.signum();
            while (0..end).contains(&next) && self.fact(next as usize).is_none() {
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
        let top = if at > 0 && self.fact(at - 1).is_none() { at - 1 } else { at };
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
            Some(Hit::Row(row) | Hit::Copy(row)) => {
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
            Hit::Row(row) => self.marked = Some(row),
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
                    (self.marked, self.scroll) = (marked.filter(|m| self.fact(*m).is_some()), scroll);
                }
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
            VK_ESCAPE if self.page != Page::Top => self.press(cx, Hit::Page(Page::Top)),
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
                (Some(row), _) => self.chose(cx, Command::Value(row)),
                _ => {}
            },
            VK_C if key.ctrl && self.marked.is_some() && !self.words.has_selection() => {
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
                if let (Hit::Row(row), true) = (hit, double) {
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
    if let [switch, question @ ..] = &words[..]
        && switch == "--text"
    {
        // for a terminal: everything, or what fits the words
        let begun = std::time::Instant::now();
        let all = gather::all();
        let took = begun.elapsed();
        if question.is_empty() {
            println!("{}\nin {took:.1?}", facts::as_text(all.iter(), true));
        }
        for at in facts::find(&all, &question.join(" ")) {
            println!("{} › {}: {}", all[at].group, all[at].name, all[at].value);
        }
        return;
    }
    let options = Options { name: "Fast System Info", key: KEY, size: (1040, 740), smallest: (760, 540), video: false };
    window::run(options, |cx, canvas| System::new(cx, canvas, words.join(" ")))
}
