//! Fast Disk Space: a map of what fills a disk. `tree.rs` finds out, `map.rs` lays it out. See docs/ARCHITECTURE.md.
#![windows_subsystem = "windows"]
#![forbid(unsafe_code)]

mod map;
mod tree;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use fast_common::canvas::{Align, CARD, CONTROL, Canvas, Image, Rect, inset, inside, rect};
use fast_common::page::{self, Page, Spot, TabItem};
use fast_common::scroll::{Line, Wheel};
use fast_common::search::Node;
use fast_common::shell::{self, Drive};
use fast_common::theme::{Choice, Tint};
use fast_common::window::{self, App, Button, Cx, Event, Item, Key, Options, TITLE};
use fast_common::{apps, service, text, update};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

use map::Tile;
use tree::{Found, Kind, Progress};

const KEY: &str = "Software\\Akulav\\Fast Disk Space";
/// The timers: a walk's progress, a message that goes away, and the service's state on the settings page.
const WALKING: usize = 1;
const NOTICE: usize = 2;
const SERVICE: usize = 3;
/// The list on the right, and its rows.
const SIDE: f32 = 320.0;
const ROW: f32 = 44.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Section {
    General,
    Search,
    About,
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Drives,
    Up,
    Again,
    Settings,
    Drive(PathBuf),
    /// The folder this many steps below the top.
    Crumb(usize),
    /// A row of the list.
    Row(usize),
    /// The list shows the largest files below the open folder, or what is in it.
    Largest,
    Section(Section),
    Close,
    Theme(Choice),
    Service(service::Job),
    Author,
    Project,
    Launcher,
}

#[derive(Clone, Copy)]
enum Command {
    Enter,
    Show,
    Copy,
    Recycle,
}

enum Message {
    Drives(Vec<Drive>),
    /// A folder was read: the steps to it from the top, empty for the top itself.
    Read {
        number: u64,
        steps: Vec<String>,
        found: Option<Found>,
    },
    Service(service::State),
    ServiceDone(std::result::Result<(), String>),
    Update(update::State),
    Chose(Command, Vec<String>),
    Recycled(PathBuf, Vec<String>, bool),
}

type Context<'a> = &'a Cx<Message>;

/// A folder that is being shown or read.
struct Top {
    path: PathBuf,
    /// None while it is being read, or if it couldn't be.
    node: Option<Node>,
    instant: bool,
    /// The folder that is open, from the top.
    steps: Vec<String>,
}

impl Top {
    fn open(&self) -> Option<&Node> {
        tree::follow(self.node.as_ref()?, &self.steps)
    }

    fn path_of(&self, steps: &[String]) -> PathBuf {
        steps.iter().fold(self.path.clone(), |p, s| p.join(s))
    }
}

struct DiskSpace {
    drives: Vec<Drive>,
    top: Option<Top>,
    /// Counts what is asked for: older answers are not wanted anymore.
    number: u64,
    progress: Arc<Progress>,
    reading: bool,
    tiles: Vec<Tile>,
    /// What `tiles` was made for.
    area: Rect,
    stale: bool,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    hot_tile: Option<usize>,
    largest: bool,
    /// The rows of the list: the steps from the open folder, the size, and if it is a folder.
    list: Vec<(Vec<String>, u64, bool)>,
    /// Rows of the list that are scrolled away.
    scroll: usize,
    wheel: Wheel,
    line: Line,
    rows: usize,
    section: Option<Section>,
    service: service::State,
    service_busy: bool,
    icon: Option<Image>,
    /// A message at the bottom, and if it is about an update.
    notice: Option<(String, bool)>,
    notice_area: Rect,
    mouse: (f32, f32),
    report_time: bool,
}

impl DiskSpace {
    fn new(cx: Context, canvas: &Canvas, start: Option<PathBuf>, report_time: bool) -> Self {
        let mut app = DiskSpace {
            drives: Vec::new(),
            top: None,
            number: 0,
            progress: Default::default(),
            reading: false,
            tiles: Vec::new(),
            area: Rect::default(),
            stale: true,
            spots: Vec::new(),
            hot: None,
            hot_tile: None,
            largest: false,
            list: Vec::new(),
            scroll: 0,
            wheel: Wheel::default(),
            line: Line::default(),
            rows: 0,
            section: None,
            service: service::State::Working,
            service_busy: false,
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-disk-space.ico")),
            notice: None,
            notice_area: canvas.notice_box(),
            mouse: (0.0, 0.0),
            report_time,
        };
        cx.poster.run(|| Message::Drives(shell::drives()));
        if let Some(path) = start {
            app.read_top(cx, path);
        }
        if !report_time {
            cx.poster.run(|| Message::Update(update::soon()));
        }
        app
    }

