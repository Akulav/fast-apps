//! Fast Task Manager: what the PC is doing, and ending what it shouldn't. `sampler.rs` measures on a thread of its own,
//! `table.rs` makes the list, `view.rs` draws. See docs/ARCHITECTURE.md.
#![windows_subsystem = "windows"]

mod actions;
mod disk;
mod nt;
mod processes;
mod sampler;
mod sensors;
mod system;
mod table;
mod view;

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fast_common::canvas::{Canvas, Image, Rect, inside};
use fast_common::page::{self, Spot};
use fast_common::pictures::{self, Pictures};
use fast_common::scroll::Line;
use fast_common::shell::{self, Pixels};
use fast_common::text::{Edited, Field};
use fast_common::theme::Choice;
use fast_common::window::{self, App, Button, Cx, Event, Item, Key, Options};
use fast_common::{apps, registry, settings, update};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::Result;

use actions::Failed;
use fast_common::services::{self, By, Job, Service, When};
use fast_common::startup::{self, Entry};
use processes::{Id, Kind, Process};
use sampler::{Early, Sampler, Snapshot};
use table::{COLUMNS, Column, Pick, Row, USUAL, View};

const KEY: &str = "Software\\Akulav\\Fast Task Manager";
/// The timers: a message that goes away, and looking at the services again.
const NOTICE: usize = 1;
const SERVICES: usize = 2;
/// A row of a list, at 96 dpi.
const ROW: f32 = 30.0;
/// How many measurements the graphs reach back, at the usual pace.
const KEPT: u32 = 60;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tab {
    Processes,
    Performance,
    Startup,
    Services,
    Settings,
    About,
}

const TABS: [(Tab, &str, &str); 6] = [
    (Tab::Processes, "\u{E71D}", "Processes"),
    (Tab::Performance, "\u{E9D9}", "Performance"),
    (Tab::Startup, "\u{E7B5}", "Startup apps"),
    (Tab::Services, "\u{E912}", "Services"),
    (Tab::Settings, "\u{E713}", "Settings"),
    (Tab::About, "\u{EB52}", "About"),
];

/// What the page about performance shows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Device {
    Cpu,
    Memory,
    Disk(u32),
    Network(u64),
    Gpu(usize),
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Tab(Tab),
    Search,
    Sort(Column),
    Row(Pick),
    /// The arrow in front of a group.
    Arrow(Pick),
    End,
    Run,
    Grouped,
    Device(Device),
    PerCore,
    /// An entry of the startup list, and its switch.
    Entry(usize),
    Switch(usize),
    /// Shows where the chosen entry is, or the folder for all of them.
    Locate,
    StartupFolder,
    Service(usize),
    SortServices(By),
    Theme(Choice),
    Pause(u32),
    OnTop,
    Administrator,
    Author,
    Project,
    Launcher,
}

#[derive(Clone, Copy, Debug)]
enum Command {
    Open,
    SwitchTo,
    /// Asks it to close, as its X does.
    Close,
    End,
    EndAll,
    RestartExplorer,
    Suspend(bool),
    Efficient(bool),
    AskPriority,
    Priority(usize),
    ShowFile,
    Properties,
    CopyPath,
    Details,
}

/// What can be done with a service.
#[derive(Clone, Copy, Debug)]
enum ForService {
    Do(Job),
    Process(u32),
    Copy,
}

/// What can be done with an entry of the startup list.
#[derive(Clone, Copy, Debug)]
enum Do {
    Locate,
    ShowShortcut,
    CopyPath,
    Properties,
    Switch,
}

enum Message {
    Now(Box<Snapshot>),
    Picture(pictures::Key, Option<Pixels>),
    Chose(Command, Pick),
    Column(Column),
    Startup(Vec<Entry>),
    /// Something to do with the startup entry that was chosen, and where that is by now.
    Entry(Do, Box<Entry>),
    Say(String),
    Services(Vec<Service>),
    ServiceDone(std::result::Result<(), String>),
    /// The menu of a service: when it starts and its program are asked for first.
    ServiceMenu(Box<Service>, Option<(When, String)>),
    ServiceJob(Box<Service>, ForService, String),
    Update(update::State),
    /// Something changed that the next measurement should show at once.
    LookNow,
}

/// What was measured, and when.
type Past = VecDeque<(Instant, f32)>;

type Context<'a> = &'a Cx<Message>;

/// What a click on the message at the bottom does.
#[derive(Clone, Copy, PartialEq)]
enum Offer {
    Nothing,
    Launcher,
    Administrator,
}

/// A list that can be scrolled, in rows.
#[derive(Default)]
struct Scroll {
    at: f32,
    /// The rows that fit, and all of them. Known once they were drawn.
    fit: f32,
    count: usize,
}

impl Scroll {
    fn by(&mut self, rows: f32) {
        self.at = (self.at + rows).clamp(0.0, (self.count as f32 - self.fit).max(0.0));
    }
    /// Between 0, the top, and 1, the end.
    fn to(&mut self, part: f32) {
        self.at = part * (self.count as f32 - self.fit).max(0.0);
    }
    fn show(&mut self, row: usize) {
        let row = row as f32;
        self.at = self.at.min(row).max(row + 1.0 - self.fit.floor()).max(0.0);
    }
}

