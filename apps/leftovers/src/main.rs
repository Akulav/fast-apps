//! Fast Leftovers: what uninstalled apps left behind. `scan.rs` finds it, `clean.rs` takes it away. This file is the
//! window. Nothing is ticked before the user does it.
#![windows_subsystem = "windows"]

mod clean;
mod scan;

use std::collections::HashSet;
use std::path::PathBuf;

use fast_common::canvas::{Align, Canvas, Image, Rect, inside, rect};
use fast_common::hive;
use fast_common::page::{self, Page, Spot, TabItem};
use fast_common::scroll::{Line, Wheel};
use fast_common::theme::Choice;
use fast_common::window::{self, App, Button, Cx, Event, Item as Entry, Key, Options, TITLE};
use fast_common::{apps, registry, shell, text, update};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

use clean::Done;
use scan::{Item, Kind, What};

const KEY: &str = "Software\\Akulav\\Fast Leftovers";
/// What the user doesn't want to see again.
const IGNORED: &str = "Ignored";
const NOTICE: usize = 1;
const ROW: f32 = 50.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tab {
    Found,
    Kept,
    Settings,
    About,
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Tab(Tab),
    Again,
    Row(usize),
    /// All of a kind, on or off.
    All(Kind),
    Sure,
    Remove,
    Yes,
    No,
    Administrator,
    PutBack(PathBuf),
    Forget(PathBuf),
    ShowIgnored,
    Theme(Choice),
    Author,
    Project,
    Launcher,
}

#[derive(Clone, Copy)]
enum Command {
    Show,
    Copy,
    Ignore,
}

enum Message {
    Found(Vec<Row>),
    Done(Done),
    Kept(Vec<PathBuf>),
    PutBack(std::result::Result<(), String>),
    Chose(Command, usize),
    Update(update::State),
}

type Context<'a> = &'a Cx<Message>;

struct Row {
    item: Item,
    ticked: bool,
    /// Only an administrator can change it, and we have none's rights.
    locked: bool,
}

/// What the list shows, line by line.
#[derive(Clone, Copy)]
enum Shown {
    Head(Kind),
    Row(usize),
}

struct Leftovers {
    tab: Tab,
    /// None while it looks.
    rows: Option<Vec<Row>>,
    busy: bool,
    asking: bool,
    kept: Vec<PathBuf>,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    scroll: usize,
    fit: usize,
    wheel: Wheel,
    line: Line,
    icon: Option<Image>,
    notice: Option<(String, bool)>,
    notice_area: Rect,
    elevated: bool,
}

fn ignored() -> HashSet<String> {
    registry::read_text(KEY, IGNORED).unwrap_or_default().lines().map(String::from).collect()
}

fn find() -> Message {
    let ignored = ignored();
    let locked = |item: &Item| match &item.what {
        What::Path(_) => false, // Windows asks by itself
        What::Key(place) => !hive::can_change(place) || place.parent().is_none_or(|p| !hive::can_change(&p)),
        What::Value(place, _) => !hive::can_change(place),
    };
    let found = scan::scan().into_iter().filter(|i| !ignored.contains(&i.place()));
    Message::Found(found.map(|item| Row { locked: locked(&item), item, ticked: false }).collect())
}

impl Leftovers {
    fn new(cx: Context, canvas: &Canvas) -> Self {
        cx.poster.run(find);
        cx.poster.run(|| Message::Kept(clean::kept()));
        cx.poster.run(|| Message::Update(update::soon()));
        Leftovers {
            tab: Tab::Found,
            rows: None,
            busy: false,
            asking: false,
            kept: Vec::new(),
            spots: Vec::new(),
            hot: None,
            scroll: 0,
            fit: 0,
            wheel: Wheel::default(),
            line: Line::default(),
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-leftovers.ico")),
            notice: None,
            notice_area: canvas.notice_box(),
            elevated: shell::elevated(),
        }
    }

    fn rows(&self) -> &[Row] {
        self.rows.as_deref().unwrap_or_default()
    }

    /// The lines of the list: a heading for each kind there is, and what belongs to it.
    fn shown(&self) -> Vec<Shown> {
        let mut shown = Vec::new();
        for kind in Kind::ALL {
            let of: Vec<usize> = (0..self.rows().len()).filter(|i| self.rows()[*i].item.kind == kind).collect();
            if !of.is_empty() {
                shown.push(Shown::Head(kind));
                shown.extend(of.into_iter().map(Shown::Row));
            }
        }
        shown
    }

