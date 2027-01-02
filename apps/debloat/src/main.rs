//! Fast Debloat: turns off what Windows does for others, removes apps nobody asked for, and what uninstalled ones left
//! behind. `tweaks.rs` is the list of switches, `engine.rs` turns them, and `facts.rs` knows what this PC has and uses.
//! `store.rs` knows the apps from the store, `programs.rs` has the others removed by their own uninstallers,
//! `whole.rs` removes Edge and OneDrive, `scan.rs` finds leftovers and `clean.rs` takes them away.
//! `wizard.rs` asks step by step what of all this is needed, `classic.rs` and `winget.rs` belong to it. This file is the window. Nothing is ticked before the user
//! does it, and all of it can be put back.
#![windows_subsystem = "windows"]

mod classic;
mod clean;
mod engine;
mod facts;
mod programs;
mod scan;
mod store;
mod tweaks;
mod whole;
mod winget;
mod wizard;

use std::collections::HashSet;
use std::path::PathBuf;

use fast_common::canvas::{Align, CARD, Canvas, Image, Rect, inside, rect};
use fast_common::hive;
use fast_common::page::{self, Page, Spot, TabItem, WIDE};
use fast_common::scroll::{Line, Wheel};
use fast_common::text::{Edited, Field};
use fast_common::theme::Choice;
use fast_common::window::{self, App, Button, Cx, Event, Item as Entry, Key, Options, TITLE};
use fast_common::{apps, registry, shell, text, update};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

use scan::{Item, What};
use tweaks::Tweak;
use wizard::Wizard;