struct Tasks {
    tab: Tab,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    mouse: (f32, f32),
    icon: Option<Image>,
    sampler: Sampler,
    pictures: Pictures,
    /// Icons that are to be put on the graphics card.
    arrived: Vec<(pictures::Key, Option<Pixels>)>,
    now: Snapshot,
    history: HashMap<String, Past>,
    /// When the newest of the numbers were measured.
    looked: Instant,
    rows: Vec<Row>,
    picked: Option<Pick>,
    open: HashSet<Pick>,
    closed: HashSet<Kind>,
    sort: (Column, bool),
    columns: Vec<Column>,
    grouped: bool,
    filter: Field,
    scroll: Scroll,
    line: Line,
    /// Was a list drawn, which the line belongs to?
    listed: bool,
    device: Device,
    per_core: bool,
    startup: Option<Vec<(Entry, Arc<str>)>>,
    services: Option<Vec<Service>>,
    services_by: (By, bool),
    /// Where the first row of the list would be, however far it is scrolled.
    origin: (f32, f32),
    /// The place of a chosen startup entry or service.
    chosen: Option<usize>,
    /// A row to scroll to once it is known how many fit.
    wanted: Option<usize>,
    pause: u32,
    on_top: bool,
    elevated: bool,
    notice: Option<(String, Offer)>,
    notice_area: Rect,
    /// A part of Windows that the user was warned about.
    warned: Option<Pick>,
    report_time: bool,
}

/// The columns as they are kept in the registry.
fn load_columns() -> Vec<Column> {
    let Some(kept) = registry::read_text(KEY, "Columns") else { return USUAL.to_vec() };
    COLUMNS.iter().filter(|c| kept.split(',').any(|k| k == c.1)).map(|c| c.0).collect()
}

impl Tasks {
    fn new(cx: Context, canvas: &Canvas, tab: Tab, early: Early, report_time: bool) -> Self {
        let elevated = shell::elevated();
        let pause = settings::PAUSE.value();
        let poster = cx.poster.clone();
        let mut app = Tasks {
            tab,
            spots: Vec::new(),
            hot: None,
            mouse: (0.0, 0.0),
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-task-manager.ico")),
            sampler: early.show(pause, cx.poster.clone(), |now| Message::Now(Box::new(now))),
            pictures: Pictures::new(2, move |key, pixels| {
                poster.post(Message::Picture(key, pixels));
            }),
            arrived: Vec::new(),
            now: Snapshot::default(),
            history: HashMap::new(),
            looked: Instant::now(),
            rows: Vec::new(),
            picked: None,
            open: HashSet::new(),
            closed: HashSet::new(),
            sort: (Column::Cpu, true),
            columns: load_columns(),
            grouped: settings::GROUPED.on(),
            filter: Field::default(),
            scroll: Scroll::default(),
            line: Line::default(),
            listed: false,
            device: Device::Cpu,
            per_core: settings::EVERY_THREAD.on(),
            startup: None,
            services: None,
            services_by: (By::Title, false),
            origin: (0.0, 0.0),
            chosen: None,
            wanted: None,
            pause,
            on_top: settings::STAY_ON_TOP.on(),
            elevated,
            notice: None,
            notice_area: canvas.notice_box(),
            warned: None,
            report_time,
        };
        if app.on_top {
            cx.later(|hwnd| window::on_top(hwnd, true));
        }
        app.go(cx, tab);
        if !report_time {
            cx.poster.run(|| Message::Update(update::soon()));
        }
        app
    }

    fn go(&mut self, cx: Context, tab: Tab) {
        (self.tab, self.hot, self.chosen) = (tab, None, None);
        self.scroll = Scroll::default();
        self.filter = Field::default();
        cx.stop_timer(SERVICES);
        match tab {
            Tab::Startup => cx.poster.run(|| {
                let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                Message::Startup(startup::list())
            }),
            Tab::Services => {
                cx.poster.run(|| Message::Services(services::list(false)));
                cx.timer(SERVICES, 2000);
            }
            _ => {}
        }
        self.arrange();
        cx.redraw();
    }

    /// Makes the rows again, after new numbers or another way to look at them.
    fn arrange(&mut self) {
        let filter = self.filter.text();
        let view =
            View { sort: self.sort, grouped: self.grouped, filter: &filter, open: &self.open, closed: &self.closed };
        self.rows = table::rows(&self.now.processes, &self.now.groups, &view);
    }

    /// How many seconds the graphs show.
    fn span(&self) -> f32 {
        (KEPT * self.pause) as f32 / 1000.0
    }

    fn remember(&mut self, key: String, value: f32) {
        let (now, span) = (self.looked, self.span());
        let kept = self.history.entry(key).or_default();
        // one older than that stays: the line comes in from outside
        while kept.len() > 4 * KEPT as usize
            || kept.get(1).is_some_and(|k| now.duration_since(k.0).as_secs_f32() > span)
        {
            kept.pop_front();
        }
        kept.push_back((now, value));
    }