    fn read_top(&mut self, cx: Context, path: PathBuf) {
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
        cx.title(&format!("{name} – Fast Disk Space"));
        self.top = Some(Top { path, node: None, instant: false, steps: Vec::new() });
        self.read(cx, true);
        self.moved(cx);
    }

    /// Reads the open folder again. `all`: also when that means walking through a lot.
    fn read(&mut self, cx: Context, all: bool) {
        let Some(top) = &self.top else { return };
        let (steps, path) = (top.steps.clone(), top.path_of(&top.steps));
        // on a whole drive a small file is less than a dot
        let detail = path.parent().is_some();
        if !all && !top.instant && top.open().is_some_and(|n| n.files > 50_000) {
            return;
        }
        self.progress.stop.store(true, Relaxed);
        self.progress = Default::default();
        self.number += 1;
        self.reading = true;
        cx.timer(WALKING, 100);
        let (number, progress) = (self.number, self.progress.clone());
        cx.poster.run(move || Message::Read { number, steps, found: tree::read(&path, detail, &progress) });
    }

    /// Another folder is open.
    fn moved(&mut self, cx: Context) {
        (self.stale, self.scroll, self.hot_tile, self.hot) = (true, 0, None, None);
        cx.redraw();
    }

    fn go(&mut self, cx: Context, steps: Vec<String>) {
        if let Some(top) = &mut self.top
            && top.steps != steps
        {
            top.steps = steps;
            self.moved(cx);
            // what was too small to list from further above can be seen now
            self.read(cx, false);
        }
    }

    fn up(&mut self, cx: Context) {
        match &self.top {
            Some(top) if !top.steps.is_empty() => {
                let steps = top.steps[..top.steps.len() - 1].to_vec();
                self.go(cx, steps);
            }
            Some(top) => match top.path.parent().map(Path::to_path_buf) {
                Some(above) => self.read_top(cx, above),
                None => self.start_page(cx),
            },
            None => {}
        }
    }

    fn start_page(&mut self, cx: Context) {
        self.progress.stop.store(true, Relaxed);
        self.number += 1;
        (self.top, self.reading) = (None, false);
        cx.stop_timer(WALKING);
        cx.title("Fast Disk Space");
        cx.poster.run(|| Message::Drives(shell::drives()));
        self.moved(cx);
    }

    /// The steps to what is under the mouse, from the open folder.
    fn pointed(&self) -> Option<Vec<String>> {
        if let Some(Hit::Row(row)) = self.hot {
            return Some(self.list.get(row)?.0.clone());
        }
        Some(self.tiles.get(self.hot_tile?)?.steps.clone())
    }

    /// Opens a folder that is directly in the open one.
    fn enter(&mut self, cx: Context, name: &str) {
        let Some(top) = &self.top else { return };
        if top.open().is_some_and(|n| n.children.iter().any(|c| c.folder && c.name == name)) {
            let steps = top.steps.iter().cloned().chain([name.to_string()]).collect();
            self.go(cx, steps);
        }
    }

