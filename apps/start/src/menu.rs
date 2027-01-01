//! The Start menu itself: a window that is always there, hidden, and is only put on the screen. What it shows was read
//! before, so it opens at once.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use fast_common::canvas::{Align, CONTROL, Canvas, Image, PANEL, Rect, inset, inside, rect};
use fast_common::glow::Look;
use fast_common::page::{self, Spot};
use fast_common::pictures::{self, Pictures};
use fast_common::scroll::Line as Scroll;
use fast_common::search::{self, Reply, Request, Sort};
use fast_common::shell::{self, Pixels};
use fast_common::text::{Edited, Field};
use fast_common::theme;
use fast_common::window::{self, App, Button, Buttons, Cx, Event, Item, Key, Options};
use fast_common::{apps, registry, text};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Pictures};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, Result};

use crate::hooks::{self, Heard};
use crate::power::{self, Power};
use crate::programs::{self, Document, Program};
use crate::{KEY, find, old};

/// The room around the panel for its shadow, and how far the picture of the user stands out above it, at 96 dpi.
const SHADOW: f32 = 18.0;
const ABOVE: f32 = 30.0;
/// The panel.
const WIDTH: f32 = 420.0;
const HEIGHT: f32 = 524.0;
/// Where the right column begins, and the strip at the bottom.
const COLUMN: f32 = 266.0;
const STRIP: f32 = 56.0;
const PAD: f32 = 8.0;
/// Rows of the first page, of the other lists, and of the right column.
const BIG: f32 = 38.0;
const SMALL: f32 = 34.0;
const PLACE: f32 = 36.0;
/// So many files are shown, chosen from so many.
const FILES: usize = 7;
/// Until the menu is really in front, news about other windows is not believed.
const SETTLED: Duration = Duration::from_millis(250);
const ASKED: u32 = 80;
/// The timer that gives memory back once the menu was hidden for a while.
const REST: usize = 1;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Documents,
    Downloads,
    Pictures,
    Recent,
    Computer,
    Control,
    Settings,
    Run,
}

const PLACES: [&[(Place, &str)]; 3] = [
    &[(Place::Documents, "Documents"), (Place::Downloads, "Downloads"), (Place::Pictures, "Pictures")],
    &[(Place::Recent, "Recent Items"), (Place::Computer, "This PC")],
    &[(Place::Control, "Control Panel"), (Place::Settings, "Settings"), (Place::Run, "Run…")],
];

impl Place {
    /// What Windows has an icon for, and a symbol for as long as that isn't there.
    fn icon(self) -> (&'static str, &'static str) {
        match self {
            Place::Documents => ("shell:Personal", "\u{E8A5}"),
            Place::Downloads => ("shell:Downloads", "\u{E896}"),
            Place::Pictures => ("shell:My Pictures", "\u{E91B}"),
            Place::Recent => ("shell:Recent", "\u{E823}"),
            Place::Computer => ("shell:MyComputerFolder", "\u{E7F8}"),
            Place::Control => ("shell:ControlPanelFolder", "\u{E9E9}"),
            Place::Settings => (
                "shell:AppsFolder\\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
                "\u{E713}",
            ),
            Place::Run => ("shell:::{2559a1f3-21d7-11d4-bdaf-00c04f60b9f0}", "\u{E756}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    /// By what Windows calls it.
    Program(String),
    /// The arrow behind it: what was opened with it.
    Documents(String),
    AllPrograms,
    Back,
    Setting(&'static str),
    File(String),
    /// A program with arguments, as in Windows' Run window.
    Command(String),
    /// Everything that was found, in Fast Files.
    MoreFiles,
    Place(Place),
    User,
    ShutDown,
    PowerMenu,
    Search,
}

#[derive(Clone, Debug)]
pub enum Choice {
    Open(bool),
    Pin(bool),
    Up,
    Down,
    ShowFile,
    Properties,
    Uninstall,
    Document(String),
    Power(Power),
    Account,
    /// Ctrl and this key, in the search.
    Edit(VIRTUAL_KEY),
}

pub enum Message {
    Heard(Heard),
    Programs(Vec<Program>),
    Documents(HashMap<String, Vec<Document>>),
    Recent(Vec<Document>),
    Picture(pictures::Key, Option<Pixels>),
    User(Option<Pixels>),
    /// The answer to the question with this number.
    Files(u32, Vec<search::Item>),
    /// What was typed for this question begins with something on a disk that exists.
    Exists(u32, String),
    Chose(Choice, String),
}

type Context<'a> = &'a Cx<Message>;

#[derive(Clone, Copy, PartialEq)]
enum View {
    Home,
    All,
}

/// The colours of Windows 11's own menus.
struct Colours {
    panel: u32,
    edge: u32,
    hover: u32,
    line: u32,
    field: u32,
    text: u32,
    dim: u32,
}

const DARK: Colours = Colours {
    panel: theme::DARK.surface,
    edge: 0x3a3a4a,
    hover: theme::DARK.raised,
    line: theme::DARK.line,
    field: 0x232330,
    text: theme::DARK.text,
    dim: theme::DARK.dim,
};
const LIGHT: Colours = Colours {
    panel: theme::LIGHT.background,
    edge: 0xcbc8da,
    hover: theme::LIGHT.raised,
    line: theme::LIGHT.line,
    field: theme::LIGHT.surface,
    text: theme::LIGHT.text,
    dim: theme::LIGHT.dim,
};

/// One line of a list.
enum Line {
    Heading(String),
    Separator,
    Program(usize),
    Setting(&'static str, &'static str),
    File(search::Item),
    Command(String),
    MoreFiles,
    Nothing,
}

pub struct Menu {
    open: bool,
    /// When it was hidden last: a click that hid it must not open it again.
    hidden: Instant,
    shown: Instant,
    view: View,
    all: Vec<Program>,
    read: Option<Instant>,
    pinned: Vec<String>,
    documents: HashMap<String, Vec<Document>>,
    recent: Vec<Document>,
    pictures: Pictures,
    arrived: Vec<(pictures::Key, Option<Pixels>)>,
    user: Option<Image>,
    user_pixels: Option<Pixels>,
    field: Field,
    /// The number of the last question to the search service, and what it found.
    question: u32,
    files: Vec<search::Item>,
    exists: Option<String>,
    lines: Vec<Line>,
    scroll: f32,
    /// How far it can be scrolled, known once it was drawn.
    most: f32,
    line: Scroll,
    /// Where the mouse was last. Windows also says that it "moved" when only the window did.
    mouse: (f32, f32),
    /// What the button went down on: it counts once the button is up again, on the same thing.
    pressed: Option<Hit>,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    /// The keyboard chose it, so it has to be on screen.
    chosen: bool,
    panel: Rect,
    dpi: f32,
    /// Milliseconds from the key to the picture, for `--time`.
    asked: Option<Instant>,
    mode: Mode,
}

/// How it is started.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    /// Waits for the Windows key.
    Stay,
    /// Opens at once, says how long that took and ends.
    Time,
    /// Opens at once and stays, without hearing any key: to look at it.
    Look,
}

fn load_pinned() -> Vec<String> {
    let kept = registry::read_text(KEY, "Pinned").unwrap_or_default();
    kept.lines().filter(|l| !l.is_empty()).map(String::from).collect()
}

/// The user's picture, cut out round.
fn user_picture() -> Option<Pixels> {
    let sid = crate::power::user()?;
    let key = format!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\AccountPicture\\Users\\{sid}");
    let machine = windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    let path = ["Image192", "Image208", "Image96", "Image448"]
        .iter()
        .find_map(|n| registry::text_of(machine, &key, n).filter(|p| Path::new(p).exists()))?;
    let (width, height, mut data) = pictures::preview(&path, 128)?;
    let side = width.min(height) as f32;
    for (i, pixel) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = ((i as u32 % width) as f32 + 0.5, (i as u32 / width) as f32 + 0.5);
        let away = ((x - width as f32 / 2.0).powi(2) + (y - height as f32 / 2.0).powi(2)).sqrt();
        let part = (side / 2.0 - away).clamp(0.0, 1.0);
        pixel.iter_mut().for_each(|v| *v = (*v as f32 * part) as u8);
    }
    Some((width, height, data))
}

/// Runs something of Windows' shell on a thread of its own.
fn aside(work: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        work();
    });
}