    fn take(&mut self, mut now: Snapshot) {
        // while Ctrl is held the list stands still, so that one can click on something
        let still = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 && !self.now.processes.is_empty();
        if now.same {
            // only names came: the numbers stay
            if !still && now.processes.len() == self.now.processes.len() {
                (self.now.processes, self.now.groups) = (now.processes, now.groups);
                self.arrange();
            }
            return;
        }
        if !now.first {
            self.looked = Instant::now();
            let memory = &now.memory;
            let mut new = vec![
                ("cpu".to_string(), now.cpu.load / 100.0),
                ("kernel".into(), now.cpu.kernel / 100.0),
                ("memory".into(), 1.0 - memory.available as f32 / memory.total.max(1) as f32),
            ];
            new.extend(now.sensors.cpu.map(|t| ("cpu warm".into(), t)));
            new.extend(now.cpu.cores.iter().enumerate().map(|(i, c)| (format!("core {i}"), c / 100.0)));
            for d in &now.disks {
                new.push((format!("disk {}", d.number), d.active / 100.0));
                new.push((format!("disk {} read", d.number), d.read as f32));
                new.push((format!("disk {} write", d.number), d.written as f32));
                new.extend(d.health.temperature.map(|t| (format!("disk {} warm", d.number), t)));
            }
            for n in &now.networks {
                new.push((format!("net {} in", n.id), n.received as f32));
                new.push((format!("net {} out", n.id), n.sent as f32));
            }
            for (i, g) in now.gpus.iter().enumerate() {
                new.push((format!("gpu {i}"), g.load / 100.0));
                new.push((format!("gpu {i} memory"), g.memory as f32 / g.memory_total.max(1) as f32));
                new.extend(g.temperature.map(|t| (format!("gpu {i} warm"), t)));
            }
            new.into_iter().for_each(|(key, value)| self.remember(key, value));
        }
        // a minimized window gets no list: the last one stays
        if still || now.processes.is_empty() {
            now.processes = std::mem::take(&mut self.now.processes);
            now.groups = std::mem::take(&mut self.now.groups);
        }
        self.now = now;
        if !still {
            self.arrange();
        }
        let alive: HashSet<Id> = self.now.processes.iter().map(|p| p.id).collect();
        let there = |p: &Pick| matches!(p, Pick::Group(id) | Pick::One(id) if alive.contains(id));
        self.open.retain(there);
        self.picked = self.picked.filter(|p| there(p) || matches!(p, Pick::Head(_)));
        let device = match self.device {
            Device::Disk(n) => self.now.disks.iter().any(|d| d.number == n),
            Device::Network(id) => self.now.networks.iter().any(|n| n.id == id),
            Device::Gpu(i) => i < self.now.gpus.len(),
            _ => true,
        };
        if !device {
            self.device = Device::Cpu; // it was pulled out
        }
    }

    fn process(&self, pick: Pick) -> Option<&Process> {
        let (Pick::Group(id) | Pick::One(id)) = pick else { return None };
        self.now.processes.iter().find(|p| p.id == id)
    }

    /// The processes a row stands for, and which part of the list they are in.
    fn members(&self, pick: Pick) -> (Vec<Id>, Kind) {
        let list = &self.now.processes;
        let group = |id: Id| self.now.groups.iter().find(|g| g.members.iter().any(|m| list[*m].id == id));
        match pick {
            Pick::Head(kind) => (Vec::new(), kind),
            Pick::One(id) => (vec![id], group(id).map_or(Kind::Background, |g| g.kind)),
            Pick::Group(id) => group(id)
                .map_or((Vec::new(), Kind::Background), |g| (g.members.iter().map(|m| list[*m].id).collect(), g.kind)),
        }
    }

    fn notify(&mut self, cx: Context, words: String, offer: Offer) {
        self.notice = Some((words, offer));
        cx.timer(NOTICE, 6000);
        cx.redraw();
    }

    fn say(&mut self, cx: Context, name: &str, failed: &Failed) {
        let (words, offer) = match failed {
            Failed::Gone => return,
            Failed::Needed => (format!("Windows can’t run without {name}. It was not touched."), Offer::Nothing),
            Failed::NotAllowed if self.elevated => (format!("Windows protects {name}."), Offer::Nothing),
            Failed::NotAllowed => {
                ("That needs an administrator. Click here to continue as one.".to_string(), Offer::Administrator)
            }
        };
        self.notify(cx, words, offer);
    }

    fn end(&mut self, cx: Context, pick: Pick, everything: bool) {
        let (mut ids, kind) = self.members(pick);
        let Some(name) = self.process(pick).map(|p| p.title().to_string()) else { return };
        if kind == Kind::Windows && self.warned != Some(pick) {
            self.warned = Some(pick);
            return self.notify(cx, format!("{name} belongs to Windows. Once more ends it anyway."), Offer::Nothing);
        }
        if everything && let Some(top) = ids.first() {
            ids = actions::below(&self.now.processes, *top);
        }
        let results: Vec<_> = ids.iter().map(|id| actions::end(*id)).collect();
        self.warned = None;
        if let Some(failed) = results.iter().filter_map(|r| r.as_ref().err()).find(|f| **f != Failed::Gone) {
            self.say(cx, &name, failed);
        }
        self.sampler.look_now();
    }

    /// Does something with every process of a row and says it if that doesn't work.
    fn each(&mut self, cx: Context, pick: Pick, what: impl Fn(Id) -> std::result::Result<(), Failed>) {
        let name = self.process(pick).map(|p| p.title().to_string()).unwrap_or_default();
        let failed = self.members(pick).0.into_iter().filter_map(|id| what(id).err()).next();
        if let Some(failed) = failed {
            self.say(cx, &name, &failed);
        }
        self.sampler.look_now();
    }

    fn toggle(&mut self, pick: Pick) {
        if let Pick::Head(kind) = pick {
            if !self.closed.remove(&kind) {
                self.closed.insert(kind);
            }
        } else if !self.open.remove(&pick) {
            self.open.insert(pick);
        }
        self.arrange();
    }

    /// The window of a process, or the first one in a group.
    fn window_in(&self, pick: Pick) -> Option<(isize, Arc<str>)> {
        let ids = self.members(pick).0;
        let list = self.now.processes.iter().filter(|p| ids.contains(&p.id));
        list.filter_map(|p| Some((p.handle, p.window.clone()?))).next()
    }