    fn ticked(&self) -> Vec<Item> {
        self.rows().iter().filter(|r| r.ticked && !r.locked).map(|r| r.item.clone()).collect()
    }

    fn look(&mut self, cx: Context) {
        (self.rows, self.scroll, self.asking) = (None, 0, false);
        cx.poster.run(find);
    }

    fn notify(&mut self, cx: Context, words: String) {
        self.notice = Some((words, false));
        cx.timer(NOTICE, 8000);
        cx.redraw();
    }

    fn press(&mut self, cx: Context, hit: Hit) {
        if self.busy && !matches!(hit, Hit::Tab(_) | Hit::Theme(_) | Hit::Author | Hit::Project | Hit::Launcher) {
            return;
        }
        if !matches!(hit, Hit::Yes) {
            self.asking = false; // it must be asked again for what is ticked then
        }
        match hit {
            Hit::Tab(tab) => (self.tab, self.hot) = (tab, None),
            Hit::Again => self.look(cx),
            Hit::Row(at) => {
                if let Some(row) = self.rows.as_mut().and_then(|r| r.get_mut(at)) {
                    row.ticked = !row.ticked && !row.locked;
                }
            }
            Hit::All(kind) => {
                let of = |r: &&mut Row| r.item.kind == kind && !r.locked;
                let rows = self.rows.iter_mut().flatten();
                let mut rows: Vec<&mut Row> = rows.filter(of).collect();
                let on = !rows.iter().all(|r| r.ticked);
                rows.iter_mut().for_each(|r| r.ticked = on);
            }
            Hit::Sure => {
                for row in self.rows.iter_mut().flatten() {
                    row.ticked = row.item.sure && !row.locked;
                }
            }
            Hit::Remove => self.asking = !self.ticked().is_empty(),
            Hit::No => {}
            Hit::Yes => {
                let (items, window) = (self.ticked(), cx.hwnd.0 as isize);
                if std::mem::take(&mut self.asking) && !items.is_empty() {
                    self.busy = true;
                    cx.poster.run(move || {
                        let roots: Vec<PathBuf> = scan::roots().into_iter().map(|r| r.0).collect();
                        Message::Done(clean::clean(window, &items, &roots))
                    });
                }
            }
            Hit::Administrator => {
                cx.later(|hwnd| {
                    if shell::restart_elevated(hwnd, "") {
                        window::leave(); // the other window has taken over
                    }
                });
            }
            Hit::PutBack(file) => {
                self.busy = true;
                cx.poster.run(move || Message::PutBack(hive::load(&file).map_err(|e| e.to_string())));
            }
            Hit::Forget(file) => cx.poster.run(move || {
                shell::recycle(Default::default(), &[file]);
                Message::Kept(clean::kept())
            }),
            Hit::ShowIgnored => {
                registry::delete_value(KEY, IGNORED);
                self.tab = Tab::Found;
                self.look(cx);
            }
            Hit::Theme(choice) => cx.later(move |_| choice.save()),
            Hit::Author => shell::open(update::AUTHOR),
            Hit::Project => shell::open(update::PROJECT),
            Hit::Launcher => apps::open_launcher(),
        }
        cx.redraw();
    }