/// Opens one of the user's own folders.
fn open_folder(id: &'static GUID) {
    aside(|| {
        let Some(path) = shell::known_folder(id) else { return };
        if !apps::FILES.start([&path]) {
            programs::open(&path.to_string_lossy(), "", false);
        }
    });
}

/// Where the window goes: next to the Start button, or in the middle where that is in the middle.
fn place(taskbar: Option<RECT>, button: Option<RECT>) -> RECT {
    unsafe {
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let near = button.or(taskbar);
        let screen = match near {
            Some(n) => MonitorFromRect(&n, MONITOR_DEFAULTTONEAREST),
            None => MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST),
        };
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(screen, &mut info);
        let (mut dpi, mut other) = (96, 96);
        let _ = GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &mut dpi, &mut other);
        area(info.rcMonitor, info.rcWork, near, dpi as f32 / 96.0)
    }
}

fn area(screen: RECT, work: RECT, button: Option<RECT>, d: f32) -> RECT {
    let (shadow, gap) = ((SHADOW * d) as i32, (8.0 * d) as i32);
    let width = ((WIDTH + 2.0 * SHADOW) * d) as i32;
    // a taskbar that hides itself takes nothing from the work area: stay above its button
    let button =
        button.unwrap_or(RECT { left: screen.left, right: screen.left, top: work.bottom, bottom: screen.bottom });
    let at_top = button.bottom <= (screen.top + screen.bottom) / 2 && button.bottom - button.top < 200;
    let (top, bottom) = if at_top {
        (work.top.max(button.bottom), work.bottom)
    } else if button.top > (screen.top + screen.bottom) / 2 {
        (work.top, work.bottom.min(button.top))
    } else {
        (work.top, work.bottom) // at a side
    };
    let height = ((HEIGHT + ABOVE + 2.0 * SHADOW) * d) as i32;
    let height = height.min(bottom - top + 2 * shadow - gap);
    let middle = (button.left + button.right) / 2;
    let across = screen.right - screen.left;
    let left = if middle > screen.left + across / 5 && middle < screen.right - across / 5 {
        screen.left + (across - width) / 2
    } else if middle >= screen.right - across / 5 {
        work.right - width + shadow - gap
    } else {
        work.left - shadow + gap
    };
    let top = if at_top { top - shadow + gap - (ABOVE * d) as i32 / 2 } else { bottom - height + shadow - gap };
    RECT { left, top, right: left + width, bottom: top + height }
}

impl Menu {
    fn new(cx: Context, mode: Mode) -> Self {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        hooks::TASKS.store(crate::wants_tasks(), Relaxed);
        if mode == Mode::Stay && crate::replaces() {
            old::REPLACED.store(true, Relaxed);
            aside(old::end);
        }
        let poster = cx.poster.clone();
        if mode == Mode::Stay {
            hooks::listen(move |heard| {
                poster.post(Message::Heard(heard));
            });
        }
        let poster = cx.poster.clone();
        let loaded = move |key, pixels| {
            poster.post(Message::Picture(key, pixels));
        };
        let mut menu = Menu {
            open: false,
            hidden: Instant::now(),
            shown: Instant::now(),
            view: View::Home,
            all: Vec::new(),
            read: None,
            pinned: load_pinned(),
            documents: HashMap::new(),
            recent: Vec::new(),
            pictures: Pictures::new(2, loaded),
            arrived: Vec::new(),
            user: None,
            user_pixels: None,
            field: Field::default(),
            question: 0,
            files: Vec::new(),
            exists: None,
            lines: Vec::new(),
            scroll: 0.0,
            most: 0.0,
            line: Scroll::default(),
            mouse: (-1.0, -1.0),
            pressed: None,
            spots: Vec::new(),
            hot: None,
            chosen: false,
            panel: Rect::default(),
            dpi: 1.0,
            asked: None,
            mode,
        };
        cx.poster.run(|| {
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            Message::User(user_picture())
        });
        menu.refresh(cx);
        menu
    }