    fn menu(&mut self, cx: Context, pick: Pick) {
        let Some(p) = self.process(pick) else { return };
        let group = matches!(pick, Pick::Group(_));
        let parents = self.now.processes.iter().any(|c| c.parent == p.id.0 && c.id != p.id);
        let explorer = &*p.name == "explorer.exe";
        let file = !p.path().is_empty();
        let mut items = vec![Item::info(format!("{}\tPID {}", p.title().replace('&', "&&"), p.id.0)), Item::line()];
        if group {
            let words = if self.open.contains(&pick) { "Close the group" } else { "Show its processes" };
            items.push(Item::new(words, Command::Open).symbol("\u{E8FD}"));
        }
        if explorer {
            items.push(Item::new("Restart", Command::RestartExplorer).symbol("\u{E72C}"));
        }
        if p.window.is_some() || self.window_in(pick).is_some() {
            items.push(Item::new("Switch to its window\tEnter", Command::SwitchTo).symbol("\u{E8A7}"));
            items.push(Item::new("Ask it to close", Command::Close).symbol("\u{E8BB}"));
            items.push(Item::line());
        }
        items.push(Item::new("End task\tDel", Command::End).symbol("\u{E711}"));
        items.push(Item::new("End with all it started", Command::EndAll).symbol("\u{E74D}").when(parents));
        items.push(Item::line());
        let (rest, slow) = (p.suspended, p.efficient);
        let words = if rest { "Resume" } else { "Suspend" };
        items.push(Item::new(words, Command::Suspend(!rest)).symbol(if rest { "\u{E768}" } else { "\u{E769}" }));
        let words = if slow { "Leave efficiency mode" } else { "Efficiency mode" };
        items.push(Item::new(words, Command::Efficient(!slow)).symbol("\u{EC0A}"));
        items.push(Item::new("Priority…", Command::AskPriority).symbol("\u{E8CB}").when(!group));
        items.push(Item::line());
        items.push(Item::new("Show its file", Command::ShowFile).symbol("\u{E838}").when(file));
        items.push(Item::new("Copy path", Command::CopyPath).symbol("\u{E71B}").when(file));
        items.push(Item::new("Copy details\tCtrl+C", Command::Details).symbol("\u{E8C8}"));
        items.push(Item::new("Properties", Command::Properties).symbol("\u{E946}").when(file));
        self.ask(cx, pick, items);
    }