pub const KEY: &str = "Software\\Akulav\\Fast Debloat";
/// What the user doesn't want to see again.
const IGNORED: &str = "Ignored";
const NOTICE: usize = 1;
const ROW: f32 = 50.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tab {
    Tweaks,
    Apps,
    Found,
    Kept,
    Settings,
    About,
    Steps,
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Tab(Tab),
    Again,
    Row(usize),
    /// All of a kind, on or off.
    All(&'static str),
    /// A group is opened, or closed.
    Fold(&'static str),
    Search,
    Advised,
    Remove,
    Yes,
    No,
    Administrator,
    Undo(&'static str),
    UndoAll,
    BringBack(String),
    ForgetApp(String),
    /// One page of the questions further, or back, or right to a topic.
    Next,
    Back,
    Topic(usize),
    /// The number of a question, and that of the answer.
    Answer(usize, usize),
    Carry,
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
    /// A command of the search field's menu.
    Edit(VIRTUAL_KEY),
    Rows(usize, Vec<Row>),
    /// What became of it, in words.
    Done(usize, String),
    Kept(Kept),
    Facts(wizard::Facts),
    Carried(wizard::Told),
    PutBack(std::result::Result<(), String>),
    Chose(Command, Box<Item>),
    Update(update::State),
}

/// Everything that can be put back.
#[derive(Default)]
struct Kept {
    tweaks: Vec<&'static Tweak>,
    apps: Vec<(String, String)>,
    files: Vec<PathBuf>,
}

fn kept() -> Message {
    Message::Kept(Kept { tweaks: engine::made(), apps: store::removed(), files: clean::kept() })
}

type Context<'a> = &'a Cx<Message>;

/// What a line in one of the lists stands for.
#[derive(Clone)]
enum Subject {
    Tweak(&'static Tweak),
    App(store::App),
    Program(programs::Program),
    /// Edge or OneDrive, with everything they leave.
    Whole(whole::Found),
    Left(Item),
}

#[derive(Clone, Copy, PartialEq)]
enum Lock {
    Free,
    /// Only an administrator can change it, and we have none's rights.
    Administrator,
    /// It is as it should be already.
    Done,
    /// The PC needs it right now.
    Used,
}

struct Row {
    subject: Subject,
    group: &'static str,
    name: String,
    why: String,
    /// Ticked by the button for what is advised.
    advised: bool,
    size: Option<u64>,
    ticked: bool,
    lock: Lock,
}

impl Row {
    /// Is this word, in small letters, in what it says? Or in what exactly it changes.
    fn has(&self, word: &str) -> bool {
        let exactly = || matches!(self.subject, Subject::Tweak(t) if t.exactly().to_lowercase().contains(word));
        [&*self.name, &self.why, self.group].iter().any(|t| t.to_lowercase().contains(word)) || exactly()
    }
}

/// What the list shows, line by line.
#[derive(Clone, Copy)]
enum Shown {
    Head(&'static str),
    Row(usize),
}

/// One of the three lists.
#[derive(Default)]
struct List {
    /// None while it looks.
    rows: Option<Vec<Row>>,
    scroll: usize,
    /// The groups of which only the heading is shown.
    closed: HashSet<&'static str>,
}

struct Debloat {
    tab: Tab,
    /// For the first three tabs.
    lists: [List; 3],
    /// Shows only what fits, in all groups.
    search: Field,
    wizard: Wizard,
    busy: bool,
    asking: bool,
    kept: Kept,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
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

/// Fills one of the lists. This may take a while.
fn find(list: usize) -> Message {
    let rows = match list {
        0 => find_tweaks(),
        1 => {
            let row = |app: store::App| Row {
                group: app.group,
                name: app.name.clone(),
                why: app.why.clone(),
                advised: app.advised,
                size: None,
                ticked: false,
                lock: Lock::Free,
                subject: Subject::App(app),
            };
            let installed = |program: programs::Program| Row {
                group: programs::GROUP,
                name: program.name.clone(),
                why: program.words(),
                advised: false,
                size: program.size,
                ticked: false,
                lock: Lock::Free,
                subject: Subject::Program(program),
            };
            let mut rows: Vec<Row> = programs::list().into_iter().map(installed).collect();
            rows.extend(whole::list().into_iter().map(whole_row));
            rows.extend(store::list().into_iter().map(row));
            rows
        }
        _ => find_leftovers(),
    };
    Message::Rows(list, rows)
}

fn whole_row(found: whole::Found) -> Row {
    Row {
        group: whole::GROUP,
        name: found.program.name().into(),
        why: found.words(),
        // nobody misses what is left of something that is gone
        advised: !found.installed,
        size: (found.size > 0).then_some(found.size),
        ticked: false,
        lock: Lock::Free,
        subject: Subject::Whole(found),
    }
}

fn find_tweaks() -> Vec<Row> {
    let facts = facts::look();
    let row = |tweak: &'static Tweak| {
        let (state, here) = (engine::state(tweak), facts::here(tweak.id, &facts));
        (state != engine::State::Missing && !here.pointless).then(|| Row {
            subject: Subject::Tweak(tweak),
            group: tweak.group,
            name: tweak.title.into(),
            why: here.now.map_or_else(|| tweak.what.into(), |now| format!("{now} {}", tweak.what)),
            advised: here.advised.unwrap_or(tweak.advice == tweaks::Advice::Yes) && !here.used,
            size: None,
            ticked: false,
            lock: match state {
                engine::State::Done => Lock::Done,
                _ if here.used => Lock::Used,
                _ => Lock::Free,
            },
        })
    };
    let mut rows: Vec<Row> = tweaks::ALL.iter().filter_map(row).collect();
    // what is done already stands at the end of its group
    let group = |r: &Row| tweaks::GROUPS.iter().position(|g| *g == r.group);
    rows.sort_by_key(|r| (group(r), r.lock == Lock::Done, !r.advised));
    rows
}

fn find_leftovers() -> Vec<Row> {
    let ignored = ignored();
    let locked = |item: &Item| match &item.what {
        What::Path(_) => false, // Windows asks by itself
        What::Key(place) => !hive::can_change(place) || place.parent().is_none_or(|p| !hive::can_change(&p)),
        What::Value(place, _) => !hive::can_change(place),
    };
    let mut found: Vec<Item> =
        scan::scan(&programs::traces()).into_iter().filter(|i| !ignored.contains(&i.place())).collect();
    found.sort_by_key(|i| i.kind);
    let row = |item: Item| Row {
        group: item.kind.title(),
        name: item.name.clone(),
        why: item.why.clone(),
        advised: item.sure,
        size: item.size,
        ticked: false,
        lock: if locked(&item) { Lock::Administrator } else { Lock::Free },
        subject: Subject::Left(item),
    };
    found.into_iter().map(row).collect()
}

/// Does what was ticked, and says how it went: if all of it worked, and in words.
fn carry_out(window: isize, subjects: Vec<Subject>) -> (bool, String) {
    let (mut tweaks, mut apps, mut items) = (Vec::new(), Vec::new(), Vec::new());
    let (mut programs, mut installed) = (Vec::new(), Vec::new());
    for subject in subjects {
        match subject {
            Subject::Tweak(tweak) => tweaks.push(tweak),
            Subject::App(app) => apps.push(app),
            Subject::Program(program) => installed.push(program),
            Subject::Whole(found) => programs.push(found.program),
            Subject::Left(item) => items.push(item),
        }
    }
    if !tweaks.is_empty() {
        let done = engine::change(&tweaks, true);
        return (done.stayed.is_empty(), told(&done, "turned off"));
    }
    let mut failed = Vec::new();
    let of_apps = !apps.is_empty() || !programs.is_empty() || !installed.is_empty();
    let gone = if of_apps {
        for program in &programs {
            if let Err(why) = whole::remove(window, *program) {
                failed.push((program.name().into(), why));
            }
        }
        for app in &apps {
            if let Err(why) = store::remove(app) {
                failed.push((app.name.clone(), why));
            }
        }
        for program in &installed {
            if let Err(why) = programs::remove(window, program) {
                failed.push((program.name.clone(), why));
            }
        }
        programs.len() + apps.len() + installed.len() - failed.len()
    } else {
        let roots: Vec<PathBuf> = scan::roots().into_iter().map(|r| r.0).collect();
        let done = clean::clean(window, &items, &roots);
        failed = done.failed;
        done.gone.len()
    };
    let what = if of_apps { "app" } else { "leftover" };
    let gone = match gone {
        0 => "Nothing was removed.".to_string(),
        n => format!("{} removed.", text::plural(n as u64, what)),
    };
    let fine = failed.is_empty();
    let failed = match &failed[..] {
        [] => String::new(),
        [(name, why)] => format!(" {name}: {why}"),
        [(name, why), rest @ ..] => format!(" {name}: {why} And {} more stayed.", rest.len()),
    };
    (fine, gone + &failed)
}

fn told(done: &engine::Done, what: &str) -> String {
    let count = match done.changed {
        0 => "Nothing was changed.".to_string(),
        1 => format!("1 thing {what}."),
        n => format!("{n} things {what}."),
    };
    let more = match (&done.stayed[..], done.refused, done.sign_in) {
        (stayed, true, _) => format!(" {} need an administrator, and Windows got no permission.", stayed.len()),
        ([one], ..) => format!(" “{one}” could not be changed."),
        ([one, rest @ ..], ..) => format!(" “{one}” and {} more could not be changed.", rest.len()),
        (_, _, true) => " Some of it shows once you sign in again.".into(),
        _ => String::new(),
    };
    count + &more
}

impl Debloat {
    fn new(cx: Context, canvas: &Canvas) -> Self {
        for list in 0..3 {
            cx.poster.run(move || find(list));
        }
        cx.poster.run(kept);
        cx.poster.run(|| Message::Facts(wizard::look()));
        cx.poster.run(|| Message::Update(update::soon()));
        Debloat {
            tab: Tab::Steps,
            lists: [List { closed: tweaks::GROUPS.into(), ..List::default() }, List::default(), List::default()],
            search: Field::default(),
            wizard: Wizard::default(),
            busy: false,
            asking: false,
            kept: Kept::default(),
            spots: Vec::new(),
            hot: None,
            fit: 0,
            wheel: Wheel::default(),
            line: Line::default(),
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-debloat.ico")),
            notice: None,
            notice_area: canvas.notice_box(),
            elevated: shell::elevated(),
        }
    }

    /// Which of the lists is open. On the other pages none is shown.
    fn list(&self) -> usize {
        (self.tab as usize).min(2)
    }

    fn rows(&self) -> &[Row] {
        self.lists[self.list()].rows.as_deref().unwrap_or_default()
    }

    fn rows_mut(&mut self) -> impl Iterator<Item = &mut Row> {
        self.lists[self.list()].rows.iter_mut().flatten()
    }

    /// The lines of the list: a heading for each group there is, and what belongs to it.
    fn shown(&self) -> Vec<Shown> {
        let (mut shown, mut last) = (Vec::new(), "");
        let words = self.search.text().trim().to_lowercase();
        let fits = |r: &Row| words.split_whitespace().all(|w| r.has(w));
        for (at, row) in self.rows().iter().enumerate().filter(|(_, r)| fits(r)) {
            if row.group != last {
                last = row.group;
                shown.push(Shown::Head(last));
            }
            if !words.is_empty() || !self.is_closed(last) {
                shown.push(Shown::Row(at));
            }
        }
        shown
    }

    fn is_closed(&self, group: &str) -> bool {
        self.search.text().trim().is_empty() && self.lists[self.list()].closed.contains(group)
    }

    /// Something else is searched for.
    fn typed(&mut self, cx: Context) {
        let list = self.list();
        (self.lists[list].scroll, self.asking) = (0, false);
        cx.redraw();
    }

    fn ticked(&self) -> Vec<&Row> {
        self.rows().iter().filter(|r| r.ticked && r.lock == Lock::Free).collect()
    }

    fn look(&mut self, cx: Context) {
        let list = self.list();
        (self.lists[list].rows, self.lists[list].scroll) = (None, 0);
        self.asking = false;
        cx.poster.run(move || find(list));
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
            Hit::Tab(tab) => {
                (self.tab, self.hot) = (tab, None);
                self.search = Field::default();
            }
            Hit::Search => {}
            Hit::Fold(group) => {
                let list = self.list();
                let closed = &mut self.lists[list].closed;
                if !closed.remove(group) {
                    closed.insert(group);
                }
            }
            Hit::Again => self.look(cx),
            Hit::Row(at) => {
                if let Some(row) = self.rows_mut().nth(at) {
                    row.ticked = !row.ticked && row.lock == Lock::Free;
                }
            }
            Hit::All(group) => {
                // only what can be seen: nothing is ticked that the search hides
                let words = self.search.text().trim().to_lowercase();
                let fits = |r: &Row| words.split_whitespace().all(|w| r.has(w));
                let of = |r: &&mut Row| r.group == group && r.lock == Lock::Free && fits(r);
                let mut rows: Vec<&mut Row> = self.rows_mut().filter(of).collect();
                let on = !rows.iter().all(|r| r.ticked);
                rows.iter_mut().for_each(|r| r.ticked = on);
            }
            Hit::Advised => self.rows_mut().for_each(|r| r.ticked = r.advised && r.lock == Lock::Free),
            Hit::Remove => self.asking = !self.ticked().is_empty(),
            Hit::No => {}
            Hit::Yes => {
                let subjects: Vec<Subject> = self.ticked().iter().map(|r| r.subject.clone()).collect();
                let (list, window) = (self.list(), cx.hwnd.0 as isize);
                if std::mem::take(&mut self.asking) && !subjects.is_empty() {
                    self.busy = true;
                    cx.poster.run(move || Message::Done(list, carry_out(window, subjects).1));
                }
            }
            Hit::Undo(id) => self.undo(cx, tweaks::find(id).into_iter().collect()),
            Hit::UndoAll => self.undo(cx, self.kept.tweaks.clone()),
            Hit::BringBack(family) => {
                self.busy = true;
                cx.poster.run(move || {
                    if let Some(done) = wizard::bring_back(&family) {
                        return Message::Done(1, done.err().unwrap_or("It is here again.".into()));
                    }
                    let words = if store::bring_back(&family) {
                        "It is here again."
                    } else {
                        "Windows no longer has it. Its page opens: get it there."
                    };
                    Message::Done(1, words.into())
                });
            }
            Hit::ForgetApp(family) => cx.poster.run(move || {
                store::forget(&family);
                kept()
            }),
            Hit::Next => self.wizard.next(),
            Hit::Back => self.wizard.back(),
            Hit::Topic(topic) => self.wizard.open(topic),
            Hit::Answer(question, answer) => self.wizard.say(question, answer),
            Hit::Carry => {
                if let Some(work) = self.wizard.work(cx.hwnd.0 as isize) {
                    self.busy = true;
                    cx.poster.run(move || Message::Carried(work()));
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
                kept()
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

    fn prepare(&mut self) {
        let [windows, apps, _] = &self.lists;
        self.wizard.prepare(windows.rows.as_deref(), apps.rows.as_deref());
    }

    /// Can the page be left with the arrow?
    fn is_inside(&self) -> bool {
        self.tab == Tab::Steps && !self.busy && self.wizard.can_go_back()
    }

    fn undo(&mut self, cx: Context, tweaks: Vec<&'static Tweak>) {
        if !tweaks.is_empty() {
            self.busy = true;
            cx.poster.run(move || Message::Done(0, told(&engine::change(&tweaks, false), "put back")));
        }
    }

    /// The search field and leftovers have one.
    fn menu(&self, cx: Context) {
        if self.hot == Some(Hit::Search) {
            let (items, poster) = (self.search.menu(Message::Edit), cx.poster.clone());
            return cx.later(move |hwnd| {
                if let Some(message) = window::menu(hwnd, items) {
                    poster.post(message);
                }
            });
        }
        let Some(Hit::Row(at)) = self.hot else { return };
        let Some(Row { subject: Subject::Left(item), .. }) = self.rows().get(at) else { return };
        let show = if matches!(item.what, What::Path(_)) { "Show in its folder" } else { "Show in Fast Registry" };
        let there = matches!(item.what, What::Path(_)) || apps::REGISTRY.path().is_some();
        let items = vec![
            Entry::new(show, Command::Show).symbol("\u{E838}").when(there),
            Entry::new("Copy the place", Command::Copy).symbol("\u{E8C8}"),
            Entry::line(),
            Entry::new("Never show this again", Command::Ignore).symbol("\u{ED1A}"),
        ];
        let (item, poster) = (Box::new(item.clone()), cx.poster.clone());
        cx.later(move |hwnd| {
            if let Some(command) = window::menu(hwnd, items) {
                poster.post(Message::Chose(command, item));
            }
        });
    }

    fn chose(&mut self, cx: Context, command: Command, item: Item) {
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
                if let Some(rows) = &mut self.lists[2].rows {
                    rows.retain(|r| !matches!(&r.subject, Subject::Left(i) if i.what == item.what));
                }
                self.notify(cx, format!("{} is not shown any more. The settings bring it back.", item.name));
            }
        }
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Edit(code) => {
                if self.search.edit(code) == Edited::Text {
                    self.typed(cx);
                }
            }
            Message::Rows(list, rows) => {
                self.lists[list].rows = Some(rows);
                self.prepare();
            }
            Message::Facts(facts) => {
                self.wizard.learn(facts);
                self.prepare();
            }
            Message::Carried(told) => {
                self.busy = false;
                self.wizard.finished(told);
                // what is asked next is about what is there then
                for (list, shown) in self.lists.iter_mut().enumerate() {
                    shown.rows = None;
                    cx.poster.run(move || find(list));
                }
                cx.poster.run(kept);
                cx.poster.run(|| Message::Facts(wizard::look()));
            }
            Message::Done(list, words) => {
                self.busy = false;
                self.notify(cx, words);
                // it is looked at again: what is shown is what is there, not what was meant to happen
                cx.poster.run(move || find(list));
                cx.poster.run(kept);
                if list == 1 {
                    // what a program left behind stands at the top there
                    self.lists[2].rows = None;
                    cx.poster.run(|| find(2));
                }
            }
            Message::Kept(kept) => self.kept = kept,
            Message::PutBack(result) => {
                self.busy = false;
                match result {
                    Ok(()) => self.notify(cx, "It is in the registry again.".into()),
                    Err(e) => self.notify(cx, e),
                }
                cx.poster.run(|| find(2));
            }
            Message::Chose(command, item) => self.chose(cx, command, *item),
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
                let tabs = TABS.map(|t| t.0);
                let at = tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
                self.press(cx, Hit::Tab(tabs[(at + if key.shift { tabs.len() - 1 } else { 1 }) % tabs.len()]));
            }
            VK_TAB => self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift),
            VK_ESCAPE if self.asking => self.asking = false,
            VK_ESCAPE if self.is_inside() => self.press(cx, Hit::Back),
            VK_ESCAPE if self.has_list() && !self.search.is_empty() => {
                self.search = Field::default();
                self.typed(cx);
            }
            VK_RIGHT if self.tab == Tab::Steps && !self.busy => self.press(cx, Hit::Next),
            VK_LEFT if self.is_inside() => self.press(cx, Hit::Back),
            VK_RETURN if self.tab == Tab::Steps && self.hot.is_none() => self.press(cx, Hit::Next),
            VK_F5 if self.has_list() => self.press(cx, Hit::Again),
            VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT | VK_HOME | VK_END if self.has_list() && !key.shift => {
                let last = self.shown().len().saturating_sub(self.fit);
                let (fit, list) = (self.fit, self.list());
                let at = self.lists[list].scroll;
                self.lists[list].scroll = match key.code {
                    VK_UP => at.saturating_sub(1),
                    VK_DOWN => at + 1,
                    VK_PRIOR => at.saturating_sub(fit),
                    VK_NEXT => at + fit,
                    VK_HOME => 0,
                    _ => last,
                }
                .min(last);
            }
            VK_RETURN | VK_SPACE if key.code == VK_RETURN || self.search.is_empty() => {
                if let Some(hit) = self.hot.clone() {
                    self.press(cx, hit);
                }
            }
            _ if self.has_list() => {
                if self.search.key(&key) == Edited::Text {
                    self.typed(cx);
                }
            }
            _ => return,
        }
        cx.redraw();
    }

    // ---- drawing ----

    fn has_list(&self) -> bool {
        matches!(self.tab, Tab::Tweaks | Tab::Apps | Tab::Found)
    }

    fn paint_list(&mut self, c: &Canvas, p: &mut Page<Hit>) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        // wider than the other pages: names and reasons are long
        p.left = (WIDE + 12.0) * d;
        p.right = c.width - 16.0 * d;
        let y = p.y;
        let (title, looking, clean, clean_words) = match self.tab {
            Tab::Tweaks => (
                "Windows",
                "At what is turned on in Windows.",
                "Nothing to do",
                "This Windows has nothing that could be turned off here.",
            ),
            Tab::Apps => {
                ("Apps", "At the programs and apps on this PC.", "All clean", "There is no app that could be removed.")
            }
            _ => (
                "Leftovers",
                "At the apps there are, and at what belongs to none of them.",
                "All clean",
                "Nothing on this PC looks like it was left behind.",
            ),
        };
        p.title(title)?;
        let list = rect(p.left, p.y, p.right, c.height - 92.0 * d);
        let Some(rows) = &self.lists[self.list()].rows else {
            c.card(list, CARD);
            return c.message(list, "Looking…", looking);
        };
        let advised = if self.tab == Tab::Found { "Tick the sure ones" } else { "Tick what nobody misses" };
        let mut x = p.right - p.button_width(advised)? - p.button_width("Look again")? - 20.0 * d;
        if rows.iter().any(|r| r.advised && r.lock == Lock::Free) {
            x = p.button(advised, x, y - 4.0 * d, false, Hit::Advised)?;
        } else {
            x += p.button_width(advised)? + 10.0 * d;
        }
        p.button("Look again", x, y - 4.0 * d, false, Hit::Again)?;
        let bar = rect(p.left, p.y, p.right, p.y + 36.0 * d);
        c.field(bar, true);
        c.symbol("\u{E721}", rect(bar.left + 4.0 * d, bar.top, bar.left + 34.0 * d, bar.bottom), 14.0, t.dim)?;
        p.spots.push((bar, Hit::Search));
        let hint = match self.tab {
            Tab::Tweaks => "Find, such as “printer” or “Spooler”",
            _ => "Find",
        };
        let inner = rect(bar.left + 36.0 * d, bar.top, bar.right - 10.0 * d, bar.bottom);
        self.search.draw(c, inner, 14.0, true, hint)?;
        let list = rect(list.left, bar.bottom + 10.0 * d, list.right, list.bottom);
        c.card(list, CARD);
        if rows.is_empty() {
            return c.message(list, clean, clean_words);
        }
        let shown = self.shown();
        if shown.is_empty() {
            return c.message(list, "Nothing found", "No line has these words in it.");
        }
        self.fit = ((list.bottom - list.top - 8.0 * d) / (ROW * d)) as usize;
        let open = self.list();
        let scroll = self.lists[open].scroll.min(shown.len().saturating_sub(self.fit));
        self.lists[open].scroll = scroll;
        let mut y = list.top + 4.0 * d;
        let inner = rect(list.left, list.top + 4.0 * d, list.right, list.bottom - 4.0 * d);
        let (roll, clip) = (c.roll(("list", open), scroll, ROW * d), c.clip(inner));
        let spots = p.spots.len();
        y -= roll.up;
        for line in shown.iter().skip(roll.first).take(self.fit + 1) {
            let area = rect(list.left + 6.0 * d, y, list.right - 14.0 * d, y + ROW * d);
            match line {
                Shown::Head(group) => self.paint_head(c, p, group, area)?,
                Shown::Row(at) => self.paint_row(c, p, *at, area)?,
            }
            y += ROW * d;
        }
        drop(clip);
        page::within(&mut p.spots, spots, inner);
        let most = shown.len().saturating_sub(self.fit).max(1) as f32;
        let part = self.fit as f32 / shown.len() as f32;
        self.line.draw(c, list, list.right - 7.0 * d, part, roll.at / most, t.dim);
        self.paint_foot(c, p, list.bottom)
    }

    fn paint_head(&self, c: &Canvas, p: &mut Page<Hit>, group: &'static str, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let of = || self.rows().iter().filter(|r| r.group == group);
        let size: u64 = of().filter_map(|r| r.size).sum();
        let words = rect(area.left + 38.0 * d, area.top + 11.0 * d, area.right - 10.0 * d, area.bottom - 11.0 * d);
        let line = rect(area.left, area.top + 4.0 * d, area.right, area.bottom - 4.0 * d);
        c.round_box(line, 8.0, t.raised, 0.35 + 0.5 * c.fade(("head", group), line, p.is_hot(&Hit::Fold(group))));
        p.spots.push((line, Hit::Fold(group)));
        let arrow = rect(area.left + 8.0 * d, words.top, area.left + 32.0 * d, words.bottom);
        c.symbol(if self.is_closed(group) { "\u{E76C}" } else { "\u{E70D}" }, arrow, 11.0, t.dim)?;
        c.line_in(group, words, 14.0, true, Align::Left, t.text)?;
        let all = if of().all(|r| r.ticked || r.lock != Lock::Free) { "None" } else { "All" };
        let button = rect(words.right - 54.0 * d, words.top, words.right, words.bottom);
        if of().any(|r| r.lock == Lock::Free) {
            let hot = c.fade("all", button, p.is_hot(&Hit::All(group)));
            c.round_box(button, 7.0, t.raised, 0.6 + 0.4 * hot);
            c.line_in(all, button, 12.0, true, Align::Centre, t.text)?;
            p.spots.push((button, Hit::All(group)));
        }
        let fine = of().filter(|r| r.lock == Lock::Done).count();
        let count = match fine {
            0 => of().count().to_string(),
            n if n == of().count() => "all off already".into(),
            n => format!("{n} of {} off already", of().count()),
        };
        let count = match of().filter(|r| r.ticked && r.lock == Lock::Free).count() {
            0 => count,
            n => format!("{n} ticked · {count}"),
        };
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
        if row.lock != Lock::Free {
            let (symbol, ink) = match row.lock {
                Lock::Done => ("\u{E73E}", t.good),
                Lock::Used => ("\u{E72E}", t.dim),
                _ => ("\u{EA18}", t.dim),
            };
            c.symbol(symbol, tick, 15.0, ink)?;
        } else if row.ticked {
            c.round_box(tick, 5.0, t.accent, 1.0);
            c.symbol("\u{E73E}", tick, 11.0, t.on_accent)?;
        } else {
            c.ring(tick, 5.0, t.dim, 0.7);
        }
        let (first, last) = (tick.right + 14.0 * d, area.right - 12.0 * d);
        let size = row.size.map(text::size).unwrap_or_default();
        let sure = match row.subject {
            _ if row.lock == Lock::Done => "off",
            _ if row.lock == Lock::Used => "in use",
            Subject::Program(_) => "",
            Subject::Left(_) if row.advised => "sure",
            Subject::Left(_) => "maybe",
            Subject::Whole(_) if row.advised => "left over",
            _ if row.advised => "",
            _ => "your call",
        };
        let end = last - if size.is_empty() { 0.0 } else { c.measure(&size, 12.0, false)?.max(56.0 * d) } - 12.0 * d;
        c.line_in(&size, rect(end, area.top, last, area.bottom), 12.0, false, Align::Right, t.dim)?;
        let top = rect(first, area.top + 5.0 * d, end - 70.0 * d, area.top + 26.0 * d);
        let ink = if row.lock != Lock::Free { t.dim } else { t.text };
        c.line_in(&row.name, top, 13.0, true, Align::Left, ink)?;
        let badge = rect(end - 66.0 * d, top.top, end - 6.0 * d, top.bottom);
        c.line_in(sure, badge, 11.0, true, Align::Right, if row.advised { t.good } else { t.dim })?;
        let below = rect(first, top.bottom - 1.0 * d, end - 6.0 * d, area.bottom - 4.0 * d);
        c.line_in(&row.why, below, 12.0, false, Align::Left, t.dim)?;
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
            let place = match &row.subject {
                Subject::Left(item) => item.place(),
                Subject::App(app) => app.family.clone(),
                Subject::Whole(found) if found.program == whole::Program::Edge => {
                    "Windows asks for permission. An update of Windows may bring it back. WebView2 stays: other apps need it."
                        .into()
                }
                Subject::Whole(_) => "Its folders go to the recycle bin, its keys are saved first.".into(),
                Subject::Program(program) => program.command(),
                Subject::Tweak(tweak) => {
                    let all = tweak.parts.iter().any(|p| p.machine());
                    format!("{}: {}", if all { "For everyone on this PC" } else { "Only for you" }, tweak.exactly())
                }
            };
            c.line_in(&place, line(6.0, p.right), 12.0, false, Align::Left, t.dim)?;
        }
        let (ticked, buttons) = (self.ticked(), top + 34.0 * d);
        let words = line(41.0, p.right);
        if self.busy {
            let doing =
                if self.tab == Tab::Apps { "Working… If an uninstaller opens, go through it." } else { "Working…" };
            return c.line_in(doing, words, 13.0, false, Align::Left, t.dim);
        }
        if self.asking {
            let yes = if self.tab == Tab::Tweaks { "Yes, turn off" } else { "Yes, remove" };
            let words_asked = self.question(&ticked);
            let x = p.right - p.button_width(yes)? - p.button_width("No")? - 20.0 * d;
            let question = rect(words.left, words.top, x - 10.0 * d, words.bottom);
            c.line_in(&words_asked, question, 13.0, true, Align::Left, t.text)?;
            let x = p.button(yes, x, buttons, true, Hit::Yes)?;
            p.button("No", x, buttons, false, Hit::No)?;
            return Ok(());
        }
        let mut right = p.right;
        if !ticked.is_empty() {
            let size: u64 = ticked.iter().filter_map(|r| r.size).sum();
            let more = if size > 0 { format!(" ({})", text::size(size)) } else { String::new() };
            let verb = if self.tab == Tab::Tweaks { "Turn off" } else { "Remove" };
            let label = format!("{verb} {}{more}", ticked.len());
            right -= p.button_width(&label)?;
            p.button(&label, right, buttons, true, Hit::Remove)?;
            right -= 10.0 * d;
        }
        let locked = self.rows().iter().filter(|r| r.lock == Lock::Administrator).count();
        if locked > 0 && !self.elevated {
            right -= p.button_width("Restart as administrator")?;
            p.button("Restart as administrator", right, buttons, false, Hit::Administrator)?;
            right -= 10.0 * d;
        }
        let hint = if locked > 0 && !self.elevated {
            format!("{locked} of them need an administrator")
        } else {
            match self.tab {
                Tab::Tweaks => "Tick what you don’t want. All of it can be put back.",
                Tab::Apps => "Tick what you don’t use. What an app kept on this PC goes with it.",
                _ => "Tick what you know is gone. In doubt, leave it.",
            }
            .into()
        };
        c.line_in(&hint, rect(words.left, words.top, right, words.bottom), 12.0, false, Align::Left, t.dim)
    }

    fn question(&self, ticked: &[&Row]) -> String {
        let count = ticked.len() as u64;
        match self.tab {
            Tab::Tweaks => {
                let things = if count == 1 { "this".into() } else { format!("these {count} things") };
                let all = |r: &&Row| matches!(r.subject, Subject::Tweak(t) if t.parts.iter().any(|p| p.machine()));
                let asks = if ticked.iter().any(all) { " Windows asks for permission once." } else { "" };
                format!("Turn {things} off?{asks}")
            }
            Tab::Apps if ticked.iter().any(|r| matches!(&r.subject, Subject::Whole(f) if f.installed)) => {
                let many = if count == 1 { ticked[0].name.clone() } else { format!("{count} apps") };
                format!("Remove {many} completely? This can take some minutes.")
            }
            Tab::Apps if ticked.iter().any(|r| matches!(r.subject, Subject::Program(_))) => {
                let what = if count == 1 { ticked[0].name.clone() } else { format!("{count} apps") };
                format!("Remove {what}? Programs open their own uninstaller. They can’t be put back.")
            }
            Tab::Apps => {
                format!("Remove {}, with what they kept here? The store has them.", text::plural(count, "app"))
            }
            _ => {
                let path = |r: &&&Row| matches!(&r.subject, Subject::Left(i) if matches!(i.what, What::Path(_)));
                let paths = ticked.iter().filter(path).count() as u64;
                let keys = count - paths;
                let mut parts = Vec::new();
                if paths > 0 {
                    let many = if paths == 1 { "1 file or folder".into() } else { format!("{paths} files or folders") };
                    parts.push(format!("{many} to the recycle bin"));
                }
                if keys > 0 {
                    parts.push(format!("{} out of the registry, with a copy to put back", text::count(keys)));
                }
                format!("{}?", parts.join(", "))
            }
        }
    }

    fn paint_kept(&self, p: &mut Page<Hit>) -> Result<()> {
        p.title("Put back")?;
        if self.busy {
            return p.card("Working…", "One moment.", 0.0).map(drop);
        }
        if self.kept.tweaks.len() > 1 {
            let words =
                format!("All {} things that were turned off here, as they were before.", self.kept.tweaks.len());
            p.card_buttons("Everything in Windows", &words, &[("Put all back", true, Hit::UndoAll)])?;
        }
        if self.kept.tweaks.is_empty() {
            p.card("Windows", "Nothing was turned off here yet. What is, will be listed here.", 0.0)?;
        }
        for tweak in &self.kept.tweaks {
            p.card_buttons(tweak.title, tweak.what, &[("Put back", false, Hit::Undo(tweak.id))])?;
        }
        for (family, name) in &self.kept.apps {
            let buttons = [
                ("Get it again", false, Hit::BringBack(family.clone())),
                ("Forget", false, Hit::ForgetApp(family.clone())),
            ];
            p.card_buttons(name, "An app that was removed here.", &buttons)?;
        }
        p.card(
            "Leftovers: files and folders",
            "They are in the recycle bin, until you empty it. Restore them there.",
            0.0,
        )?;
        if self.kept.files.is_empty() {
            p.card("Leftovers: registry", "Nothing was taken out of it yet. What is, will be listed here.", 0.0)?;
        }
        for file in &self.kept.files {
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
            "What is not in here",
            "Nothing that protects this PC: Defender, updates, the firewall and Windows’ questions for permission are left \
             alone. And nothing that only promises to make Windows faster, because most such tricks do nothing.",
            0.0,
        )?;
        p.card(
            "“Your call”",
            "Some people use it, and the words say what for. An app that wrote something down in the last month counts as \
             used and is never ticked by itself.",
            0.0,
        )?;
        p.card(
            "Sure and maybe, for leftovers",
            "Sure: it names a program that is gone, on a disk that is there. Maybe: no installed app has this name, and \
             nothing in it changed for three months. That can still be something you need, such as a game’s saved games or the \
             settings of a program that was never installed.",
            0.0,
        )?;
        p.card(
            "It never does more than you tick",
            "What Windows was set to is written down before it is changed. Files go to the recycle bin. What is taken out of the registry is saved first, and “Put back” brings it back. \
             What belongs to Windows and to drivers is not shown at all.",
            0.0,
        )?;
        Ok(())
    }

    fn scroll_to(&mut self, cx: Context, part: f32) {
        let list = self.list();
        self.lists[list].scroll = (part * self.shown().len().saturating_sub(self.fit) as f32).round() as usize;
        cx.redraw();
    }
}

impl App for Debloat {
    type Message = Message;

    fn draw(&mut self, c: &Canvas) -> Result<()> {
        self.notice_area = c.notice_box();
        let tabs =
            TABS.map(|(tab, symbol, name)| TabItem { symbol, name, open: tab == self.tab, action: Hit::Tab(tab) });
        let back = self.is_inside().then_some(Hit::Back);
        let mut p = Page::new(c, "Fast Debloat", &tabs, self.hot.clone(), TITLE * c.dpi, back, Hit::Author)?;
        match self.tab {
            Tab::Steps => self.wizard.paint(c, &mut p, self.busy)?,
            Tab::Tweaks | Tab::Apps | Tab::Found => self.paint_list(c, &mut p)?,
            Tab::Kept => p.scrolled("kept", |p| self.paint_kept(p))?,
            Tab::Settings => p.scrolled("settings", |p| self.paint_settings(p))?,
            Tab::About => p.about(
                "Fast Debloat",
                "Windows, without what nobody asked for",
                "windows-rs",
                self.icon.as_ref(),
                [Hit::Author, Hit::Project, Hit::Launcher],
            )?,
        }
        if !self.has_list() {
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
            Event::Char(ch) if self.has_list() && (ch != ' ' || !self.search.is_empty()) => {
                if self.search.typed(ch) {
                    self.typed(cx);
                }
            }
            Event::Move(x, y) => {
                if self.search.drag(x) {
                    return cx.redraw();
                }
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
            Event::Up { button: Button::Left, .. } if self.line.let_go() | self.search.let_go() => {
                cx.release();
                cx.redraw();
            }
            Event::Lost => {
                self.line.let_go();
                self.search.let_go();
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
                if let Some(at) = self.line.grab(x, y) {
                    cx.capture();
                    return self.scroll_to(cx, at);
                }
                if let Some(hit) = page::hit(&self.spots, x, y) {
                    if hit == Hit::Search {
                        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                        self.search.press(x, double, shift);
                        cx.capture();
                    }
                    self.press(cx, hit);
                }
            }
            Event::Down { button: Button::Back, .. } if self.is_inside() => self.press(cx, Hit::Back),
            Event::Up { button: Button::Right, x, y } => {
                self.hot = page::hit(&self.spots, x, y);
                self.menu(cx);
            }
            Event::Wheel { by, .. } if self.has_list() => {
                let (list, lines) = (self.list(), self.shown().len());
                self.lists[list].scroll = self.wheel.scroll(by, self.lists[list].scroll, lines, self.fit);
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

const TABS: [(Tab, &str, &str); 7] = [
    (Tab::Steps, "\u{E9D5}", "Step by step"),
    (Tab::Tweaks, "\u{E770}", "Windows"),
    (Tab::Apps, "\u{E71D}", "Apps"),
    (Tab::Found, "\u{E74D}", "Leftovers"),
    (Tab::Kept, "\u{E7A7}", "Put back"),
    (Tab::Settings, "\u{E713}", "Settings"),
    (Tab::About, "\u{EB52}", "About"),
];

fn main() {
    let mut arguments = std::env::args().skip(1);
    match arguments.next().as_deref() {
        Some("--change") => std::process::exit(engine::obey_all(arguments)),
        Some("--classic") => {
            let [what, id] = [(); 2].map(|_| arguments.next().unwrap_or_default());
            std::process::exit(classic::obey(&what, &id));
        }
        Some("--remove") => std::process::exit(whole::obey(&arguments.next().unwrap_or_default())),
        _ => {}
    }
    apps::renamed("Fast Leftovers", "Fast Debloat");
    let options = Options { name: "Fast Debloat", key: KEY, size: (1100, 760), smallest: (820, 520), video: false };
    window::run(options, Debloat::new)
}