    /// Reads the apps again, unless that was just done.
    fn refresh(&mut self, cx: Context) {
        if self.read.is_some_and(|r| r.elapsed() < Duration::from_secs(20)) {
            return;
        }
        self.read = Some(Instant::now());
        let poster = cx.poster.clone();
        let pinned = self.pinned.clone();
        aside(move || {
            let all = programs::list();
            let shown = programs::favourites(&all, &pinned, 12);
            let ids = pinned.iter().cloned().chain(shown.iter().map(|p| p.id.clone()));
            let ids: Vec<String> = ids.take(14).collect();
            poster.post(Message::Programs(all));
            poster.post(Message::Recent(programs::recent(15)));
            let with = |id: String| Some((id.clone(), programs::documents(&id, 12))).filter(|d| !d.1.is_empty());
            poster.post(Message::Documents(ids.into_iter().filter_map(with).collect()));
        });
    }

    fn show(&mut self, cx: Context, button: Option<RECT>) {
        (self.open, self.view, self.scroll, self.hot) = (true, View::Home, 0.0, None);
        hooks::OPEN.store(true, Relaxed);
        (self.asked, self.shown) = (Some(Instant::now()), Instant::now());
        self.pressed = None;
        self.field = Field::default();
        self.files.clear();
        self.exists = None;
        self.question = self.question.wrapping_add(1); // answers from last time are late
        self.pinned = load_pinned(); // the settings may have changed them
        self.arrange();
        self.refresh(cx);
        cx.later(move |hwnd| {
            let (bar, start) = if button.is_some() { (None, None) } else { hooks::at_the_mouse() };
            window::show_popup(hwnd, place(bar, button.or(start)));
        });
    }

    fn hide(&mut self, cx: Context) {
        hooks::OPEN.store(false, Relaxed);
        // whatever happened, what can be seen can be closed
        if std::mem::replace(&mut self.open, false) || unsafe { IsWindowVisible(cx.hwnd) }.as_bool() {
            self.hidden = Instant::now();
            if self.field.let_go() {
                cx.release();
            }
            cx.later(|hwnd| {
                let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            });
            cx.timer(REST, 20_000);
        }
    }

    fn program(&self, id: &str) -> Option<&Program> {
        self.all.iter().find(|p| p.id == id)
    }

    /// Is something typed? Spaces alone mean nothing.
    fn searching(&self) -> bool {
        !self.field.text().trim().is_empty()
    }

    /// Makes the lines that are shown now.
    fn arrange(&mut self) {
        let typed = self.field.text();
        let at = |p: &Program| self.all.iter().position(|q| q.id == p.id);
        let mut lines = Vec::new();
        if !typed.trim().is_empty() {
            let (command, arguments) = find::split_command(&typed);
            let found = find::programs(&self.all, &typed, shell::now(), if self.files.is_empty() { 9 } else { 6 });
            let pages = find::settings(&typed, 3);
            // whoever writes down a place that exists means that, not an app with a similar name
            let mut after = Vec::new();
            let place = power::is_path(command) && self.runs(command);
            let run = [Line::Heading("Run".into()), Line::Command(typed.trim().into())];
            if place {
                lines.extend(run);
            } else if (found.is_empty() || !arguments.is_empty()) && self.runs(command) {
                after.extend(run);
            }
            if !found.is_empty() {
                lines.push(Line::Heading("Apps".into()));
                lines.extend(found.iter().filter_map(|p| at(p)).map(Line::Program));
            }
            // an app by its name is above already; with arguments, or without an app, it is a command
            lines.append(&mut after);
            if !pages.is_empty() {
                lines.push(Line::Heading("Settings".into()));
                lines.extend(pages.iter().map(|p| Line::Setting(p.0, p.2)));
            }
            if !self.files.is_empty() {
                lines.push(Line::Heading("Files".into()));
                lines.extend(self.files.iter().take(FILES).cloned().map(Line::File));
                if self.files.len() > FILES && apps::FILES.path().is_some() {
                    lines.push(Line::MoreFiles);
                }
            }
            if lines.is_empty() {
                lines.push(Line::Nothing);
            }
        } else if self.view == View::All {
            let mut letter = None;
            for (i, p) in self.all.iter().enumerate().filter(|p| !p.1.minor) {
                let first = p.folded.chars().next().filter(|c| c.is_alphabetic()).map(|c| c.to_ascii_uppercase());
                if letter != Some(first) {
                    letter = Some(first);
                    lines.push(Line::Heading(first.map_or("&".into(), String::from)));
                }
                lines.push(Line::Program(i));
            }
        } else {
            let pinned: Vec<usize> = self.pinned.iter().filter_map(|id| self.program(id)).filter_map(at).collect();
            let room = 11usize.saturating_sub(pinned.len());
            let others: Vec<usize> =
                programs::favourites(&self.all, &self.pinned, room).into_iter().filter_map(at).collect();
            let both = !pinned.is_empty() && !others.is_empty();
            lines.extend(pinned.into_iter().map(Line::Program));
            if both {
                lines.push(Line::Separator);
            }
            lines.extend(others.into_iter().map(Line::Program));
        }
        self.lines = lines;
    }

    fn runs(&self, command: &str) -> bool {
        if power::is_path(command) { self.exists.as_deref() == Some(command) } else { power::runs(command) }
    }

    fn typed(&mut self, cx: Context) {
        (self.scroll, self.view) = (0.0, View::Home);
        self.question = self.question.wrapping_add(1);
        let (number, query) = (self.question, self.field.text().trim().to_string());
        let command = find::split_command(&query).0.to_string();
        if power::is_path(&command) && !self.runs(&command) {
            let poster = cx.poster.clone();
            std::thread::spawn(move || {
                if power::runs(&command) {
                    poster.post(Message::Exists(number, command));
                }
            });
        }
        if query.chars().count() < 2 || !crate::wants_files() {
            self.files.clear();
        } else {
            cx.poster.run(move || {
                let request =
                    Request::Search { query, folder: String::new(), sort: Sort::Rank, descending: false, limit: ASKED };
                let Ok(Reply::Found { items, .. }) = search::ask(&request) else {
                    return Message::Files(number, Vec::new());
                };
                // shortcuts in the Start menu are the apps again
                let mut items: Vec<_> = items
                    .into_iter()
                    .filter(|i| !["\\Start Menu\\", "\\WinSxS\\"].iter().any(|p| i.path.contains(p)))
                    .collect();
                items.sort_by_cached_key(|i| find::is_inner(&i.path));
                Message::Files(number, items)
            });
        }
        self.arrange();
        self.choose_first();
    }

    /// Enter opens the best one.
    fn choose_first(&mut self) {
        self.hot = if !self.searching() { None } else { self.lines.iter().find_map(|l| self.hit_of(l)) };
        self.chosen = true;
    }