    fn ask(&self, cx: Context, pick: Pick, items: Vec<Item<Command>>) {
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(command) = window::menu(hwnd, items) {
                poster.post(Message::Chose(command, pick));
            }
        });
    }

    fn details(&self, pick: Pick) -> Option<String> {
        let p = self.process(pick)?;
        let facts = p.facts.clone().unwrap_or_default();
        let mut lines = vec![format!("{} ({}, PID {})", p.title(), p.name, p.id.0)];
        let mut add = |name: &str, value: &str| {
            if !value.is_empty() {
                lines.push(format!("{name}: {value}"));
            }
        };
        add("Window", p.window.as_deref().unwrap_or(""));
        add("Program", &facts.path);
        add("Command", &facts.command);
        add("User", &facts.user);
        add("Administrator", if facts.admin { "yes" } else { "" });
        add("Services", &p.services);
        add("Started by", &p.parent.to_string());
        Some(lines.join("\r\n"))
    }

    fn chose(&mut self, cx: Context, command: Command, pick: Pick) {
        let Some(p) = self.process(pick) else { return };
        let (id, path) = (p.id, p.path().to_string());
        match command {
            Command::Open => self.toggle(pick),
            Command::SwitchTo => {
                if let Some((window, title)) = self.window_in(pick) {
                    cx.later(move |_| actions::switch_to(window, &title));
                }
            }
            Command::Close => {
                if let Some((window, title)) = self.window_in(pick)
                    && let Err(failed) = actions::close(window, &title)
                {
                    self.say(cx, &title, &failed);
                }
            }
            Command::End => self.end(cx, pick, false),
            Command::EndAll => self.end(cx, pick, true),
            Command::RestartExplorer => match actions::end(id) {
                Ok(()) => cx.poster.run(|| {
                    // Windows starts it again by itself, most of the time
                    std::thread::sleep(Duration::from_millis(1500));
                    if unsafe { FindWindowW(windows::core::w!("Shell_TrayWnd"), None) }.is_err() {
                        actions::start_explorer();
                    }
                    Message::LookNow
                }),
                Err(failed) => self.say(cx, "Explorer", &failed),
            },
            Command::Suspend(on) => self.each(cx, pick, |id| actions::suspend(id, on)),
            Command::Efficient(on) => self.each(cx, pick, |id| actions::set_efficient(id, on)),
            Command::AskPriority => {
                let now = actions::priority(id);
                let item = |(i, (name, _)): (usize, &(&'static str, _))| {
                    let mark = if now == Some(i) { "\u{E73E}" } else { "" };
                    // real time is above Windows' own mouse and keyboard
                    Item::new(*name, Command::Priority(i)).symbol(mark).when(i > 0)
                };
                self.ask(cx, pick, actions::PRIORITIES.iter().enumerate().map(item).collect());
            }
            Command::Priority(which) => self.each(cx, pick, |id| actions::set_priority(id, which)),
            Command::ShowFile => {
                std::thread::spawn(move || actions::show_file(&path));
            }
            Command::Properties => cx.later(move |hwnd| shell::properties(hwnd, path.as_ref())),
            Command::CopyPath => shell::copy_text(&path),
            Command::Details => {
                if let Some(details) = self.details(pick) {
                    shell::copy_text(&details);
                }
            }
        }
        cx.redraw();
    }

    fn column_menu(&self, cx: Context) {
        let item = |(column, name, _): &(Column, &'static str, f32)| {
            let mark = if self.columns.contains(column) { "\u{E73E}" } else { "" };
            Item::new(*name, *column).symbol(mark)
        };
        let items: Vec<_> = COLUMNS.iter().map(item).collect();
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(column) = window::menu(hwnd, items) {
                poster.post(Message::Column(column));
            }
        });
    }

    fn service_menu(&self, cx: Context, at: usize) {
        let Some(s) = self.shown_services().get(at).map(|s| (*s).clone()) else { return };
        cx.poster.run(move || {
            let asked = services::asked(&s.name);
            Message::ServiceMenu(Box::new(s), asked)
        });
    }

    fn show_service_menu(&self, cx: Context, s: Box<Service>, asked: Option<(When, String)>) {
        let item = |name: &str, symbol: &'static str, job| Item::new(name, ForService::Do(job)).symbol(symbol);
        let off = asked.as_ref().is_some_and(|a| a.0 == When::Never);
        let mut items = vec![
            Item::info(format!("{}\t{}", s.title.replace('&', "&&"), s.name)),
            Item::line(),
            item("Start", "\u{E768}", Job::Start).when(!s.running && !s.paused && !s.changing && !off),
            item("Stop", "\u{E71A}", Job::Stop).when((s.running || s.paused) && s.can_stop),
            item("Restart", "\u{E72C}", Job::Restart).when(s.running && s.can_stop && !off),
        ];
        let program = asked.map(|(now, program)| {
            items.push(Item::line());
            for (when, name) in When::ALL {
                items.push(item(name, if when == now { "\u{E73E}" } else { "" }, Job::Set(when)));
            }
            program
        });
        items.extend([
            Item::line(),
            Item::new("Show its process", ForService::Process(s.process)).symbol("\u{E71D}").when(s.process > 0),
            Item::new("Copy details\tCtrl+C", ForService::Copy).symbol("\u{E8C8}"),
        ]);
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(what) = window::menu(hwnd, items) {
                poster.post(Message::ServiceJob(s, what, program.unwrap_or_default()));
            }
        });
    }

    fn with_service(&mut self, cx: Context, s: Service, what: ForService, program: String) {
        match what {
            ForService::Do(job) => cx.poster.run(move || Message::ServiceDone(services::run(&s.name, job))),
            ForService::Copy => {
                let mut lines = vec![format!("{} ({})", s.title, s.name), format!("Status: {}", s.state())];
                if s.process > 0 {
                    lines.push(format!("PID: {}", s.process));
                }
                if !program.is_empty() {
                    lines.push(format!("Program: {program}"));
                }
                shell::copy_text(&lines.join("\r\n"));
            }
            ForService::Process(number) => {
                self.go(cx, Tab::Processes);
                let Some(id) = self.now.processes.iter().map(|p| p.id).find(|id| id.0 == number) else { return };
                // it may be in a group that is closed
                for kind in [Kind::App, Kind::Background, Kind::Windows] {
                    self.closed.remove(&kind);
                }
                let list = &self.now.processes;
                let group = self.now.groups.iter().find(|g| g.members.iter().any(|m| list[*m].id == id));
                if let Some(top) = group.map(|g| list[g.members[0]].id).filter(|_| self.grouped) {
                    self.open.insert(Pick::Group(top));
                }
                self.arrange();
                let row = self.rows.iter().position(|r| r.pick == Pick::One(id));
                if let Some(row) = row.or_else(|| self.rows.iter().position(|r| r.pick == Pick::Group(id))) {
                    self.picked = Some(self.rows[row].pick);
                    self.wanted = Some(row);
                }
            }
        }
    }

    fn entry_menu(&self, cx: Context, at: usize) {
        let Some((e, _)) = self.startup.as_ref().and_then(|s| s.get(at)).cloned() else { return };
        let there = e.program.is_absolute();
        let mut items = vec![
            Item::info(format!("{}\t{}", e.title.replace('&', "&&"), e.place)),
            Item::line(),
            Item::new("Show in folder", Do::Locate).symbol("\u{E838}").when(there || e.file.is_some()),
        ];
        if e.file.is_some() && there {
            items.push(Item::new("Show the shortcut", Do::ShowShortcut).symbol("\u{E71B}"));
        }
        items.extend([
            Item::new("Copy path", Do::CopyPath).symbol("\u{E8C8}").when(there),
            Item::new("Properties", Do::Properties).symbol("\u{E946}").when(there),
            Item::line(),
            Item::new(if e.on { "Turn off" } else { "Turn on" }, Do::Switch).symbol("\u{E7E8}"),
        ]);
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(what) = window::menu(hwnd, items) {
                poster.post(Message::Entry(what, Box::new(e)));
            }
        });
    }

    /// Shows a file or a folder in its folder, or says that it is gone.
    fn locate(cx: Context, path: std::path::PathBuf) {
        let poster = cx.poster.clone();
        std::thread::spawn(move || {
            if path.exists() {
                actions::show_file(&path.to_string_lossy());
            } else {
                poster.post(Message::Say(format!("{} is not there anymore", path.display())));
            }
        });
    }

    fn with_entry(&mut self, cx: Context, what: Do, e: &Entry) {
        match what {
            Do::Locate if e.program.is_absolute() => Self::locate(cx, e.program.clone()),
            Do::Locate | Do::ShowShortcut => match &e.file {
                Some(file) => Self::locate(cx, file.clone()),
                None => self.notify(cx, "Windows doesn’t say where this is".into(), Offer::Nothing),
            },
            Do::CopyPath => shell::copy_text(&e.program.to_string_lossy()),
            Do::Properties => {
                let path = e.program.clone();
                cx.later(move |hwnd| shell::properties(hwnd, &path));
            }
            // the list may have been read again since the menu was opened
            Do::Switch => {
                if let Some(at) = self.startup.iter().flatten().position(|s| s.0 == *e) {
                    self.press(cx, Hit::Switch(at), false);
                }
            }
        }
    }

    /// Puts other services in the place of the ones that are shown. What was chosen stays chosen, wherever it goes.
    fn change_services(&mut self, change: impl FnOnce(&mut Vec<Service>)) {
        let chosen = self.chosen.and_then(|at| self.shown_services().get(at).map(|s| s.name.clone()));
        let mut list = self.services.take().unwrap_or_default();
        change(&mut list);
        services::sort(&mut list, self.services_by.0, self.services_by.1);
        self.services = Some(list);
        self.chosen = chosen.and_then(|name| self.shown_services().iter().position(|s| s.name == name));
    }

    fn shown_services(&self) -> Vec<&Service> {
        services::found(self.services.as_deref().unwrap_or_default(), &self.filter.text())
    }

    fn administrator(&mut self, cx: Context) {
        let tab = TABS.iter().find(|t| t.0 == self.tab).map_or("", |t| t.2).replace(' ', "-");
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            window::save_placement(hwnd, KEY);
            if shell::restart_elevated(hwnd, &format!("--{tab}")) {
                let _ = unsafe { PostMessageW(Some(poster.hwnd()), WM_CLOSE, Default::default(), Default::default()) };
            }
        });
    }

    fn press(&mut self, cx: Context, hit: Hit, double: bool) {
        match hit {
            Hit::Tab(tab) => self.go(cx, tab),
            Hit::Search => {}
            Hit::Sort(column) => {
                // numbers begin with the largest, names with A
                let down = !matches!(column, Column::Name | Column::User | Column::Pid);
                self.sort = if self.sort.0 == column { (column, !self.sort.1) } else { (column, down) };
                self.arrange();
            }
            Hit::Row(pick) => {
                self.picked = Some(pick);
                if matches!(pick, Pick::Head(_)) || (double && matches!(pick, Pick::Group(_))) {
                    self.toggle(pick);
                }
            }
            Hit::Arrow(pick) => self.toggle(pick),
            Hit::End => {
                if let Some(pick) = self.picked {
                    self.end(cx, pick, false);
                }
            }
            Hit::Run => actions::run_dialog(),
            Hit::Grouped => {
                self.grouped = !self.grouped;
                settings::GROUPED.write(self.grouped as u32);
                self.scroll.at = 0.0;
                self.arrange();
            }
            Hit::Device(device) => self.device = device,
            Hit::PerCore => {
                self.per_core = !self.per_core;
                settings::EVERY_THREAD.write(self.per_core as u32);
            }
            Hit::Entry(at) => {
                self.chosen = Some(at);
                if double {
                    self.press(cx, Hit::Locate, false);
                }
            }
            Hit::Locate => {
                let chosen = self.chosen.and_then(|at| self.startup.as_ref()?.get(at)).map(|e| e.0.clone());
                match chosen {
                    Some(entry) => self.with_entry(cx, Do::Locate, &entry),
                    None => self.notify(cx, "Choose an app in the list first".into(), Offer::Nothing),
                }
            }
            Hit::StartupFolder => {
                if let Some(folder) = startup::startup_folder() {
                    std::thread::spawn(move || actions::open_folder(&folder));
                }
            }
            Hit::Service(at) => self.chosen = Some(at),
            Hit::SortServices(by) => {
                self.services_by = (by, self.services_by.0 == by && !self.services_by.1);
                self.change_services(|_| ());
            }
            Hit::Switch(at) => {
                let Some((entry, _)) = self.startup.as_mut().and_then(|s| s.get_mut(at)) else { return };
                let on = !entry.on;
                if startup::set(entry, on) {
                    entry.on = on;
                } else {
                    let name = entry.title.clone();
                    self.say(cx, &name, &Failed::NotAllowed);
                }
            }
            Hit::Theme(choice) => cx.later(move |_| choice.save()),
            Hit::Pause(pause) => {
                self.pause = pause;
                settings::PAUSE.write(pause);
                self.sampler.set_pause(pause);
            }
            Hit::OnTop => {
                self.on_top = !self.on_top;
                settings::STAY_ON_TOP.write(self.on_top as u32);
                let on = self.on_top;
                cx.later(move |hwnd| window::on_top(hwnd, on));
            }
            Hit::Administrator => self.administrator(cx),
            Hit::Author => shell::open_plainly(update::AUTHOR),
            Hit::Project => shell::open_plainly(update::PROJECT),
            Hit::Launcher => open_launcher(),
        }
        cx.redraw();
    }

    fn searchable(&self) -> bool {
        matches!(self.tab, Tab::Processes | Tab::Services)
    }

    fn filtered(&mut self) {
        (self.scroll.at, self.chosen) = (0.0, None);
        self.arrange();
        if self.tab == Tab::Processes && !self.filter.is_empty() {
            self.picked = self.rows.iter().map(|r| r.pick).find(|p| !matches!(p, Pick::Head(_)));
        }
    }

    /// Moves the chosen row.
    fn step(&mut self, by: isize) {
        let next = |now: Option<usize>, count: usize| {
            let last = count.checked_sub(1)? as isize;
            Some(now.map_or(0, |n| (n as isize).saturating_add(by).clamp(0, last)) as usize)
        };
        if self.tab == Tab::Processes {
            let now = self.picked.and_then(|p| self.rows.iter().position(|r| r.pick == p));
            if let Some(row) = next(now, self.rows.len()) {
                self.picked = Some(self.rows[row].pick);
                self.scroll.show(row);
            }
        } else if let Some(row) = next(self.chosen, self.scroll.count) {
            self.chosen = Some(row);
            self.scroll.show(row);
        }
    }

    fn key(&mut self, cx: Context, key: Key) {
        let at = TABS.iter().position(|t| t.0 == self.tab).unwrap_or(0);
        let page = self.scroll.fit.max(2.0) as isize - 1;
        match key.code {
            VK_TAB if key.ctrl => {
                let next = if key.shift { at + TABS.len() - 1 } else { at + 1 } % TABS.len();
                self.go(cx, TABS[next].0);
            }
            VK_TAB => self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift),
            VK_ESCAPE if !self.filter.is_empty() => {
                if self.filter.let_go() {
                    cx.release();
                }
                self.filter = Field::default();
                self.filtered();
            }
            VK_ESCAPE => self.picked = None,
            VK_F5 => self.sampler.look_now(),
            VK_OEM_COMMA if key.ctrl => self.go(cx, Tab::Settings),
            VK_UP => self.step(-1),
            VK_DOWN => self.step(1),
            VK_PRIOR => self.step(-page),
            VK_NEXT => self.step(page),
            // text that is selected goes first
            VK_C if key.ctrl && self.tab == Tab::Processes && !self.filter.has_selection() => {
                if let Some(details) = self.picked.and_then(|p| self.details(p)) {
                    shell::copy_text(&details);
                }
            }
            VK_C if key.ctrl && self.tab == Tab::Services && !self.filter.has_selection() => {
                let chosen = self.chosen.and_then(|at| self.shown_services().get(at).map(|s| (*s).clone()));
                if let Some(s) = chosen {
                    self.with_service(cx, s, ForService::Copy, String::new());
                }
            }
            // in the middle of a word it belongs to the text
            VK_DELETE if self.tab == Tab::Processes && self.filter.at_end() => self.press(cx, Hit::End, false),
            VK_RETURN if self.tab == Tab::Processes && self.hot.is_none() => {
                if let Some(pick) = self.picked {
                    self.chose(cx, Command::SwitchTo, pick);
                }
            }
            VK_LEFT | VK_RIGHT if self.tab == Tab::Processes && self.filter.is_empty() => {
                if let Some(pick) = self.picked {
                    let open = match pick {
                        Pick::Head(kind) => !self.closed.contains(&kind),
                        Pick::Group(_) => self.open.contains(&pick),
                        Pick::One(_) => key.code == VK_RIGHT, // nothing to open
                    };
                    if open != (key.code == VK_RIGHT) {
                        self.toggle(pick);
                    }
                }
            }
            VK_APPS => match (self.tab, self.picked, self.chosen) {
                (Tab::Processes, Some(pick), _) => self.menu(cx, pick),
                (Tab::Services, _, Some(at)) => self.service_menu(cx, at),
                (Tab::Startup, _, Some(at)) => self.entry_menu(cx, at),
                _ => {}
            },
            VK_RETURN | VK_SPACE if self.hot.is_some() && self.filter.is_empty() => {
                if let Some(hit) = self.hot.clone() {
                    self.press(cx, hit, true);
                }
            }
            _ if self.searchable() => match self.filter.key(&key) {
                Edited::Text => self.filtered(),
                Edited::Caret => {}
                Edited::No => return,
            },
            _ => return,
        }
        cx.redraw();
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Now(now) => {
                let numbers = !now.same;
                self.take(*now);
                // the pages without numbers don't need to be drawn again
                if !matches!(self.tab, Tab::Processes | Tab::Performance) || (!numbers && self.tab != Tab::Processes) {
                    return;
                }
            }
            Message::Picture(key, pixels) => self.arrived.push((key, pixels)),
            Message::Chose(command, pick) => self.chose(cx, command, pick),
            Message::Column(column) => {
                if self.columns.contains(&column) {
                    self.columns.retain(|c| *c != column);
                } else {
                    self.columns.push(column);
                }
                self.columns = COLUMNS.iter().map(|c| c.0).filter(|c| self.columns.contains(c)).collect();
                let names: Vec<&str> = COLUMNS.iter().filter(|c| self.columns.contains(&c.0)).map(|c| c.1).collect();
                registry::write_text(KEY, "Columns", &names.join(","));
            }
            Message::Entry(what, entry) => self.with_entry(cx, what, &entry),
            Message::Say(words) => self.notify(cx, words, Offer::Nothing),
            Message::Startup(list) => {
                let icon = |e: &Entry| e.icon.as_str().into();
                self.startup = Some(list.into_iter().map(|e| (e.clone(), icon(&e))).collect());
            }
            Message::Services(mut list) => {
                services::sort(&mut list, self.services_by.0, self.services_by.1);
                if self.services.as_ref() == Some(&list) {
                    return;
                }
                if self.tab == Tab::Services {
                    self.change_services(|s| *s = list);
                }
            }
            Message::ServiceMenu(service, asked) => self.show_service_menu(cx, service, asked),
            Message::ServiceJob(service, what, program) => self.with_service(cx, *service, what, program),
            Message::ServiceDone(result) => {
                match result {
                    Err(_) if !self.elevated => self.say(cx, "", &Failed::NotAllowed),
                    Err(why) => self.notify(cx, why, Offer::Nothing),
                    Ok(()) => {}
                }
                cx.poster.run(|| Message::Services(services::list(false)));
            }
            Message::Update(update::State::Available(version)) => {
                self.notify(cx, format!("Version {version} is available"), Offer::Launcher);
            }
            Message::Update(_) => return,
            Message::LookNow => self.sampler.look_now(),
        }
        cx.redraw();
    }
}