    fn menu(&self, cx: Context) {
        let Some(Hit::Row(at)) = self.hot else { return };
        let Some(row) = self.rows().get(at) else { return };
        let show = if matches!(row.item.what, What::Path(_)) { "Show in its folder" } else { "Show in Fast Registry" };
        let there = matches!(row.item.what, What::Path(_)) || apps::REGISTRY.path().is_some();
        let items = vec![
            Entry::new(show, Command::Show).symbol("\u{E838}").when(there),
            Entry::new("Copy the place", Command::Copy).symbol("\u{E8C8}"),
            Entry::line(),
            Entry::new("Never show this again", Command::Ignore).symbol("\u{ED1A}"),
        ];
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(command) = window::menu(hwnd, items) {
                poster.post(Message::Chose(command, at));
            }
        });
    }

    fn chose(&mut self, cx: Context, command: Command, at: usize) {
        let Some(item) = self.rows().get(at).map(|r| r.item.clone()) else { return };
        match (command, &item.what) {
            (Command::Show, What::Path(path)) => {
                let path = path.clone();
                std::thread::spawn(move || shell::show_in_folder(&path));
            }
            (Command::Show, What::Key(place) | What::Value(place, _)) => {
                apps::REGISTRY.start([place.to_string()]);
            }
            (Command::Copy, What::Path(path)) => shell::copy_text(&path.to_string_lossy()),
            (Command::Copy, What::Key(place) | What::Value(place, _)) => shell::copy_text(&place.to_string()),
            (Command::Ignore, _) => {
                let mut all: Vec<String> = ignored().into_iter().chain([item.place()]).collect();
                all.sort();
                registry::write_text(KEY, IGNORED, &all.join("\n"));
                if let Some(rows) = &mut self.rows {
                    rows.remove(at);
                }
                self.notify(cx, format!("{} is not shown any more. The settings bring it back.", item.name));
            }
        }
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Found(rows) => self.rows = Some(rows),
            Message::Done(done) => {
                self.busy = false;
                if let Some(rows) = &mut self.rows {
                    rows.retain(|r| !done.gone.contains(&r.item.what));
                    rows.iter_mut().for_each(|r| r.ticked = false);
                }
                let gone = match done.gone.len() {
                    0 => "Nothing was removed.".to_string(),
                    n => format!("{} removed.", text::plural(n as u64, "leftover")),
                };
                let failed = match &done.failed[..] {
                    [] => String::new(),
                    [(name, why)] => format!(" {name}: {why}"),
                    [(name, why), rest @ ..] => format!(" {name}: {why} And {} more stayed.", rest.len()),
                };
                self.notify(cx, gone + &failed);
                cx.poster.run(|| Message::Kept(clean::kept()));
            }
            Message::Kept(kept) => self.kept = kept,
            Message::PutBack(result) => {
                self.busy = false;
                match result {
                    Ok(()) => self.notify(cx, "It is in the registry again.".into()),
                    Err(e) => self.notify(cx, e),
                }
                self.look(cx);
            }
            Message::Chose(command, at) => self.chose(cx, command, at),
            Message::Update(update::State::Available(version)) => {
                self.notify(cx, format!("Version {version} is available"));
                self.notice.as_mut().unwrap().1 = true;
            }
            Message::Update(_) => {}
        }
        cx.redraw();
    }

    fn key(&mut self, cx: Context, key: Key) {
        match key.code {
            VK_TAB if key.ctrl => {
                let tabs = [Tab::Found, Tab::Kept, Tab::Settings, Tab::About];
                let at = tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
                self.press(cx, Hit::Tab(tabs[(at + if key.shift { 3 } else { 1 }) % 4]));
            }
            VK_TAB => self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift),
            VK_ESCAPE if self.asking => self.asking = false,
            VK_F5 => self.press(cx, Hit::Again),
            VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT | VK_HOME | VK_END => {
                let last = self.shown().len().saturating_sub(self.fit);
                self.scroll = match key.code {
                    VK_UP => self.scroll.saturating_sub(1),
                    VK_DOWN => self.scroll + 1,
                    VK_PRIOR => self.scroll.saturating_sub(self.fit),
                    VK_NEXT => self.scroll + self.fit,
                    VK_HOME => 0,
                    _ => last,
                }
                .min(last);
            }
            VK_RETURN | VK_SPACE => {
                if let Some(hit) = self.hot.clone() {
                    self.press(cx, hit);
                }
            }
            _ => return,
        }
        cx.redraw();
    }

    // ---- drawing ----

    fn paint_found(&mut self, c: &Canvas, p: &mut Page<Hit>) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        // wider than the other pages: names and reasons are long
        p.left = 196.0 * d + 24.0 * d;
        p.right = c.width - 24.0 * d;
        let y = p.y;
        p.title("Leftovers")?;
        let list = rect(p.left, p.y, p.right, c.height - 92.0 * d);
        let Some(rows) = &self.rows else {
            c.round_box(list, 12.0, t.surface, 1.0);
            return c.message(list, "Looking…", "At the apps there are, and at what belongs to none of them.");
        };
        let mut x = p.right - p.button_width("Tick the sure ones")? - p.button_width("Look again")? - 20.0 * d;
        if !rows.is_empty() {
            x = p.button("Tick the sure ones", x, y - 4.0 * d, false, Hit::Sure)?;
        }
        p.button("Look again", x, y - 4.0 * d, false, Hit::Again)?;
        c.round_box(list, 12.0, t.surface, 1.0);
        if rows.is_empty() {
            return c.message(list, "All clean", "Nothing on this PC looks like it was left behind.");
        }
        let shown = self.shown();
        self.fit = ((list.bottom - list.top - 8.0 * d) / (ROW * d)) as usize;
        self.scroll = self.scroll.min(shown.len().saturating_sub(self.fit));
        let mut y = list.top + 4.0 * d;
        for line in shown.iter().skip(self.scroll).take(self.fit) {
            let area = rect(list.left + 6.0 * d, y, list.right - 14.0 * d, y + ROW * d);
            match line {
                Shown::Head(kind) => self.paint_head(c, p, *kind, area)?,
                Shown::Row(at) => self.paint_row(c, p, *at, area)?,
            }
            y += ROW * d;
        }
        let most = shown.len().saturating_sub(self.fit).max(1) as f32;
        let part = self.fit as f32 / shown.len() as f32;
        self.line.draw(c, list, list.right - 7.0 * d, part, self.scroll as f32 / most, t.dim);
        self.paint_foot(c, p, list.bottom)
    }

    fn paint_head(&self, c: &Canvas, p: &mut Page<Hit>, kind: Kind, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let of = || self.rows().iter().filter(|r| r.item.kind == kind);
        let size: u64 = of().filter_map(|r| r.item.size).sum();
        let words = rect(area.left + 10.0 * d, area.top + 16.0 * d, area.right - 10.0 * d, area.bottom - 6.0 * d);
        c.line_in(kind.title(), words, 14.0, true, Align::Left, t.text)?;
        let all = if of().all(|r| r.ticked || r.locked) { "None" } else { "All" };
        let button = rect(words.right - 54.0 * d, words.top, words.right, words.bottom);
        if of().any(|r| !r.locked) {
            let hot = c.fade("all", button, p.is_hot(&Hit::All(kind)));
            c.round_box(button, 7.0, t.raised, 0.6 + 0.4 * hot);
            c.line_in(all, button, 12.0, true, Align::Centre, t.text)?;
            p.spots.push((button, Hit::All(kind)));
        }
        let count = of().count().to_string();
        let sum = if size > 0 { format!("{count} · {}", text::size(size)) } else { count };
        c.line_in(
            &sum,
            rect(words.left, words.top, button.left - 12.0 * d, words.bottom),
            12.0,
            false,
            Align::Right,
            t.dim,
        )
    }

    fn paint_row(&self, c: &Canvas, p: &mut Page<Hit>, at: usize, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let (row, hit) = (&self.rows()[at], Hit::Row(at));
        c.round_box(area, 8.0, t.raised, c.fade(("row", at), area, p.is_hot(&hit)));
        let (left, middle) = (area.left + 12.0 * d, (area.top + area.bottom) / 2.0);
        let tick = rect(left, middle - 9.0 * d, left + 18.0 * d, middle + 9.0 * d);
        if row.locked {
            c.symbol("\u{EA18}", tick, 15.0, t.dim)?;
        } else if row.ticked {
            c.round_box(tick, 5.0, t.accent, 1.0);
            c.symbol("\u{E73E}", tick, 11.0, t.on_accent)?;
        } else {
            c.ring(tick, 5.0, t.dim, 0.7);
        }
        let (first, last) = (tick.right + 14.0 * d, area.right - 12.0 * d);
        let size = row.item.size.map(text::size).unwrap_or_default();
        let sure = if row.item.sure { "sure" } else { "maybe" };
        let end = last - c.measure(&size, 12.0, false)?.max(56.0 * d) - 12.0 * d;
        c.line_in(&size, rect(end, area.top, last, area.bottom), 12.0, false, Align::Right, t.dim)?;
        let top = rect(first, area.top + 5.0 * d, end - 60.0 * d, area.top + 26.0 * d);
        let ink = if row.locked { t.dim } else { t.text };
        c.line_in(&row.item.name, top, 13.0, true, Align::Left, ink)?;
        let badge = rect(end - 54.0 * d, top.top, end - 6.0 * d, top.bottom);
        c.line_in(sure, badge, 11.0, true, Align::Right, if row.item.sure { t.good } else { t.dim })?;
        let below = rect(first, top.bottom - 1.0 * d, end - 6.0 * d, area.bottom - 4.0 * d);
        c.line_in(&row.item.why, below, 12.0, false, Align::Left, t.dim)?;
        p.spots.push((area, hit));
        Ok(())
    }

    /// Below the list: what is ticked, and what happens with it. Above that the place of the line under the mouse.
    fn paint_foot(&self, c: &Canvas, p: &mut Page<Hit>, top: f32) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let line = |y: f32, right: f32| rect(p.left + 4.0 * d, top + y * d, right, top + (y + 20.0) * d);
        if let Some(Hit::Row(at)) = self.hot
            && let Some(row) = self.rows().get(at)
        {
            c.line_in(&row.item.place(), line(6.0, p.right), 12.0, false, Align::Left, t.dim)?;
        }
        let (ticked, buttons) = (self.ticked(), top + 34.0 * d);
        let words = line(41.0, p.right);
        if self.busy {
            return c.line_in("Working…", words, 13.0, false, Align::Left, t.dim);
        }
        if self.asking {
            let paths = ticked.iter().filter(|i| matches!(i.what, What::Path(_))).count() as u64;
            let keys = ticked.len() as u64 - paths;
            let mut parts = Vec::new();
            if paths > 0 {
                parts.push(format!(
                    "{} to the recycle bin",
                    if paths == 1 { "1 file or folder".into() } else { format!("{paths} files or folders") }
                ));
            }
            if keys > 0 {
                parts.push(format!("{} out of the registry, with a copy to put back", text::count(keys)));
            }
            let x = p.right - p.button_width("Yes, remove")? - p.button_width("No")? - 20.0 * d;
            let question = rect(words.left, words.top, x - 10.0 * d, words.bottom);
            c.line_in(&format!("{}?", parts.join(", ")), question, 13.0, true, Align::Left, t.text)?;
            let x = p.button("Yes, remove", x, buttons, true, Hit::Yes)?;
            p.button("No", x, buttons, false, Hit::No)?;
            return Ok(());
        }
        let mut right = p.right;
        if !ticked.is_empty() {
            let size: u64 = ticked.iter().filter_map(|i| i.size).sum();
            let more = if size > 0 { format!(" ({})", text::size(size)) } else { String::new() };
            let label = format!("Remove {}{more}", ticked.len());
            right -= p.button_width(&label)?;
            p.button(&label, right, buttons, true, Hit::Remove)?;
            right -= 10.0 * d;
        }
        let locked = self.rows().iter().filter(|r| r.locked).count();
        if locked > 0 && !self.elevated {
            right -= p.button_width("Restart as administrator")?;
            p.button("Restart as administrator", right, buttons, false, Hit::Administrator)?;
            right -= 10.0 * d;
        }
        let hint = if locked > 0 && !self.elevated {
            format!("{locked} of them need an administrator")
        } else {
            "Tick what you know is gone. In doubt, leave it.".into()
        };
        c.line_in(&hint, rect(words.left, words.top, right, words.bottom), 12.0, false, Align::Left, t.dim)
    }

    fn paint_kept(&self, p: &mut Page<Hit>) -> Result<()> {
        p.title("Put back")?;
        p.card("Files and folders", "They are in the recycle bin, until you empty it. Restore them there.", 0.0)?;
        if self.kept.is_empty() {
            p.card("Registry", "Nothing was taken out of it yet. What is, will be listed here.", 0.0)?;
        }
        let room = ((p.canvas.height - p.y) / (90.0 * p.canvas.dpi)) as usize;
        for file in self.kept.iter().take(room.max(1)) {
            let name = file.file_stem().unwrap_or_default().to_string_lossy().replace('.', ":");
            let buttons =
                [("Put back", true, Hit::PutBack(file.clone())), ("Delete the copy", false, Hit::Forget(file.clone()))];
            p.card_buttons(&format!("Registry, {name}"), "What was taken out of the registry then.", &buttons)?;
        }
        Ok(())
    }

    fn paint_settings(&self, p: &mut Page<Hit>) -> Result<()> {
        p.title("Settings")?;
        p.theme(Hit::Theme)?;
        let count = ignored().len() as u64;
        if count > 0 {
            let words = format!("{} you didn’t want to see again.", text::plural(count, "leftover"));
            p.card_buttons("Hidden", &words, &[("Show them", false, Hit::ShowIgnored)])?;
        }
        p.card(
            "Sure and maybe",
            "Sure: it names a program that is gone, on a disk that is there. Maybe: no installed app has this name, and \
             nothing in it changed for three months. That can still be something you need, such as a game’s saved games or the \
             settings of a program that was never installed.",
            0.0,
        )?;
        p.card(
            "It never does more than you tick",
            "Files go to the recycle bin. What is taken out of the registry is saved first, and “Put back” brings it back. \
             What belongs to Windows and to drivers is not shown at all.",
            0.0,
        )?;
        Ok(())
    }

    fn scroll_to(&mut self, cx: Context, part: f32) {
        self.scroll = (part * self.shown().len().saturating_sub(self.fit) as f32).round() as usize;
        cx.redraw();
    }
}