    /// Something more was found. What the user chose stays chosen.
    fn found(&mut self) {
        let first = self.lines.iter().find_map(|l| self.hit_of(l));
        self.arrange();
        if self.hot.is_none() || self.hot == first {
            self.choose_first();
        }
    }

    fn hit_of(&self, line: &Line) -> Option<Hit> {
        Some(match line {
            Line::Program(i) => Hit::Program(self.all.get(*i)?.id.clone()),
            Line::Setting(_, place) => Hit::Setting(place),
            Line::File(item) => Hit::File(item.path.clone()),
            Line::Command(text) => Hit::Command(text.clone()),
            Line::MoreFiles => Hit::MoreFiles,
            _ => return None,
        })
    }

    fn press(&mut self, cx: Context, hit: Hit, administrator: bool) {
        let ask = |items: Vec<Item<Choice>>| {
            let poster = cx.poster.clone();
            cx.later(move |hwnd| {
                if let Some(choice) = window::menu(hwnd, items) {
                    poster.post(Message::Chose(choice, String::new()));
                }
            });
        };
        match hit {
            Hit::Program(id) => {
                let place = self.program(&id).map(|p| p.place.clone());
                if let Some(place) = place {
                    aside(move || programs::open(&place, "", administrator));
                }
                self.read = None; // it is used once more now
            }
            Hit::Documents(id) => {
                let documents = self.documents.get(&id).cloned().unwrap_or_default();
                let item = |d: Document| Item::new(d.name.replace('&', "&&"), Choice::Document(d.path));
                return ask(documents.into_iter().map(item).collect());
            }
            Hit::AllPrograms => {
                (self.view, self.scroll, self.hot) = (View::All, 0.0, None);
                self.arrange();
                return cx.redraw();
            }
            Hit::Back => {
                (self.view, self.scroll, self.hot) = (View::Home, 0.0, None);
                self.arrange();
                return cx.redraw();
            }
            Hit::Setting(place) => aside(move || programs::open(place, "", false)),
            // a drive that sleeps, or one in the network, takes a while to say what it is
            Hit::File(path) => aside(move || {
                if !Path::new(&path).is_dir() || !apps::FILES.start([&path]) {
                    programs::open(&path, "", administrator);
                }
            }),
            Hit::Command(text) => {
                aside(move || {
                    let (program, arguments) = find::split_command(&text);
                    programs::open(program, arguments, administrator);
                });
            }
            Hit::MoreFiles => {
                let words = self.field.text();
                aside(move || {
                    apps::FILES.start(["--find", words.trim()]);
                });
            }
            Hit::Place(Place::Recent) => {
                let item = |d: &Document| Item::new(d.name.replace('&', "&&"), Choice::Document(d.path.clone()));
                let mut items: Vec<_> = self.recent.iter().map(item).collect();
                if items.is_empty() {
                    items.push(Item::info("Nothing was opened lately"));
                }
                return ask(items);
            }
            Hit::Place(place) => match place {
                Place::Documents => open_folder(&FOLDERID_Documents),
                Place::Downloads => open_folder(&FOLDERID_Downloads),
                Place::Pictures => open_folder(&FOLDERID_Pictures),
                Place::Computer => aside(|| {
                    if !apps::FILES.start::<&str>([]) {
                        programs::open("shell:MyComputerFolder", "", false);
                    }
                }),
                Place::Control => aside(|| programs::open("control.exe", "", false)),
                Place::Settings => aside(|| programs::open("ms-settings:", "", false)),
                _ => aside(|| programs::open("shell:::{2559a1f3-21d7-11d4-bdaf-00c04f60b9f0}", "", false)),
            },
            Hit::User => {
                return ask(vec![
                    Item::new("Account settings", Choice::Account).symbol("\u{E77B}"),
                    Item::line(),
                    Item::new("Lock", Choice::Power(Power::Lock)).symbol("\u{E72E}"),
                    Item::new("Sign out", Choice::Power(Power::SignOut)).symbol("\u{F3B1}"),
                ]);
            }
            Hit::ShutDown => aside(|| power::run(Power::ShutDown)),
            Hit::PowerMenu => {
                let item = |(name, power, symbol)| Item::new(name, Choice::Power(power)).symbol(symbol);
                let mut items: Vec<_> = [
                    ("Lock", Power::Lock, "\u{E72E}"),
                    ("Sign out", Power::SignOut, "\u{F3B1}"),
                    ("Sleep", Power::Sleep, "\u{E708}"),
                    ("Hibernate", Power::Hibernate, "\u{E823}"),
                    ("Restart", Power::Restart, "\u{E777}"),
                    ("Shut down", Power::ShutDown, "\u{E7E8}"),
                ]
                .into_iter()
                .filter(|p| p.1 != Power::Hibernate || power::can_hibernate())
                .map(item)
                .collect();
                items.insert(2, Item::line());
                return ask(items);
            }
            Hit::Search => return,
        }
        self.hide(cx);
    }