/// Brings the window that is open already to the front. False if there is none, or if it doesn't come.
fn show_other() -> bool {
    unsafe {
        let Ok(other) = FindWindowW(windows::core::w!("FastTaskManager"), None) else { return false };
        if IsIconic(other).as_bool() {
            let _ = ShowWindow(other, SW_RESTORE);
        }
        window::to_front(other);
        IsWindowVisible(other).as_bool() && !IsIconic(other).as_bool() && GetForegroundWindow() == other
    }
}

fn open_launcher() {
    match apps::LAUNCHER.path() {
        Some(launcher) if shell::elevated() => shell::open_plainly(&launcher.to_string_lossy()),
        _ => apps::open_launcher(),
    }
}

impl App for Tasks {
    type Message = Message;

    fn draw(&mut self, c: &Canvas) -> Result<()> {
        for (key, pixels) in self.arrived.drain(..) {
            self.pictures.loaded(c, key, pixels);
        }
        self.notice_area = c.notice_box();
        self.paint(c)?;
        if let Some(row) = self.wanted.take() {
            self.scroll.show(row);
            self.paint(c)?;
        }
        if let Some((words, _)) = &self.notice {
            c.notice(words)?;
        }
        if self.report_time && !self.now.processes.is_empty() {
            let (count, took) = (self.now.processes.len(), shell::since_launch());
            let _ = writeln!(std::io::stdout(), "{count} processes, {took:.0} ms after launch");
            window::leave();
        }
        Ok(())
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        match event {
            Event::Key(key) => self.key(cx, key),
            Event::Char(' ') if self.filter.is_empty() => {}
            Event::Char(letter) => {
                if self.searchable() && self.filter.typed(letter) {
                    self.filtered();
                    cx.redraw();
                }
            }
            Event::Move(x, y) => {
                self.mouse = (x, y);
                if self.filter.drag(x) {
                    return cx.redraw();
                }
                if let Some(at) = self.line.drag(y) {
                    self.scroll.to(at);
                    return cx.redraw();
                }
                // the graphs tell what was at the place of the mouse
                if self.line.point(x, y) || self.tab == Tab::Performance {
                    cx.redraw();
                }
                let hot = page::hit(&self.spots, x, y);
                if hot != self.hot {
                    self.hot = hot;
                    cx.redraw();
                }
            }
            Event::Up { button: Button::Left, .. } if self.line.let_go() | self.filter.let_go() => {
                cx.release();
                cx.redraw();
            }
            Event::Lost => {
                self.line.let_go();
                self.filter.let_go();
            }
            Event::Leave => {
                self.mouse = (-1.0, -1.0);
                if self.tab == Tab::Performance {
                    cx.redraw();
                }
                if self.line.point(-1.0, -1.0) {
                    cx.redraw();
                }
                if self.hot.take().is_some() {
                    cx.redraw();
                }
            }
            Event::Down { button: Button::Left, x, y, double } => {
                if let Some(offer) = self.notice.as_ref().map(|n| n.1)
                    && inside(&self.notice_area, x, y)
                {
                    self.notice = None;
                    match offer {
                        Offer::Launcher => open_launcher(),
                        Offer::Administrator => self.administrator(cx),
                        Offer::Nothing => {}
                    }
                    return cx.redraw();
                }
                if let Some(at) = self.line.grab(x, y) {
                    self.scroll.to(at);
                    cx.capture();
                    return cx.redraw();
                }
                if let Some(hit) = page::hit(&self.spots, x, y) {
                    if hit == Hit::Search {
                        self.filter.press(x, double, unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0);
                        cx.capture();
                        return cx.redraw();
                    }
                    self.press(cx, hit, double);
                }
            }
            Event::Down { button: Button::Right, x, y, .. } => {
                match page::hit(&self.spots, x, y) {
                    Some(Hit::Row(pick) | Hit::Arrow(pick)) => self.picked = Some(pick),
                    Some(Hit::Service(at) | Hit::Entry(at) | Hit::Switch(at)) => self.chosen = Some(at),
                    _ => {}
                }
                cx.redraw();
            }
            Event::Up { button: Button::Right, x, y } => match page::hit(&self.spots, x, y) {
                Some(Hit::Row(pick) | Hit::Arrow(pick)) => self.menu(cx, pick),
                Some(Hit::Sort(_)) => self.column_menu(cx),
                Some(Hit::Service(at)) => self.service_menu(cx, at),
                Some(Hit::Entry(at) | Hit::Switch(at)) => self.entry_menu(cx, at),
                _ => {}
            },
            Event::Wheel { by, .. } => {
                self.scroll.by(-by * 3.0);
                cx.redraw();
            }
            Event::Timer(NOTICE) => {
                cx.stop_timer(NOTICE);
                (self.notice, self.warned) = (None, None);
                cx.redraw();
            }
            Event::Timer(SERVICES) => cx.poster.run(|| Message::Services(services::list(false))),
            Event::Settings => {
                (self.grouped, self.per_core) = (settings::GROUPED.on(), settings::EVERY_THREAD.on());
                (self.pause, self.on_top) = (settings::PAUSE.value(), settings::STAY_ON_TOP.on());
                self.sampler.set_pause(self.pause);
                let on = self.on_top;
                cx.later(move |hwnd| window::on_top(hwnd, on));
                self.arrange();
                cx.redraw();
            }
            Event::Message(message) => self.receive(cx, message),
            _ => {}
        }
    }

    fn draggable(&self, x: f32, y: f32) -> bool {
        page::hit(&self.spots, x, y).is_none()
    }
}

fn main() {
    let first = std::env::args().nth(1).unwrap_or_default();
    let named = |t: &&(Tab, &str, &str)| {
        first.strip_prefix("--").is_some_and(|f| f.replace('-', " ").eq_ignore_ascii_case(t.2))
    };
    let tab = TABS.iter().find(named).map_or(Tab::Processes, |t| t.0);
    let report_time = first == "--time";
    // one is enough, as with Windows' own. Started again as administrator, it takes the place of the one before.
    if !report_time && !shell::elevated() && show_other() {
        return;
    }
    if shell::elevated() {
        actions::use_all_rights();
    }
    let early = Early::start();
    let options =
        Options { name: "Fast Task Manager", key: KEY, size: (1120, 760), smallest: (760, 480), video: false };
    window::run(options, |cx, canvas| Tasks::new(cx, canvas, tab, early, report_time))
}