    fn menu(&self, cx: Context) {
        let (Some(steps), Some(top)) = (self.pointed(), &self.top) else { return };
        let Some(node) = top.open().and_then(|n| tree::follow(n, &steps)) else { return };
        let full: Vec<String> = top.steps.iter().chain(&steps).cloned().collect();
        let items = vec![
            Item::info(format!("{}\t{}", node.name.replace('&', "&&"), text::size(node.size))),
            Item::line(),
            Item::new("Open on the map", Command::Enter).symbol("\u{E8E5}").when(node.folder),
            Item::new("Show in its folder", Command::Show).symbol("\u{E838}"),
            Item::new("Copy path", Command::Copy).symbol("\u{E71B}"),
            Item::line(),
            Item::new("Move to the recycle bin\tDel", Command::Recycle).symbol("\u{E74D}"),
        ];
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(command) = window::menu(hwnd, items) {
                poster.post(Message::Chose(command, full));
            }
        });
    }

    fn chose(&mut self, cx: Context, command: Command, steps: Vec<String>) {
        let Some(top) = &self.top else { return };
        let path = top.path_of(&steps);
        match command {
            Command::Enter => self.go(cx, steps),
            Command::Copy => shell::copy_text(&path.to_string_lossy()),
            Command::Show => {
                if !apps::FILES.start([path.as_os_str()]) {
                    cx.poster.run(move || {
                        shell::show_in_folder(&path);
                        Message::Drives(shell::drives())
                    });
                }
            }
            Command::Recycle => {
                let hwnd = cx.hwnd.0 as isize;
                cx.poster.run(move || {
                    let gone = shell::recycle(HWND(hwnd as _), std::slice::from_ref(&path)) && !path.exists();
                    Message::Recycled(path, steps, gone)
                });
            }
        }
    }

    fn notify(&mut self, cx: Context, words: String) {
        self.notice = Some((words, false));
        cx.timer(NOTICE, 6000);
        cx.redraw();
    }

    fn show_section(&mut self, cx: Context, section: Option<Section>) {
        if section.is_some() && self.section.is_none() {
            cx.poster.run(|| Message::Service(service::state()));
            cx.timer(SERVICE, 1000);
        } else if section.is_none() {
            cx.stop_timer(SERVICE);
        }
        (self.section, self.hot, self.hot_tile) = (section, None, None);
        cx.redraw();
    }

    fn press(&mut self, cx: Context, hit: Hit) {
        match hit {
            Hit::Drives => self.start_page(cx),
            Hit::Up => self.up(cx),
            Hit::Again => {
                if self.top.is_some() {
                    self.read(cx, true);
                } else {
                    self.start_page(cx);
                }
            }
            Hit::Settings => self.show_section(cx, Some(Section::General)),
            Hit::Drive(path) => self.read_top(cx, path),
            Hit::Crumb(count) => {
                if let Some(top) = &self.top {
                    let steps = top.steps[..count.min(top.steps.len())].to_vec();
                    self.go(cx, steps);
                }
            }
            Hit::Row(row) => {
                let Some((steps, _, folder)) = self.list.get(row).cloned() else { return };
                if folder {
                    self.enter(cx, &steps[0]);
                } else if self.largest
                    && let Some(top) = &self.top
                {
                    // to the folder the file is in
                    let there = top.steps.iter().chain(&steps[..steps.len() - 1]).cloned().collect();
                    self.go(cx, there);
                }
            }
            Hit::Largest => {
                (self.largest, self.stale) = (!self.largest, true);
                self.scroll = 0;
            }
            Hit::Section(section) => self.show_section(cx, Some(section)),
            Hit::Close => self.show_section(cx, None),
            Hit::Theme(choice) => cx.later(move |_| choice.save()),
            Hit::Service(job) => {
                if !std::mem::replace(&mut self.service_busy, true) {
                    cx.poster.run(move || Message::ServiceDone(service::run(job)));
                }
            }
            Hit::Author => shell::open(update::AUTHOR),
            Hit::Project => shell::open(update::PROJECT),
            Hit::Launcher => apps::open_launcher(),
        }
        cx.redraw();
    }

    fn key(&mut self, cx: Context, key: Key) {
        let next = |app: &Self, back| page::next_spot(&app.spots, app.hot.as_ref(), back);
        match key.code {
            VK_ESCAPE if self.section.is_some() => self.show_section(cx, None),
            VK_TAB => (self.hot, self.hot_tile) = (next(self, key.shift), None),
            VK_RETURN | VK_SPACE => {
                if let Some(hit) = self.hot.clone() {
                    self.press(cx, hit);
                }
            }
            _ if self.section.is_some() => {}
            VK_BACK | VK_ESCAPE => self.up(cx),
            VK_UP | VK_LEFT if key.alt => self.up(cx),
            VK_F5 => self.press(cx, Hit::Again),
            VK_HOME if key.alt => self.start_page(cx),
            VK_OEM_COMMA if key.ctrl => self.press(cx, Hit::Settings),
            VK_APPS => self.menu(cx),
            VK_DELETE => {
                if let (Some(steps), Some(top)) = (self.pointed(), &self.top) {
                    let steps = top.steps.iter().chain(&steps).cloned().collect();
                    self.chose(cx, Command::Recycle, steps);
                }
            }
            _ => return,
        }
        cx.redraw();
    }

    /// Finds what is under the mouse.
    fn point(&mut self, cx: Context) {
        let (x, y) = self.mouse;
        let hot = page::hit(&self.spots, x, y);
        let on_map = hot.is_none() && self.section.is_none() && self.top.is_some();
        // the innermost box comes last
        let tile = if on_map { self.tiles.iter().rposition(|t| inside(&t.area, x, y)) } else { None };
        if (&self.hot, self.hot_tile) != (&hot, tile) {
            (self.hot, self.hot_tile) = (hot, tile);
            cx.redraw();
        }
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Drives(drives) => self.drives = drives,
            Message::Read { number, steps, found } if number == self.number => {
                self.reading = false;
                cx.stop_timer(WALKING);
                let Some(top) = &mut self.top else { return };
                match (found, &mut top.node) {
                    (Some(found), Some(node)) if !steps.is_empty() => tree::replace(node, &steps, found.node),
                    (Some(found), _) => {
                        let mut node = found.node;
                        node.name = top.path.to_string_lossy().into_owned();
                        (top.instant, top.node) = (found.instant, Some(node));
                    }
                    (None, _) => {}
                }
                // the open folder can be gone by now
                while top.node.is_some() && top.open().is_none() {
                    top.steps.pop();
                }
                (self.stale, self.hot_tile) = (true, None);
                if self.report_time {
                    let node = self.top.as_ref().and_then(Top::open).cloned().unwrap_or_default();
                    let (files, size) = (text::count(node.files), text::size(node.size));
                    let took = shell::since_launch();
                    let _ = writeln!(std::io::stdout(), "{files} files, {size}, {took:.0} ms after launch");
                    fast_common::window::leave();
                }
            }
            Message::Read { .. } => {}
            Message::Service(state) => {
                if self.section.is_some() {
                    cx.timer(SERVICE, state.pause());
                }
                self.service = state;
            }
            Message::ServiceDone(result) => {
                self.service_busy = false;
                if let Err(e) = result {
                    self.notify(cx, e);
                }
                cx.poster.run(|| Message::Service(service::state()));
            }
            Message::Update(update::State::Available(version)) => {
                self.notify(cx, format!("Version {version} is available"));
                self.notice.as_mut().unwrap().1 = true;
            }
            Message::Update(_) => {}
            Message::Chose(command, steps) => self.chose(cx, command, steps),
            Message::Recycled(path, steps, true) => {
                // another drive may be shown by now
                let top = self.top.as_mut().filter(|t| t.path_of(&steps) == path);
                if let Some(node) = top.and_then(|t| t.node.as_mut()) {
                    tree::remove(node, &steps);
                }
                (self.stale, self.hot_tile) = (true, None);
                let name = steps.last().cloned().unwrap_or_default();
                self.notify(cx, format!("{name} is in the recycle bin. Empty it to get the space."));
            }
            Message::Recycled(_, _, false) => self.notify(cx, "It was not deleted, or only in part.".into()),
        }
        cx.redraw();
    }

    // ---- drawing ----

    fn paint_bar(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let top = TITLE * d;
        let mut x = 8.0 * d;
        let mut buttons = vec![("\u{E80F}", Hit::Drives), ("\u{E72C}", Hit::Again)];
        if self.top.is_some() {
            buttons.insert(1, ("\u{E74A}", Hit::Up));
        }
        for (symbol, hit) in buttons {
            let area = rect(x, 3.0 * d, x + 34.0 * d, 37.0 * d);
            self.tool(c, symbol, area, hit)?;
            x += 38.0 * d;
        }
        let gear = window::gear(c);
        let right = gear.left;
        self.tool(c, "\u{E713}", gear, Hit::Settings)?;
        x += 8.0 * d;
        let Some(open) = &self.top else {
            return window::name(c, "Fast Disk Space", x / d);
        };
        // the last folders of the path that fit
        let mut names = vec![open.path.to_string_lossy().into_owned()];
        names.extend(open.steps.iter().cloned());
        let last = names.len() - 1;
        let widths: Vec<f32> = names
            .iter()
            .enumerate()
            .map(|(i, n)| Ok(c.measure(n, 13.0, i == last)? + 26.0 * d))
            .collect::<Result<_>>()?;
        let mut first = 0;
        while first < last && widths[first..].iter().sum::<f32>() > right - x {
            first += 1;
        }
        let mut spots = Vec::new();
        for (i, name) in names.iter().enumerate().skip(first) {
            let area = rect(x, 6.0 * d, (x + widths[i] - 10.0 * d).min(right), top - 6.0 * d);
            let hit = Hit::Crumb(i);
            if self.hot.as_ref() == Some(&hit) && i != last {
                c.round_box(area, 7.0, t.raised, 1.0);
            }
            let ink = if i == last { t.text } else { t.dim };
            c.line_in(name, inset(area, 1.0 * d), 13.0, i == last, Align::Centre, ink)?;
            if i != last {
                c.symbol("\u{E76C}", rect(area.right, area.top, area.right + 10.0 * d, area.bottom), 8.0, t.dim)?;
                spots.push((area, hit));
            }
            x += widths[i];
        }
        self.spots.extend(spots);
        Ok(())
    }

    fn tool(&mut self, c: &Canvas, symbol: &str, area: Rect, hit: Hit) -> Result<()> {
        c.round_box(area, CONTROL, c.theme.raised, c.fade("tool", area, self.hot.as_ref() == Some(&hit)));
        c.symbol(symbol, area, 14.0, c.theme.text)?;
        self.spots.push((area, hit));
        Ok(())
    }

    fn paint_drives(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let width = (c.width - 64.0 * d).min(720.0 * d);
        let left = ((c.width - width) / 2.0).round();
        let mut y = 92.0 * d;
        y += c.text("What fills your disk?", left, y, width, 26.0, true, t.text)? + 6.0 * d;
        let words = "Choose a drive. Folders become boxes as large as the space they take.";
        y += c.text(words, left, y, width, 14.0, false, t.dim)? + 26.0 * d;
        let mut spots = Vec::new();
        for drive in &self.drives {
            let area = rect(left, y, left + width, y + 82.0 * d);
            let hit = Hit::Drive(drive.path.clone());
            let hot = self.hot.as_ref() == Some(&hit);
            c.card(area, CARD);
            c.card_shown(area, CARD, c.fade("drive", area, hot));
            let symbol = if drive.removable { "\u{E88E}" } else { "\u{EDA2}" };
            let middle = (area.top + area.bottom) / 2.0;
            let tile = rect(area.left + 16.0 * d, middle - 21.0 * d, area.left + 58.0 * d, middle + 21.0 * d);
            c.tile(symbol, tile, t.tint(if drive.removable { Tint::Orange } else { Tint::Sky }))?;
            let inner = rect(area.left + 72.0 * d, area.top + 14.0 * d, area.right - 20.0 * d, area.top + 36.0 * d);
            let letter = drive.path.to_string_lossy();
            let name = if drive.label.is_empty() { "Drive" } else { &drive.label };
            c.line_in(&format!("{name} ({})", letter.trim_end_matches('\\')), inner, 15.0, true, Align::Left, t.text)?;
            let free = format!("{} free of {}", text::size(drive.free), text::size(drive.total));
            c.line_in(&free, inner, 13.0, false, Align::Right, t.dim)?;
            let used = 1.0 - drive.free as f32 / drive.total.max(1) as f32;
            let bar = rect(inner.left, area.top + 52.0 * d, inner.right, area.top + 60.0 * d);
            c.round_box(bar, 4.0, t.raised, 1.0);
            let full = rect(bar.left, bar.top, bar.left + ((bar.right - bar.left) * used).max(8.0 * d), bar.bottom);
            c.round_box(full, 4.0, if used > 0.9 { t.bad } else { t.accent }, 1.0);
            spots.push((area, hit));
            y += 92.0 * d;
        }
        self.spots.extend(spots);
        Ok(())
    }

    fn paint_map(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let area = rect(10.0 * d, TITLE * d + 4.0 * d, c.width - (SIDE + 10.0) * d, c.height - 34.0 * d);
        let whole = rect(area.left, area.top, c.width - 10.0 * d, area.bottom);
        let Some(top) = &self.top else { return Ok(()) };
        let Some(open) = top.open() else {
            c.card(whole, CARD);
            if self.reading {
                let (files, bytes) = (self.progress.files.load(Relaxed), self.progress.bytes.load(Relaxed));
                let title = format!("Reading {}", top.path.display());
                let words = format!("{} files, {}", text::count(files), text::size(bytes));
                return c.message(whole, &title, if files == 0 { "One moment…" } else { &words });
            }
            return c.message(whole, "This folder can't be read", "It is gone, or it belongs to another user.");
        };
        if open.children.is_empty() {
            c.card(whole, CARD);
            return c.message(whole, "Nothing here takes space", "The folder is empty, or closed to you.");
        }
        if self.stale || self.area != area {
            self.tiles = map::lay_out(open, area, d);
            self.list = if self.largest {
                tree::largest(open, 200).into_iter().map(|(steps, size)| (steps, size, false)).collect()
            } else {
                open.children.iter().map(|c| (vec![c.name.clone()], c.size, c.folder)).collect()
            };
            (self.stale, self.area, self.hot_tile) = (false, area, None);
        }
        for (at, tile) in self.tiles.iter().enumerate() {
            let hot = self.hot_tile == Some(at);
            let small = (tile.area.right - tile.area.left).min(tile.area.bottom - tile.area.top) < 12.0 * d;
            let radius = if small { 1.5 } else { 4.0 };
            match tile.kind {
                Some(kind) => {
                    c.round_box(tile.area, radius, kind.colour(t.dark), if hot { 1.0 } else { 0.86 });
                    let (width, height) = (tile.area.right - tile.area.left, tile.area.bottom - tile.area.top);
                    if width > 60.0 * d && height > 22.0 * d {
                        let name = tile.steps.last().map_or("", |s| s);
                        let line = rect(
                            tile.area.left + 7.0 * d,
                            tile.area.top + 3.0 * d,
                            tile.area.right - 5.0 * d,
                            tile.area.top + 21.0 * d,
                        );
                        // on every one of the colours white is hard to read somewhere, near-black is not
                        let ink = if kind == Kind::Other && t.dark { 0xffffff } else { 0x0b0d12 };
                        c.line_in(name, line, 12.0, true, Align::Left, ink)?;
                        if height > 42.0 * d {
                            let below = rect(line.left, line.bottom, line.right, line.bottom + 17.0 * d);
                            c.line_in(&text::size(tile.size), below, 11.0, false, Align::Left, ink)?;
                        }
                    }
                }
                None => {
                    // deeper folders alternate, so that their edges can be seen
                    let shade = if tile.steps.len() % 2 == 1 { t.surface } else { t.raised };
                    c.round_box(tile.area, radius, shade, 1.0);
                    if tile.headed {
                        let line = rect(
                            tile.area.left + 8.0 * d,
                            tile.area.top + 2.0 * d,
                            tile.area.right - 7.0 * d,
                            tile.area.top + 21.0 * d,
                        );
                        let size = text::size(tile.size);
                        let room = c.measure(&size, 11.0, false)?;
                        let name = tile.steps.last().map_or("", |s| s);
                        let wide = line.right - line.left > room + 70.0 * d;
                        if wide {
                            c.line_in(&size, line, 11.0, false, Align::Right, t.dim)?;
                        }
                        let end = if wide { line.right - room - 6.0 * d } else { line.right };
                        c.line_in(name, rect(line.left, line.top, end, line.bottom), 12.0, true, Align::Left, t.text)?;
                    }
                }
            }
        }
        // the box under the mouse, and the folder a click would open
        if let Some(tile) = self.hot_tile.and_then(|i| self.tiles.get(i)) {
            let opens = self.tiles.iter().find(|o| o.steps == tile.steps[..1] && o.kind.is_none());
            for (outlined, rgb) in [(opens, t.accent), (Some(tile), t.text)] {
                if let Some(o) = outlined {
                    c.outline(o.area, 4.0, rgb);
                }
            }
        }
        Ok(())
    }

    /// The list on the right: the same as the map in words and numbers.
    fn paint_side(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let Some(open) = self.top.as_ref().and_then(Top::open).filter(|n| !n.children.is_empty()) else {
            return Ok(());
        };
        let area = rect(c.width - SIDE * d, TITLE * d + 4.0 * d, c.width - 10.0 * d, c.height - 34.0 * d);
        c.card(area, CARD);
        let (left, right) = (area.left + 16.0 * d, area.right - 16.0 * d);
        let mut y = area.top + 14.0 * d;
        c.text(&text::size(open.size), left, y, right - left, 24.0, true, t.text)?;
        let mut spots = Vec::new();
        let words = if self.largest { "Folders" } else { "Largest files" };
        let wide = c.measure(words, 12.0, true)? + 20.0 * d;
        let button = rect(right - wide, y + 3.0 * d, right, y + 31.0 * d);
        let hot = self.hot == Some(Hit::Largest);
        c.round_box(button, 7.0, if hot { t.line } else { t.raised }, 1.0);
        c.line_in(words, button, 12.0, true, Align::Centre, t.text)?;
        spots.push((button, Hit::Largest));
        y += 36.0 * d;
        c.text(&format!("in {}", text::plural(open.files, "file")), left, y, right - left, 13.0, false, t.dim)?;
        y += 30.0 * d;
        for (kind, name) in Kind::ALL {
            c.round_box(rect(left, y + 4.0 * d, left + 11.0 * d, y + 15.0 * d), 3.0, kind.colour(t.dark), 1.0);
            c.line_in(name, rect(left + 20.0 * d, y, right, y + 19.0 * d), 12.0, false, Align::Left, t.dim)?;
            y += 21.0 * d;
        }
        y += 8.0 * d;
        c.fill(rect(area.left, y, area.right, y + 1.0), t.line, 1.0);
        y += 6.0 * d;
        let y0 = y;
        self.rows = ((area.bottom - y - 4.0 * d) / (ROW * d)).max(0.0) as usize;
        self.scroll = self.scroll.min(self.list.len().saturating_sub(self.rows));
        let pointed = self.hot_tile.and_then(|i| self.tiles.get(i)).map(|t| &t.steps);
        let roll = c.roll(("list", &self.top.as_ref().map(|t| &t.steps)), self.scroll, ROW * d);
        let clip = c.clip(rect(area.left, y0, area.right, area.bottom - 4.0 * d));
        let first = spots.len();
        y -= roll.up;
        for (row, (steps, bytes, folder)) in self.list.iter().enumerate().skip(roll.first).take(self.rows + 1) {
            let (Some(name), folder) = (steps.last(), *folder) else { continue };
            let line = rect(area.left + 6.0 * d, y, area.right - 6.0 * d, y + ROW * d);
            // a folder also stands for what is in it
            if self.hot == Some(Hit::Row(row)) || pointed.is_some_and(|p| p.starts_with(steps)) {
                c.round_box(line, 8.0, t.raised, 1.0);
            }
            let words = rect(left, y + 5.0 * d, right, y + 25.0 * d);
            let size = text::size(*bytes);
            c.line_in(&size, words, 12.0, false, Align::Right, t.dim)?;
            let end = right - c.measure(&size, 12.0, false)? - 10.0 * d;
            let mut start = left;
            if folder {
                c.symbol("\u{ED25}", rect(left - 2.0 * d, words.top, left + 16.0 * d, words.bottom), 12.0, t.dim)?;
                start += 22.0 * d;
            }
            c.line_in(name, rect(start, words.top, end, words.bottom), 13.0, folder, Align::Left, t.text)?;
            let bar = rect(left, y + 31.0 * d, right, y + 35.0 * d);
            let part = (*bytes as f32 / open.size.max(1) as f32).min(1.0);
            c.round_box(bar, 2.0, t.line, 1.0);
            let colour = if folder { t.accent } else { Kind::of(name).colour(t.dark) };
            c.round_box(
                rect(bar.left, bar.top, bar.left + ((right - left) * part).max(4.0 * d), bar.bottom),
                2.0,
                colour,
                1.0,
            );
            spots.push((line, Hit::Row(row)));
            y += ROW * d;
        }
        drop(clip);
        page::within(&mut spots, first, rect(area.left, y0, area.right, area.bottom - 4.0 * d));
        self.spots.extend(spots);
        let (count, list) = (self.list.len(), rect(area.left, y0, area.right, area.bottom - 4.0 * d));
        let most = count.saturating_sub(self.rows).max(1) as f32;
        let shown = self.rows as f32 / count as f32;
        self.line.draw(c, list, area.right - 7.0 * d, shown, roll.at / most, t.dim);
        Ok(())
    }

    /// The line at the bottom: what is under the mouse, or where all this comes from.
    fn paint_status(&self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let line = rect(20.0 * d, c.height - 32.0 * d, c.width - 20.0 * d, c.height - 4.0 * d);
        let Some(top) = &self.top else { return Ok(()) };
        let node = self.pointed().and_then(|steps| Some((tree::follow(top.open()?, &steps)?, steps)));
        let (left, right) = if let Some((node, steps)) = node {
            let path = top.path_of(&top.steps).join(steps.iter().collect::<PathBuf>());
            let part = 100.0 * node.size as f64 / top.open().map_or(1, |o| o.size.max(1)) as f64;
            let files = if node.folder { format!("{} files · ", text::count(node.files)) } else { String::new() };
            (path.display().to_string(), format!("{files}{} · {part:.1}%", text::size(node.size)))
        } else {
            let closed = self.progress.closed.load(Relaxed);
            let words = if self.reading && top.node.is_some() {
                "Looking closer…".to_string()
            } else if closed > 0 {
                format!("{} folders are closed to you and not counted", text::count(closed))
            } else {
                String::new()
            };
            let hint = if top.node.is_some() { "Click to go into a folder, right-click for more" } else { "" };
            (hint.to_string(), words)
        };
        let room = c.measure(&right, 12.0, false)?;
        c.line_in(&right, line, 12.0, false, Align::Right, t.dim)?;
        let left_area = rect(line.left, line.top, line.right - room - 16.0 * d, line.bottom);
        c.line_in(&left, left_area, 12.0, false, Align::Left, t.dim)
    }

    fn paint_settings(&mut self, c: &Canvas, section: Section) -> Result<()> {
        let tabs = [
            (Section::General, "\u{E713}", "General"),
            (Section::Search, "\u{E721}", "Instant search"),
            (Section::About, "\u{EB52}", "About"),
        ];
        let tabs = tabs.map(|(s, symbol, name)| TabItem { symbol, name, open: s == section, action: Hit::Section(s) });
        let top = TITLE * c.dpi;
        let mut p = Page::new(c, "Settings", &tabs, self.hot.clone(), top, Some(Hit::Close), Hit::Author)?;
        p.scrolled(section as u32, |p| {
        match section {
            Section::General => {
                p.title("General")?;
                p.theme(Hit::Theme)?;
                p.card(
                    "What is counted",
                    "The space files take on this disk. Files that are only in the cloud take none, and links are not followed.",
                    0.0,
                )?;
                p.card(
                    "Deleting",
                    "Only ever to the recycle bin. If something is too large for it, Windows asks you first.",
                    0.0,
                )?;
            }
            Section::Search => {
                p.title("Instant search")?;
                p.service(&self.service, self.service_busy, Hit::Service)?;
                p.card(
                    "What it does here",
                    "While it is on, the map of a whole drive is there at once. Without it the folders are read one by one, \
                     which takes a while on a full disk.",
                    0.0,
                )?;
            }
            Section::About => p.about(
                "Fast Disk Space",
                "See it, then decide",
                "rayon and windows-rs. The map is a squarified treemap after Bruls, Huizing and van Wijk.",
                self.icon.as_ref(),
                [Hit::Author, Hit::Project, Hit::Launcher],
            )?,
        }
        Ok(())
        })?;
        self.spots = p.spots;
        Ok(())
    }
}