    fn context_menu(&mut self, cx: Context, hit: Hit) {
        let (id, items) = match &hit {
            Hit::Program(id) | Hit::Documents(id) => {
                let Some(p) = self.program(id) else { return };
                let at = self.pinned.iter().position(|q| q == id);
                let words = if at.is_some() { "Unpin from Start" } else { "Pin to Start" };
                let store = id.contains('!');
                let mut items = vec![
                    Item::info(p.name.replace('&', "&&")),
                    Item::line(),
                    Item::new("Open", Choice::Open(false)).symbol("\u{E8A7}"),
                    Item::new("Run as administrator", Choice::Open(true)).symbol("\u{E7EF}").when(!store),
                    Item::new("Show its file", Choice::ShowFile).symbol("\u{E838}").when(!store),
                    Item::line(),
                    Item::new(words, Choice::Pin(at.is_none())).symbol(if at.is_some() {
                        "\u{E77A}"
                    } else {
                        "\u{E718}"
                    }),
                ];
                if let Some(at) = at {
                    items.push(Item::new("Move up", Choice::Up).symbol("\u{E74A}").when(at > 0));
                    items
                        .push(Item::new("Move down", Choice::Down).symbol("\u{E74B}").when(at + 1 < self.pinned.len()));
                }
                items.push(Item::line());
                items.push(Item::new("Uninstall…", Choice::Uninstall).symbol("\u{E74D}"));
                (id.clone(), items)
            }
            Hit::File(path) => {
                let items = vec![
                    Item::new("Open", Choice::Open(false)).symbol("\u{E8A7}"),
                    Item::new("Show in its folder", Choice::ShowFile).symbol("\u{E838}"),
                    Item::new("Properties", Choice::Properties).symbol("\u{E946}"),
                ];
                (path.clone(), items)
            }
            Hit::Search => (String::new(), self.field.menu(Choice::Edit)),
            _ => return,
        };
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(choice) = window::menu(hwnd, items) {
                poster.post(Message::Chose(choice, id));
            }
        });
    }

    fn chose(&mut self, cx: Context, choice: Choice, id: String) {
        let program = self.program(&id).map(|p| p.place.clone());
        match choice {
            Choice::Open(administrator) => {
                let hit = if program.is_some() { Hit::Program(id) } else { Hit::File(id) };
                return self.press(cx, hit, administrator);
            }
            Choice::Pin(on) => {
                self.pinned.retain(|p| *p != id);
                if on {
                    self.pinned.push(id);
                }
                return self.keep_pinned(cx);
            }
            Choice::Up | Choice::Down => {
                if let Some(at) = self.pinned.iter().position(|p| *p == id) {
                    let to = if matches!(choice, Choice::Up) { at.saturating_sub(1) } else { at + 1 };
                    if to < self.pinned.len() {
                        self.pinned.swap(at, to);
                    }
                }
                return self.keep_pinned(cx);
            }
            Choice::ShowFile => aside(move || {
                let path = program.map_or(Some(id.into()), |p| shell::link_target(OsStr::new(&*p)));
                if let Some(path) = path
                    && !apps::FILES.start([&path])
                {
                    shell::show_in_folder(&path);
                }
            }),
            Choice::Properties => cx.later(move |hwnd| shell::properties(hwnd, Path::new(&id))),
            Choice::Uninstall => aside(|| programs::open("ms-settings:appsfeatures", "", false)),
            Choice::Document(path) => aside(move || programs::open(&path, "", false)),
            Choice::Power(power) => aside(move || power::run(power)),
            Choice::Account => aside(|| programs::open("ms-settings:yourinfo", "", false)),
            Choice::Edit(key) => {
                if self.field.edit(key) == Edited::Text {
                    self.typed(cx);
                }
                return cx.redraw();
            }
        }
        self.hide(cx);
    }

    fn keep_pinned(&mut self, cx: Context) {
        registry::write_text(KEY, "Pinned", &self.pinned.join("\n"));
        self.arrange();
        cx.redraw();
    }

    /// Up and down go through the list, and at its end through everything else.
    fn step(&mut self, back: bool) {
        let list: Vec<Spot<Hit>> = {
            let mut hits: Vec<Hit> = self.lines.iter().filter_map(|l| self.hit_of(l)).collect();
            if !self.searching() {
                hits.push(if self.view == View::All { Hit::Back } else { Hit::AllPrograms });
            }
            hits.into_iter().map(|h| (Rect::default(), h)).collect()
        };
        let known = self.hot.as_ref().is_some_and(|h| list.iter().any(|s| s.1 == *h));
        self.hot = if !known && back {
            list.last().map(|s| s.1.clone())
        } else {
            page::next_spot(&list, self.hot.as_ref().filter(|_| known), back)
        };
        self.chosen = true;
    }

    fn key(&mut self, cx: Context, key: Key) {
        match key.code {
            VK_ESCAPE if !self.field.is_empty() => {
                if self.field.let_go() {
                    cx.release();
                }
                self.field = Field::default();
                self.typed(cx);
            }
            VK_ESCAPE if self.view == View::All => return self.press(cx, Hit::Back, false),
            VK_ESCAPE => return self.hide(cx),
            VK_F4 if key.alt => return self.hide(cx),
            VK_UP => self.step(true),
            VK_DOWN => self.step(false),
            VK_TAB => {
                // the search has the keyboard anyway
                let spots: Vec<_> = self.spots.iter().filter(|s| s.1 != Hit::Search).cloned().collect();
                self.hot = page::next_spot(&spots, self.hot.as_ref(), key.shift);
                self.chosen = true;
            }
            VK_RIGHT if self.field.is_empty() => {
                self.hot = Some(match &self.hot {
                    Some(Hit::Program(id)) if self.documents.contains_key(id) => Hit::Documents(id.clone()),
                    _ => Hit::Place(Place::Documents),
                });
            }
            VK_LEFT if self.field.is_empty() => {
                self.hot = match &self.hot {
                    Some(Hit::Documents(id)) => Some(Hit::Program(id.clone())),
                    _ => self.lines.iter().find_map(|l| self.hit_of(l)),
                };
            }
            VK_RETURN => {
                if let Some(hit) = self.hot.clone() {
                    self.press(cx, hit, key.ctrl && key.shift);
                }
            }
            VK_APPS => {
                if let Some(hit) = self.hot.clone() {
                    self.context_menu(cx, hit);
                }
            }
            _ => match self.field.key(&key) {
                Edited::Text => self.typed(cx),
                Edited::Caret => {}
                Edited::No => return,
            },
        }
        cx.redraw();
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Heard(Heard::Tasks) => {
                return aside(|| {
                    apps::TASKS.start::<&str>([]);
                });
            }
            Message::Heard(Heard::Outside) => return self.hide(cx),
            Message::Heard(Heard::Other) => {
                // news of what was in front before it opened can be late
                let front = unsafe { GetForegroundWindow() };
                if self.shown.elapsed() > SETTLED && !front.is_invalid() && !hooks::is_ours(front) {
                    self.hide(cx);
                }
                return;
            }
            Message::Heard(heard) => {
                if self.open {
                    return self.hide(cx);
                }
                // the click that took it away was the one on Start
                if self.hidden.elapsed() < Duration::from_millis(150) && heard != Heard::Key {
                    return;
                }
                let button = if let Heard::Button(area) = heard { Some(area) } else { None };
                return self.show(cx, button);
            }
            Message::Programs(all) => {
                if all.is_empty() || all == self.all {
                    return;
                }
                self.all = all;
                self.arrange();
                if self.mode != Mode::Stay && !self.open {
                    self.show(cx, None);
                }
            }
            Message::Documents(documents) => self.documents = documents,
            Message::Recent(recent) => self.recent = recent,
            Message::User(pixels) => self.user_pixels = pixels,
            Message::Picture(key, pixels) => self.arrived.push((key, pixels)),
            Message::Files(number, files) => {
                if number != self.question {
                    return; // something else was typed meanwhile
                }
                self.files = files;
                self.found();
            }
            Message::Exists(number, command) => {
                if number != self.question {
                    return;
                }
                self.exists = Some(command);
                self.found();
            }
            Message::Chose(choice, id) => return self.chose(cx, choice, id),
        }
        if self.open {
            cx.redraw();
        }
    }

    // ---- drawing ----

    fn icon(&self, c: &Canvas, place: &Arc<str>, area: Rect) {
        if let Some(image) = self.pictures.get(place, (area.right - area.left).round() as u32) {
            c.draw_image(&image, area, 1.0);
        }
    }

    /// Lights what the mouse is on.
    fn light(&self, c: &Canvas, hit: &Hit, area: Rect) {
        if self.hot.as_ref() == Some(hit) {
            c.light("start", (0.0, 0.0), area, CONTROL);
        }
    }

    fn paint_line(&self, c: &Canvas, k: &Colours, line: &Line, area: Rect, spots: &mut Vec<Spot<Hit>>) -> Result<()> {
        let d = c.dpi;
        let home = !self.searching() && self.view == View::Home;
        let hit = self.hit_of(line);
        if let Some(hit) = &hit {
            self.light(c, hit, inset(area, 1.0 * d));
            spots.push((area, hit.clone()));
        }
        let side = (if home { 28.0 } else { 22.0 } * d).round();
        let top = ((area.top + area.bottom - side) / 2.0).round();
        let left = (area.left + 8.0 * d).round();
        let icon = rect(left, top, left + side, top + side);
        let words = rect(icon.right + 10.0 * d, area.top, area.right - 8.0 * d, area.bottom);
        let symbol = |s: &str| c.symbol(s, icon, 15.0, k.dim);
        match line {
            Line::Heading(name) => {
                let area = rect(area.left + 10.0 * d, area.top, area.right, area.bottom);
                c.line_in(name, area, 12.0, true, Align::Left, k.dim)
            }
            Line::Separator => {
                let y = ((area.top + area.bottom) / 2.0).round();
                c.fill(rect(area.left + 8.0 * d, y, area.right - 8.0 * d, y + 1.0), k.line, 1.0);
                Ok(())
            }
            Line::Program(at) => {
                let Some(p) = self.all.get(*at) else { return Ok(()) };
                self.icon(c, &p.place, icon);
                let arrow = rect(area.right - 28.0 * d, area.top, area.right, area.bottom);
                let documents = home && self.documents.contains_key(&p.id);
                let words = if documents { rect(words.left, words.top, arrow.left, words.bottom) } else { words };
                c.line_in(&p.name, words, 13.0, false, Align::Left, k.text)?;
                if documents {
                    let hit = Hit::Documents(p.id.clone());
                    let hot = self.hot.as_ref() == Some(&hit);
                    self.light(c, &hit, inset(arrow, 2.0 * d));
                    c.symbol("\u{E76C}", arrow, 9.0, if hot { k.text } else { k.dim })?;
                    spots.push((arrow, hit));
                }
                Ok(())
            }
            Line::Setting(name, _) => {
                symbol("\u{E713}")?;
                c.line_in(name, words, 13.0, false, Align::Left, k.text)
            }
            Line::Command(text) => {
                symbol("\u{E756}")?;
                c.line_in(text, words, 13.0, false, Align::Left, k.text)
            }
            Line::MoreFiles => {
                symbol("\u{E721}")?;
                c.line_in("See everything that was found", words, 13.0, false, Align::Left, k.text)
            }
            Line::File(item) => {
                self.icon(c, &item.path.as_str().into(), icon);
                let (folder, name) = item.path.rsplit_once('\\').unwrap_or(("", &item.path));
                let width = c.measure(name, 13.0, false)?.min((words.right - words.left) * 0.62);
                c.line_in(
                    name,
                    rect(words.left, words.top, words.left + width + 1.0, words.bottom),
                    13.0,
                    false,
                    Align::Left,
                    k.text,
                )?;
                let rest = rect(words.left + width + 10.0 * d, words.top, words.right, words.bottom);
                c.line_in(folder, rest, 11.0, false, Align::Left, k.dim)
            }
            Line::Nothing => c.line_in("Nothing found", words, 13.0, false, Align::Left, k.dim),
        }
    }

    fn paint_list(&mut self, c: &Canvas, k: &Colours, area: Rect, spots: &mut Vec<Spot<Hit>>) -> Result<()> {
        let d = c.dpi;
        let home = !self.searching() && self.view == View::Home;
        let height = |l: &Line| match l {
            Line::Heading(_) => 26.0 * d,
            Line::Separator => 9.0 * d,
            _ if home => BIG * d,
            _ => SMALL * d,
        };
        let all: f32 = self.lines.iter().map(height).sum();
        self.most = (all - (area.bottom - area.top)).max(0.0);
        if std::mem::take(&mut self.chosen)
            && let Some(hot) = &self.hot
        {
            let mut y = 0.0;
            for line in &self.lines {
                if self.hit_of(line).as_ref() == Some(hot) {
                    self.scroll = self.scroll.min(y).max(y + height(line) - (area.bottom - area.top));
                }
                y += height(line);
            }
        }
        self.scroll = if home { 0.0 } else { self.scroll.clamp(0.0, self.most) };
        let mut inner = Vec::new();
        c.clipped(area, || {
            let mut y = area.top - self.scroll.round();
            for line in &self.lines {
                let next = y + height(line);
                // on the first page a row is shown whole or not at all
                let fits = if home { next <= area.bottom + 1.0 } else { y < area.bottom };
                if next > area.top && fits {
                    self.paint_line(c, k, line, rect(area.left, y, area.right, next), &mut inner)?;
                }
                y = next;
            }
            Ok::<_, windows::core::Error>(())
        })?;
        // what is cut off can only be pressed where one sees it
        spots.extend(
            inner
                .into_iter()
                .map(|(r, hit)| (rect(r.left, r.top.max(area.top), r.right, r.bottom.min(area.bottom)), hit)),
        );
        if home {
            self.line.hide();
        } else {
            let part = (area.bottom - area.top) / all.max(1.0);
            self.line.draw(c, area, area.right + 1.0 * d, part, self.scroll / self.most.max(1.0), k.dim);
        }
        Ok(())
    }

    fn paint(&mut self, c: &Canvas) -> Result<()> {
        let d = c.dpi;
        let k = if c.theme.dark { &DARK } else { &LIGHT };
        let panel = rect(
            (SHADOW * d).round(),
            ((SHADOW + ABOVE) * d).round(),
            c.width - (SHADOW * d).round(),
            c.height - (SHADOW * d).round(),
        );
        (self.panel, self.dpi) = (panel, d);
        // a soft shadow, a little lower than the panel: one line next to the other, as nothing is seen below the panel
        let (lower, wide) = ((3.0 * d).round(), (14.0 * d).round());
        let mut shade = 0.0;
        for i in (1 - lower as i32..=wide as i32).rev() {
            let i = i as f32;
            if i >= 1.0 {
                shade += (1.0 - shade) * 0.035 * (1.0 - i / wide);
            }
            let around = rect(panel.left - i, panel.top - i + lower, panel.right + i, panel.bottom + i + lower);
            c.edge(around, PANEL + i / d, 0x000000, shade);
        }
        c.round_box(panel, PANEL, k.panel, 1.0);
        c.outline(panel, PANEL, k.edge);
        c.glow("start", (0.0, 0.0), Look { rgb: k.hover, alpha: 1.0, line: false, bouncy: false });

        let mut spots = Vec::new();
        let searching = self.searching();
        let (pad, strip) = (PAD * d, panel.bottom - STRIP * d);
        let split = panel.left + COLUMN * d;
        let mut list =
            rect(panel.left + pad, panel.top + pad, if searching { panel.right } else { split } - pad, strip);
        if !searching {
            // always at the bottom of the left column
            let row = rect(list.left, strip - SMALL * d, list.right, strip);
            c.fill(
                rect(row.left + 8.0 * d, row.top - 5.0 * d, row.right - 8.0 * d, row.top - 5.0 * d + 1.0),
                k.line,
                1.0,
            );
            let (hit, words, symbol) = match self.view {
                View::Home => (Hit::AllPrograms, "All Programs", "\u{E76C}"),
                View::All => (Hit::Back, "Back", "\u{E76B}"),
            };
            self.light(c, &hit, inset(row, 1.0 * d));
            let arrow = rect(row.left + 8.0 * d, row.top, row.left + 36.0 * d, row.bottom);
            c.symbol(symbol, arrow, 10.0, k.dim)?;
            let area = rect(arrow.right + 10.0 * d, row.top, row.right, row.bottom);
            c.line_in(words, area, 13.0, false, Align::Left, k.text)?;
            spots.push((row, hit));
            list.bottom = row.top - 9.0 * d;
        }
        self.paint_list(c, k, list, &mut spots)?;

        if !searching {
            // the user's picture stands out over the edge, as it always did
            let side = 56.0 * d;
            let middle = (split + panel.right) / 2.0;
            let picture =
                rect(middle - side / 2.0, panel.top - ABOVE * d, middle + side / 2.0, panel.top - ABOVE * d + side);
            c.circle(
                middle,
                picture.top + side / 2.0,
                side / 2.0 + 2.0 * d,
                if self.hot == Some(Hit::User) { k.dim } else { k.edge },
            );
            match &self.user {
                Some(image) => c.draw_image(image, picture, 1.0),
                None => {
                    c.circle(middle, picture.top + side / 2.0, side / 2.0, k.hover);
                    c.symbol("\u{E77B}", picture, 24.0, k.text)?;
                }
            }
            spots.push((picture, Hit::User));
            let mut y = panel.top + 38.0 * d;
            for (i, group) in PLACES.iter().enumerate() {
                if i > 0 {
                    c.fill(rect(split + 12.0 * d, y + 4.0 * d, panel.right - 20.0 * d, y + 4.0 * d + 1.0), k.line, 1.0);
                    y += 9.0 * d;
                }
                for (place, name) in *group {
                    let (row, hit) = (rect(split, y, panel.right - pad, y + PLACE * d), Hit::Place(*place));
                    self.light(c, &hit, inset(row, 1.0 * d));
                    let side = (20.0 * d).round();
                    let (x, top) = ((row.left + 8.0 * d).round(), ((row.top + row.bottom - side) / 2.0).round());
                    let icon = rect(x, top, x + side, top + side);
                    let (known, symbol) = place.icon();
                    match self.pictures.get(&known.into(), side as u32) {
                        Some(image) => c.draw_image(&image, icon, 1.0),
                        None => c.symbol(symbol, icon, 14.0, k.dim)?,
                    }
                    let words = rect(icon.right + 9.0 * d, row.top, row.right - 8.0 * d, row.bottom);
                    c.line_in(name, words, 13.0, false, Align::Left, k.text)?;
                    if *place == Place::Recent {
                        c.symbol("\u{E76C}", rect(row.right - 28.0 * d, row.top, row.right, row.bottom), 9.0, k.dim)?;
                    }
                    spots.push((row, hit));
                    y += PLACE * d;
                }
            }
        }

        // the strip at the bottom
        let (top, bottom) = (strip + 10.0 * d, panel.bottom - 12.0 * d);
        let field = rect(panel.left + 12.0 * d, top, split - pad, bottom);
        c.round_box(field, CONTROL, k.field, 1.0);
        c.ring(field, CONTROL, c.theme.accent, 1.0);
        c.symbol("\u{E721}", rect(field.left + 4.0 * d, top, field.left + 30.0 * d, bottom), 12.0, k.dim)?;
        let inner = rect(field.left + 33.0 * d, top, field.right - 8.0 * d, bottom);
        self.field.draw(c, inner, 13.0, true, "Search programs and files")?;
        spots.push((field, Hit::Search));

        let arrow = rect(panel.right - 36.0 * d, top, panel.right - 10.0 * d, bottom);
        let off = rect(split, top, arrow.left, bottom);
        self.light(c, &Hit::ShutDown, off);
        self.light(c, &Hit::PowerMenu, arrow);
        c.symbol("\u{E7E8}", rect(off.left + 6.0 * d, top, off.left + 32.0 * d, bottom), 14.0, k.text)?;
        c.line_in("Shut down", rect(off.left + 38.0 * d, top, off.right, bottom), 13.0, false, Align::Left, k.text)?;
        c.symbol("\u{E76C}", arrow, 9.0, k.text)?;
        spots.push((off, Hit::ShutDown));
        spots.push((arrow, Hit::PowerMenu));
        self.spots = spots;
        Ok(())
    }
}