impl App for Leftovers {
    type Message = Message;

    fn draw(&mut self, c: &Canvas) -> Result<()> {
        self.notice_area = c.notice_box();
        let tabs = [
            (Tab::Found, "\u{E74D}", "Leftovers"),
            (Tab::Kept, "\u{E7A7}", "Put back"),
            (Tab::Settings, "\u{E713}", "Settings"),
            (Tab::About, "\u{EB52}", "About"),
        ];
        let tabs =
            tabs.map(|(tab, symbol, name)| TabItem { symbol, name, open: tab == self.tab, action: Hit::Tab(tab) });
        let mut p = Page::new(c, "Leftovers", &tabs, self.hot.clone(), TITLE * c.dpi, Hit::Author)?;
        match self.tab {
            Tab::Found => self.paint_found(c, &mut p)?,
            Tab::Kept => self.paint_kept(&mut p)?,
            Tab::Settings => self.paint_settings(&mut p)?,
            Tab::About => p.about(
                "Fast Leftovers",
                "What apps forgot to take with them",
                "windows-rs",
                self.icon.as_ref(),
                [Hit::Author, Hit::Project, Hit::Launcher],
            )?,
        }
        if self.tab != Tab::Found {
            self.line.hide();
        }
        self.spots = p.spots;
        match &self.notice {
            Some((words, _)) => c.notice(words),
            None => Ok(()),
        }
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        match event {
            Event::Message(message) => self.receive(cx, message),
            Event::Key(key) => self.key(cx, key),
            Event::Move(x, y) => {
                if let Some(at) = self.line.drag(y) {
                    return self.scroll_to(cx, at);
                }
                let line = self.line.point(x, y);
                let hot = page::hit(&self.spots, x, y);
                if hot != self.hot || line {
                    self.hot = hot;
                    cx.redraw();
                }
            }
            Event::Up { button: Button::Left, .. } if self.line.let_go() => {
                cx.release();
                cx.redraw();
            }
            Event::Lost => drop(self.line.let_go()),
            Event::Leave => {
                self.line.point(-1.0, -1.0);
                self.hot = None;
                cx.redraw();
            }
            Event::Down { button: Button::Left, x, y, .. } => {
                if self.notice.as_ref().is_some_and(|n| n.1) && inside(&self.notice_area, x, y) {
                    self.notice = None;
                    return apps::open_launcher();
                }
                if let Some(at) = self.line.grab(x, y) {
                    cx.capture();
                    return self.scroll_to(cx, at);
                }
                if let Some(hit) = page::hit(&self.spots, x, y) {
                    self.press(cx, hit);
                }
            }
            Event::Up { button: Button::Right, x, y } => {
                self.hot = page::hit(&self.spots, x, y);
                self.menu(cx);
            }
            Event::Wheel { by, .. } if self.tab == Tab::Found => {
                self.scroll = self.wheel.scroll(by, self.scroll, self.shown().len(), self.fit);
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
    let options = Options { name: "Fast Leftovers", key: KEY, size: (1100, 760), smallest: (820, 520), video: false };
    window::run(options, Leftovers::new)
}