impl DiskSpace {
    /// How many things the list has.
    fn listed(&self) -> usize {
        self.list.len()
    }

    fn scroll_to(&mut self, cx: Context, part: f32) {
        self.scroll = (part * self.listed().saturating_sub(self.rows) as f32).round() as usize;
        cx.redraw();
    }
}

impl App for DiskSpace {
    type Message = Message;

    fn draw(&mut self, c: &Canvas) -> Result<()> {
        self.spots.clear();
        self.notice_area = c.notice_box();
        if let Some(section) = self.section {
            self.paint_settings(c, section)?;
        } else {
            self.paint_bar(c)?;
            if self.top.is_some() {
                self.paint_map(c)?;
                self.paint_side(c)?;
                self.paint_status(c)?;
            } else {
                self.paint_drives(c)?;
            }
        }
        match &self.notice {
            Some((words, _)) => c.notice(words),
            None => Ok(()),
        }
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        match event {
            Event::Key(key) => self.key(cx, key),
            Event::Move(x, y) => {
                self.mouse = (x, y);
                if let Some(at) = self.line.drag(y) {
                    return self.scroll_to(cx, at);
                }
                if self.line.point(x, y) {
                    cx.redraw();
                }
                self.point(cx);
            }
            Event::Up { button: Button::Left, .. } if self.line.let_go() => {
                cx.release();
                cx.redraw();
            }
            Event::Lost => {
                self.line.let_go();
            }
            Event::Leave => {
                self.line.point(-1.0, -1.0);
                (self.hot, self.hot_tile) = (None, None);
                cx.redraw();
            }
            Event::Down { button, x, y, .. } => {
                self.mouse = (x, y);
                self.point(cx);
                match button {
                    Button::Back if self.section.is_some() => self.show_section(cx, None),
                    Button::Back => self.up(cx),
                    Button::Left => {
                        if self.notice.as_ref().is_some_and(|n| n.1) && inside(&self.notice_area, x, y) {
                            self.notice = None;
                            return apps::open_launcher();
                        }
                        let listed = self.section.is_none() && self.top.is_some();
                        if let Some(at) = self.line.grab(x, y).filter(|_| listed) {
                            cx.capture();
                            return self.scroll_to(cx, at);
                        }
                        if let Some(hit) = self.hot.clone() {
                            self.press(cx, hit);
                        } else if let Some(name) = self.pointed().and_then(|s| s.into_iter().next()) {
                            self.enter(cx, &name);
                        }
                    }
                    _ => {}
                }
            }
            Event::Up { button: Button::Right, .. } if self.section.is_none() => self.menu(cx),
            Event::Wheel { by, .. } if self.section.is_none() => {
                self.scroll = self.wheel.scroll(by, self.scroll, self.listed(), self.rows);
                cx.redraw();
            }
            Event::Timer(NOTICE) => {
                cx.stop_timer(NOTICE);
                self.notice = None;
                cx.redraw();
            }
            Event::Timer(SERVICE) => {
                if !self.service_busy {
                    cx.poster.run(|| Message::Service(service::state()));
                }
            }
            Event::Timer(WALKING) => cx.redraw(),
            Event::Message(message) => self.receive(cx, message),
            _ => {}
        }
    }

    fn draggable(&self, x: f32, y: f32) -> bool {
        page::hit(&self.spots, x, y).is_none()
    }
}

fn main() {
    let mut arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let report_time = arguments.first().is_some_and(|a| a == "--time");
    if report_time {
        arguments.remove(0);
    }
    let start = arguments.first().map(|a| {
        // "C:\" arrives as C:" because \" means a quotation mark
        let text = a.to_string_lossy().trim_end_matches('"').to_string();
        let text = if text.ends_with(':') { text + "\\" } else { text };
        std::path::absolute(&text).unwrap_or(text.into())
    });
    let options = Options { name: "Fast Disk Space", key: KEY, size: (1180, 760), smallest: (760, 480), video: false };
    window::run(options, |cx, canvas| DiskSpace::new(cx, canvas, start, report_time))
}