impl App for Menu {
    type Message = Message;

    fn draw(&mut self, c: &Canvas) -> Result<()> {
        for (key, pixels) in self.arrived.drain(..) {
            self.pictures.loaded(c, key, pixels);
        }
        if let Some((w, h, data)) = self.user_pixels.take() {
            self.user = c.image(w, h, &data).ok();
        }
        if !self.open {
            return Ok(()); // hidden
        }
        self.paint(c)?;
        if let Some(asked) = self.asked.take()
            && self.mode == Mode::Time
        {
            use std::io::Write;
            let took = asked.elapsed().as_secs_f64() * 1000.0;
            let _ = writeln!(
                std::io::stdout(),
                "{} apps, drawn {took:.1} ms after the key",
                text::count(self.all.len() as u64)
            );
            window::leave();
        }
        Ok(())
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        match event {
            Event::Key(key) => self.key(cx, key),
            Event::Char(' ') if self.field.is_empty() => {}
            Event::Char(letter) => {
                if self.field.typed(letter) {
                    self.typed(cx);
                    cx.redraw();
                }
            }
            Event::Move(x, y) => {
                if std::mem::replace(&mut self.mouse, (x, y)) == (x, y) {
                    return;
                }
                if self.field.drag(x) {
                    return cx.redraw();
                }
                if let Some(at) = self.line.drag(y) {
                    self.scroll = at * self.most;
                    return cx.redraw();
                }
                if self.line.point(x, y) {
                    cx.redraw();
                }
                // over the search, what Enter opens stays chosen
                let hot = page::hit(&self.spots, x, y).filter(|h| !self.line.is_hot() && *h != Hit::Search);
                if hot != self.hot && hot.is_some() {
                    self.hot = hot;
                    cx.redraw();
                }
            }
            Event::Leave => {
                if self.line.point(-1.0, -1.0) {
                    cx.redraw();
                }
                if !self.searching() && self.hot.take().is_some() {
                    cx.redraw();
                }
            }
            Event::Down { button: Button::Left, x, y, double } => {
                let picture = self.spots.iter().any(|s| s.1 == Hit::User && inside(&s.0, x, y));
                if !inside(&self.panel, x, y) && !picture {
                    return self.hide(cx); // a click next to it
                }
                if let Some(at) = self.line.grab(x, y) {
                    (self.scroll, self.pressed) = (at * self.most, None);
                    cx.capture();
                    return cx.redraw();
                }
                self.pressed = page::hit(&self.spots, x, y);
                if self.pressed == Some(Hit::Search) {
                    self.field.press(x, double, unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0);
                    cx.capture();
                    cx.redraw();
                }
            }
            Event::Up { button: Button::Left, .. } if self.line.let_go() | self.field.let_go() => {
                cx.release();
                cx.redraw();
            }
            Event::Lost => {
                self.line.let_go();
                self.field.let_go();
            }
            Event::Up { button: Button::Left, x, y } => {
                let pressed = self.pressed.take();
                if let Some(hit) = page::hit(&self.spots, x, y).filter(|h| pressed.as_ref() == Some(h)) {
                    let administrator =
                        unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 && GetKeyState(VK_SHIFT.0 as i32) < 0 };
                    self.press(cx, hit, administrator);
                }
            }
            Event::Up { button: Button::Right, x, y } => {
                if let Some(hit) = page::hit(&self.spots, x, y) {
                    self.context_menu(cx, hit);
                }
            }
            Event::Wheel { by, .. } => {
                self.scroll = (self.scroll - by * 3.0 * SMALL * self.dpi).clamp(0.0, self.most);
                cx.redraw();
            }
            // while it opens, Windows may take it back and forth: it is still in front then
            Event::Active(false) if self.mode == Mode::Stay && unsafe { GetForegroundWindow() } != cx.hwnd => {
                self.hide(cx);
            }
            Event::Timer(REST) => {
                cx.stop_timer(REST);
                if !self.open {
                    cx.later(|_| window::rest());
                }
            }
            Event::Message(message) => self.receive(cx, message),
            _ => {}
        }
    }

    fn draggable(&self, _: f32, _: f32) -> bool {
        false
    }

    fn buttons(&self) -> Buttons {
        Buttons::Hidden
    }
}

pub fn run(name: &'static str, mode: Mode) -> ! {
    let size = ((WIDTH + 2.0 * SHADOW) as i32, (HEIGHT + ABOVE + 2.0 * SHADOW) as i32);
    let options = Options { name, key: KEY, size, smallest: (0, 0), video: false };
    window::run_popup(options, move |cx, _| Menu::new(cx, mode))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        let (screen, work) = (r(0, 0, 2560, 1440), r(0, 0, 2560, 1390));
        // at the left: a small gap to the corner, not counting the shadow
        let at = area(screen, work, Some(r(0, 1390, 60, 1440)), 1.25);
        assert_eq!((at.left, at.bottom), (-22 + 10, 1390 + 22 - 10));
        // in the middle, as Windows 11 has it
        let at = area(screen, work, Some(r(1100, 1390, 1160, 1440)), 1.25);
        assert_eq!(at.left + at.right, 2560);
        // a screen to the left of the main one, which has no taskbar of its own
        let at = area(r(-2560, 6, 0, 1446), r(-2560, 6, 0, 1446), None, 1.0);
        assert_eq!((at.left, at.bottom), (-2560 - 18 + 8, 1446 + 18 - 8));
        // a taskbar that hides itself, and one at the top
        assert_eq!(area(screen, screen, Some(r(0, 1390, 60, 1440)), 1.0).bottom, 1390 + 18 - 8);
        assert!(area(screen, r(0, 50, 2560, 1440), Some(r(0, 0, 60, 50)), 1.0).top >= 50 - 18 - 15);
        // on a small screen it gets lower instead of leaving it
        let at = area(r(0, 0, 1024, 480), r(0, 0, 1024, 440), Some(r(0, 440, 40, 480)), 1.0);
        assert!(at.top >= -18 && at.bottom <= 440 + 18);
    }
}
