//! Fast Apps: starts the other apps, updates them all together and looks after the search service.
#![windows_subsystem = "windows"]

mod remove;
mod tray;

use std::path::PathBuf;

use fast_common::canvas::{Align, Canvas, Image, rect};
use fast_common::page::{self, Page, Spot, TabItem};
use fast_common::theme::Choice;
use fast_common::update::{self, State};
use fast_common::window::{self, App, Button, Cx, Event, Key, Options, TITLE};
use fast_common::{VERSION, apps, explorer, service, settings, shell};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

const KEY: &str = "Software\\Akulav\\Fast Apps";
const SERVICE: usize = 1;
const NOTICE: usize = 2;

/// The apps with a window, and their component's name in the setup.
const APPS: [(apps::App, &str, &[u8]); 13] = [
    (apps::PHOTOS, "photos", include_bytes!("../../../assets/icons/fast-photo-viewer.ico")),
    (apps::VIDEOS, "videos", include_bytes!("../../../assets/icons/fast-video-viewer.ico")),
    (apps::FILES, "files", include_bytes!("../../../assets/icons/fast-files.ico")),
    (apps::DOCUMENTS, "documents", include_bytes!("../../../assets/icons/fast-documents.ico")),
    (apps::DISK_SPACE, "diskspace", include_bytes!("../../../assets/icons/fast-disk-space.ico")),
    (apps::RECOVERY, "recovery", include_bytes!("../../../assets/icons/fast-file-recovery.ico")),
    (apps::ERASER, "eraser", include_bytes!("../../../assets/icons/fast-disk-eraser.ico")),
    (apps::TASKS, "tasks", include_bytes!("../../../assets/icons/fast-task-manager.ico")),
    (apps::SYSTEM, "systeminfo", include_bytes!("../../../assets/icons/fast-system-info.ico")),
    (apps::START, "start", include_bytes!("../../../assets/icons/fast-start.ico")),
    (apps::TASKBAR, "taskbar", include_bytes!("../../../assets/icons/fast-taskbar.ico")),
    (apps::LEFTOVERS, "leftovers", include_bytes!("../../../assets/icons/fast-leftovers.ico")),
    (apps::REGISTRY, "registry", include_bytes!("../../../assets/icons/fast-registry.ico")),
];
/// Where Fast Photo Viewer and Fast Files stand in that list.
const FILES: usize = 2;
const SEARCH_COMPONENT: &str = "search";
const SEARCH_ICON: &[u8] = include_bytes!("../../../assets/icons/fast-search.ico");

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tab {
    Apps,
    Search,
    Updates,
    Settings,
    About,
}

const TABS: [(Tab, &str, &str); 5] = [
    (Tab::Apps, "\u{E71D}", "Apps"),
    (Tab::Search, "\u{E721}", "Instant search"),
    (Tab::Updates, "\u{E896}", "Updates"),
    (Tab::Settings, "\u{E713}", "Settings"),
    (Tab::About, "\u{EB52}", "About"),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Tab(Tab),
    Start(usize),
    /// Install a part that is missing.
    Get(&'static str),
    /// Asks before `Remove`.
    AskRemove(&'static str),
    Remove(&'static str),
    Keep,
    Check,
    Update,
    WhatsNew,
    Automatic,
    PhotoSettings,
    ReplaceExplorer,
    FindFiles,
    TrayIcon,
    Theme(Choice),
    /// Shows the settings of an app, or those for all of them.
    Settings(Option<usize>),
    /// One of an app's settings, and its new value.
    Set(usize, usize, u32),
    Service(service::Job),
    Author,
    Project,
    Launcher,
}

enum Message {
    Service(service::State),
    Removed(&'static str, std::result::Result<(), String>),
    ServiceDone(std::result::Result<(), String>),
    Update(State),
    Downloaded(std::result::Result<PathBuf, String>),
}

struct Launcher {
    tab: Tab,
    spots: Vec<Spot<Action>>,
    hot: Option<Action>,
    icon: Option<Image>,
    icons: Vec<Option<Image>>,
    search_icon: Option<Image>,
    installed: [bool; APPS.len()],
    has_search: bool,
    /// Only what the setup installed can be removed.
    removable: bool,
    /// The app the user is asked about, and if it is going already.
    removing: Option<(&'static str, bool)>,
    /// Fast Files is in Explorer's place.
    replaced: bool,
    service: service::State,
    service_busy: bool,
    /// The app whose settings are open.
    settings: Option<usize>,
    /// How far the settings are scrolled, and how far they can be.
    scroll: (f32, f32),
    /// The icon next to the clock is wanted.
    tray: bool,
    update: State,
    /// The part to install with the download that is running.
    adding: Option<&'static str>,
    notice: Option<String>,
}

type Context<'a> = &'a Cx<Message>;

impl Launcher {
    fn new(cx: Context, canvas: &Canvas, tab: Tab) -> Self {
        let updates = tab == Tab::Updates;
        cx.poster.run(|| {
            let state = service::state();
            tray::look_after(&state);
            Message::Service(state)
        });
        cx.timer(SERVICE, 1000);
        let mut app = Launcher {
            tab,
            spots: Vec::new(),
            hot: None,
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-apps.ico")),
            icons: APPS.iter().map(|a| canvas.icon(a.2)).collect(),
            search_icon: canvas.icon(SEARCH_ICON),
            installed: [false; APPS.len()],
            has_search: false,
            removable: update::installed_in().is_some(),
            removing: None,
            replaced: false,
            service: service::State::Working,
            service_busy: false,
            settings: None,
            scroll: (0.0, 0.0),
            tray: tray::wanted(),
            update: State::Checking,
            adding: None,
            notice: None,
        };
        app.look();
        // on the page about updates the answer should be a fresh one
        cx.poster.run(move || {
            Message::Update(match if updates { update::check() } else { update::daily() } {
                // being offline is no news on the first page
                State::Failed(_) if !updates => State::Unknown,
                state => state,
            })
        });
        app
    }

    fn look(&mut self) {
        self.installed = std::array::from_fn(|i| APPS[i].0.path().is_some());
        self.tray = tray::wanted();
        self.has_search = apps::SEARCH.path().is_some();
        self.replaced = explorer::replaced();
    }

    /// Downloads a version's setup and runs it.
    fn download(&mut self, cx: Context, version: String, add: Option<&'static str>) {
        if matches!(self.update, State::Downloading(..) | State::Installing) {
            return;
        }
        if update::installed_in().is_none() {
            // a copy without the setup, built from source for example
            return shell::open(&update::page(&version));
        }
        self.adding = add;
        self.update = State::Downloading(version.clone(), 0);
        let poster = cx.poster.clone();
        cx.poster.run(move || {
            let progress = |part| {
                poster.post(Message::Update(State::Downloading(version.clone(), part)));
            };
            Message::Downloaded(update::download(&version, progress))
        });
    }

    fn press(&mut self, cx: Context, action: Action) {
        match action {
            // the settings stay at the app they were at
            Action::Tab(tab) => (self.tab, self.hot, self.scroll) = (tab, None, (0.0, 0.0)),
            Action::Settings(app) => (self.settings, self.hot, self.scroll) = (app, None, (0.0, 0.0)),
            Action::Set(app, which, value) => {
                let (app, _, all) = &settings::ALL[app];
                all[which].set(value);
                if all[which].title == settings::DIALOGS.title {
                    app.start(["--dialogs-changed"]); // it stays in the background, too
                }
                if [apps::START.exe, apps::TASKBAR.exe].contains(&app.exe) {
                    app.start(["--follow"]); // what stays in the background has no window that listens
                }
            }
            Action::Start(app) => {
                if !APPS[app].0.start(None::<&str>) {
                    self.look();
                    self.notify(cx, format!("{} did not start.", APPS[app].0.name));
                }
            }
            Action::Get(component) => {
                // with an update waiting, both at once
                let version = match &self.update {
                    State::Available(version) => version.clone(),
                    _ => VERSION.into(),
                };
                self.download(cx, version, Some(component));
            }
            Action::AskRemove(component) if self.removing.is_none_or(|r| !r.1) => {
                self.removing = Some((component, false));
            }
            Action::Remove(component) if self.removing == Some((component, false)) => {
                self.removing = Some((component, true));
                cx.poster.run(move || Message::Removed(component, remove::remove(component)));
            }
            Action::Keep if self.removing.is_some_and(|r| !r.1) => self.removing = None,
            Action::AskRemove(_) | Action::Remove(_) | Action::Keep => {}
            Action::Check => {
                self.update = State::Checking;
                cx.poster.run(|| Message::Update(update::check()));
            }
            Action::Update => {
                if let State::Available(version) = self.update.clone() {
                    self.download(cx, version, None);
                }
            }
            Action::WhatsNew => {
                let version = match &self.update {
                    State::Available(version) => version,
                    _ => VERSION,
                };
                shell::open(&update::page(version));
            }
            Action::Automatic => update::set_automatic(!update::automatic()),
            Action::PhotoSettings => drop(apps::PHOTOS.start(["--settings"])),
            Action::ReplaceExplorer => match apps::FILES.path() {
                _ if self.replaced => explorer::give_back(),
                Some(program) => explorer::replace(&program),
                None => {}
            },
            Action::TrayIcon => {
                self.tray = !self.tray;
                let on = self.tray;
                std::thread::spawn(move || tray::set_wanted(on));
            }
            Action::FindFiles => drop(apps::FILES.start(["--search"])),
            Action::Theme(choice) => cx.later(move |_| choice.save()),
            Action::Service(job) => {
                if !std::mem::replace(&mut self.service_busy, true) {
                    cx.poster.run(move || Message::ServiceDone(service::run(job)));
                }
            }
            Action::Author => shell::open(update::AUTHOR),
            Action::Project => shell::open(update::PROJECT),
            Action::Launcher => self.tab = Tab::Updates,
        }
        self.replaced = explorer::replaced();
        cx.redraw();
    }

    fn notify(&mut self, cx: Context, words: String) {
        self.notice = Some(words);
        cx.timer(NOTICE, 6000);
    }

    fn key(&mut self, cx: Context, key: Key) {
        let at = TABS.iter().position(|t| t.0 == self.tab).unwrap_or(0);
        match key.code {
            VK_TAB if key.ctrl && self.tab == Tab::Settings => self.next_settings(cx, key.shift),
            VK_RIGHT | VK_LEFT if self.tab == Tab::Settings => self.next_settings(cx, key.code == VK_LEFT),
            VK_PRIOR => self.scroll(cx, 3.0),
            VK_NEXT => self.scroll(cx, -3.0),
            VK_TAB => self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift),
            VK_RETURN | VK_SPACE => {
                if let Some(action) = self.hot {
                    self.press(cx, action);
                }
            }
            VK_DOWN => self.press(cx, Action::Tab(TABS[(at + 1) % TABS.len()].0)),
            VK_UP => self.press(cx, Action::Tab(TABS[(at + TABS.len() - 1) % TABS.len()].0)),
            VK_F5 => self.press(cx, Action::Check),
            VK_ESCAPE if self.removing.is_some() => self.press(cx, Action::Keep),
            VK_ESCAPE => cx.close(),
            _ => return,
        }
        cx.redraw();
    }

    /// The apps that are here and have settings.
    fn with_settings() -> impl Iterator<Item = usize> {
        settings::ALL.iter().enumerate().filter(|(_, a)| a.0.path().is_some()).map(|(at, _)| at)
    }

    fn next_settings(&mut self, cx: Context, back: bool) {
        let all: Vec<Option<usize>> = std::iter::once(None).chain(Self::with_settings().map(Some)).collect();
        let at = all.iter().position(|a| *a == self.settings).unwrap_or(0);
        let next = (at + if back { all.len() - 1 } else { 1 }) % all.len();
        self.press(cx, Action::Settings(all[next]));
    }

    fn scroll(&mut self, cx: Context, by: f32) {
        let (at, most) = self.scroll;
        self.scroll.0 = (at - by * 60.0).clamp(0.0, most);
        cx.redraw();
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Service(state) => {
                if self.service == state {
                    return;
                }
                cx.timer(SERVICE, state.pause());
                self.service = state;
            }
            Message::Removed(component, result) => {
                self.removing = None;
                self.look();
                let app = APPS.iter().find(|a| a.1 == component).map_or(&apps::SEARCH, |a| &a.0);
                self.notify(
                    cx,
                    result.map_or_else(|e| e, |_| format!("{} is gone, with everything it set up.", app.name)),
                );
                cx.poster.run(|| Message::Service(service::state()));
            }
            Message::ServiceDone(result) => {
                self.service_busy = false;
                if let Err(e) = result {
                    self.notify(cx, e);
                }
                cx.poster.run(|| Message::Service(service::state()));
            }
            // a check that ends during a download must not hide it
            Message::Update(state) => {
                if !matches!(self.update, State::Downloading(..)) || matches!(state, State::Downloading(..)) {
                    self.update = state;
                }
            }
            Message::Downloaded(result) => match result.and_then(|setup| update::install(&setup, self.adding)) {
                Ok(()) => {
                    self.update = State::Installing;
                    // the setup replaces this program too, and starts it again
                    cx.close();
                }
                Err(e) => self.update = State::Failed(e),
            },
        }
        cx.redraw();
    }

    // ---- drawing ----

    /// An app: its icon, what it does, a button, and one to take it off this PC.
    fn app_card(
        &self,
        p: &mut Page<Action>,
        icon: Option<&Image>,
        (app, component, here): (&apps::App, &'static str, bool),
        height: f32,
        button: (&str, bool, Action),
    ) -> Result<()> {
        let (c, t) = (p.canvas, p.canvas.theme);
        let d = c.dpi;
        let area = rect(p.left, p.y, p.right, p.y + height);
        let middle = (area.top + area.bottom) / 2.0;
        c.round_box(area, 14.0, t.surface, 1.0);
        if let Some(icon) = icon {
            // smaller where the cards are low
            let half = (height / 2.0 - 6.0 * d).min(28.0 * d).round();
            let x = area.left + 44.0 * d;
            c.draw_image(icon, rect(x - half, middle - half, x + half, middle + half), 1.0);
        }
        let (mut buttons, mut what) = (vec![button], app.what);
        match self.removing {
            Some((asked, going)) if asked == component => {
                buttons = vec![("Remove", true, Action::Remove(component)), ("Keep", false, Action::Keep)];
                what = "Take it off this PC, with its settings and shortcuts? Your own files stay.";
                if going {
                    (buttons, what) = (Vec::new(), "Removing…");
                }
            }
            _ if here && self.removable => buttons.insert(0, ("Remove", false, Action::AskRemove(component))),
            _ => {}
        }
        // all as wide as the widest, so that they stand in columns
        let mut width = 0.0f32;
        for name in ["Remove", "Open", "Search", "Set up", "Keep", "Get"] {
            width = width.max(p.button_width(name)?).round();
        }
        let mut start = (area.right - 6.0 * d).round() - buttons.len() as f32 * (width + 10.0 * d);
        let mut line = rect(area.left + 88.0 * d, middle - 26.0 * d, start - 12.0 * d, middle - 4.0 * d);
        if height < 46.0 * d {
            // only one line fits
            (line.top, line.bottom) = (area.top, area.bottom);
            let asked = what != app.what;
            let words = if asked { "Remove it, with its settings? Your own files stay." } else { app.name };
            c.line_in(words, line, 14.0, true, Align::Left, t.text)?;
            if !asked {
                line.left += c.measure(app.name, 14.0, true)?.max(150.0 * d) + 12.0 * d;
                c.line_in(what, line, 12.0, false, Align::Left, t.dim)?;
            }
        } else if height < 70.0 * d && what == app.what {
            c.line_in(app.name, line, 16.0, true, Align::Left, t.text)?;
            // no room for a second line
            let below = rect(line.left, line.bottom + 1.0 * d, line.right, line.bottom + 21.0 * d);
            c.line_in(what, below, 13.0, false, Align::Left, t.dim)?;
        } else {
            c.line_in(app.name, line, 16.0, true, Align::Left, t.text)?;
            c.text(what, line.left, line.bottom + 2.0 * d, line.right - line.left, 13.0, false, t.dim)?;
        }
        for (name, accent, action) in buttons {
            start = p.button_of(width, name, start, middle - 17.0 * d, accent, action)?;
        }
        p.y = area.bottom + 8.0 * d;
        Ok(())
    }

    fn update_card(&self, p: &mut Page<Action>) -> Result<()> {
        let check = ("Check now", false, Action::Check);
        let (title, detail, buttons) = match &self.update {
            State::Unknown => (format!("Version {VERSION}"), "Not checked today.".to_string(), vec![check]),
            State::Checking => (format!("Version {VERSION}"), "Asking GitHub…".into(), vec![]),
            State::Current => {
                (format!("Version {VERSION}"), "This is the newest version of all the apps.".into(), vec![check])
            }
            State::Available(version) => (
                format!("Version {version} is available"),
                format!("You have {VERSION}. All the apps are updated together; open ones are closed for it."),
                vec![("Update", true, Action::Update), ("What’s new", false, Action::WhatsNew)],
            ),
            State::Downloading(version, part) => (format!("Downloading version {version}"), format!("{part}%"), vec![]),
            State::Ready(_) | State::Installing => {
                ("Installing".into(), "Fast Apps opens again in a moment.".into(), vec![])
            }
            State::Failed(why) => ("That did not work".into(), why.clone(), vec![("Try again", true, Action::Check)]),
        };
        let card = p.card_buttons(&title, &detail, &buttons)?;
        if let State::Downloading(_, part) = &self.update {
            let d = p.canvas.dpi;
            let bar = rect(card.left + 90.0 * d, card.bottom - 23.0 * d, card.right - 16.0 * d, card.bottom - 17.0 * d);
            p.bar(bar, *part as f32 / 100.0, p.canvas.theme.accent);
        }
        Ok(())
    }

    /// The settings of the app whose tab is open, or those for all.
    fn app_settings(&self, p: &mut Page<Action>) -> Result<()> {
        let Some(at) = self.settings else {
            p.theme(Action::Theme)?;
            p.switch(
                "Look for updates",
                "Once a day, asks GitHub for the newest version number. Nothing is installed before you say so.",
                update::automatic(),
                Action::Automatic,
            )?;
            if !self.has_search {
                return Ok(());
            }
            return p.switch(
                "Icon next to the clock",
                "Shows what the search service does and how much memory and processor it uses, and stops it. Starts with \
                 Windows.",
                self.tray,
                Action::TrayIcon,
            );
        };
        let (app, _, all) = &settings::ALL[at];
        for (which, setting) in all.iter().enumerate() {
            p.setting(setting, setting.value(), |value| Action::Set(at, which, value))?;
        }
        if app.exe == apps::FILES.exe {
            p.switch(
                "Replace Explorer",
                "Win+E, the recycle bin and folders opened by other programs open Fast Files. Only for you, and off again \
                 just like that.",
                self.replaced,
                Action::ReplaceExplorer,
            )?;
        }
        if app.exe == apps::PHOTOS.exe {
            p.card_buttons(
                "Default app",
                "Make Fast Photo Viewer the app that opens your pictures.",
                &[("Choose", false, Action::PhotoSettings)],
            )?;
        }
        if let Some(here) = APPS.iter().position(|a| a.0.exe == app.exe) {
            let y = p.y + 4.0 * p.canvas.dpi;
            p.button(&format!("Open {}", app.name), p.left, y, false, Action::Start(here))?;
            p.y = y + 46.0 * p.canvas.dpi;
        }
        Ok(())
    }

    fn paint(&mut self, c: &Canvas) -> Result<()> {
        let tabs =
            TABS.map(|(tab, symbol, name)| TabItem { symbol, name, open: self.tab == tab, action: Action::Tab(tab) });
        let mut p = Page::new(c, "Fast Apps", &tabs, self.hot, TITLE * c.dpi, Action::Author)?;
        match self.tab {
            Tab::Apps => {
                p.title("Apps")?;
                if matches!(
                    self.update,
                    State::Available(_) | State::Downloading(..) | State::Installing | State::Failed(_)
                ) {
                    self.update_card(&mut p)?;
                }
                // all of them fit into the window
                let room = (c.height - p.y - 12.0 * c.dpi) / (APPS.len() + 1) as f32;
                let gap = if room < 48.0 * c.dpi { 4.0 } else { 8.0 } * c.dpi;
                let height = (room - gap).clamp(34.0 * c.dpi, 88.0 * c.dpi).floor();
                for (i, (app, component, _)) in APPS.iter().enumerate() {
                    let button = if self.installed[i] {
                        ("Open", true, Action::Start(i))
                    } else {
                        ("Get", false, Action::Get(component))
                    };
                    self.app_card(&mut p, self.icons[i].as_ref(), (app, component, self.installed[i]), height, button)?;
                    p.y += gap - 8.0 * c.dpi;
                }
                let button = if self.has_search {
                    let on = matches!(self.service, service::State::Running(_));
                    if on && self.installed[FILES] {
                        ("Search", true, Action::FindFiles)
                    } else {
                        (if on { "On" } else { "Set up" }, !on, Action::Tab(Tab::Search))
                    }
                } else {
                    ("Get", false, Action::Get(SEARCH_COMPONENT))
                };
                let search = (&apps::SEARCH, SEARCH_COMPONENT, self.has_search);
                self.app_card(&mut p, self.search_icon.as_ref(), search, height, button)?;
            }
            Tab::Search => {
                p.title("Instant search")?;
                if self.has_search {
                    p.service(&self.service, self.service_busy, Action::Service)?;
                } else {
                    p.card_buttons(
                        "Not here",
                        "Fast Search was not installed.",
                        &[("Get", true, Action::Get(SEARCH_COMPONENT))],
                    )?;
                }
                p.switch(
                    "Icon next to the clock",
                    "Shows what the service does and how much memory and processor it uses, and stops it. Starts with Windows.",
                    self.tray,
                    Action::TrayIcon,
                )?;
                p.card(
                    "What it is",
                    "A Windows service that keeps the names, sizes and dates of all files in memory and hears about every \
                     change. Fast Files searches with it, and Fast Disk Space draws whole drives at once.",
                    0.0,
                )?;
                p.card(
                    "Stop and remove",
                    "Stop frees its memory until Windows starts again. Remove takes the service and its program off this PC; \
                     nothing stays behind. The apps work without it, only slower.",
                    0.0,
                )?;
                p.card(
                    "Privacy",
                    "It never opens your files, writes nothing to the disk and never uses the network. Everyone on this PC \
                     only finds what they may see.",
                    0.0,
                )?;
            }
            Tab::Updates => {
                p.title("Updates")?;
                self.update_card(&mut p)?;
                p.switch(
                    "Look for updates",
                    "Once a day, asks GitHub for the newest version number. Nothing is installed before you say so.",
                    update::automatic(),
                    Action::Automatic,
                )?;
                p.card(
                    "How updates are checked",
                    "The setup comes from the project’s page on GitHub, and is only run if it matches the checksum published with it.",
                    0.0,
                )?;
            }
            Tab::Settings => {
                p.title("Settings")?;
                // one that was removed meanwhile has none
                self.settings = self.settings.filter(|at| Self::with_settings().any(|a| a == *at));
                let mut tabs = vec![("All apps", self.settings.is_none(), Action::Settings(None))];
                let tab = |at: usize| (settings::ALL[at].1, self.settings == Some(at), Action::Settings(Some(at)));
                tabs.extend(Self::with_settings().map(tab));
                p.tabs(&tabs)?;
                // what doesn't fit is scrolled, below the tabs
                let (top, fixed) = (p.y, p.spots.len());
                let room = rect(0.0, top - 4.0 * c.dpi, c.width, c.height);
                p.y -= self.scroll.0 * c.dpi;
                let begin = p.y;
                c.clipped(room, || self.app_settings(&mut p))?;
                self.scroll.1 = ((p.y - begin - (c.height - top - 4.0 * c.dpi)) / c.dpi).max(0.0);
                if self.scroll.0 > self.scroll.1 {
                    self.scroll.0 = self.scroll.1;
                    c.keep_moving();
                }
                let below = p.spots.split_off(fixed);
                p.spots.extend(below.into_iter().filter(|(r, _)| r.bottom > room.top).map(|(mut r, a)| {
                    r.top = r.top.max(room.top);
                    (r, a)
                }));
            }
            Tab::About => p.about(
                "Fast Apps",
                "Small, fast, and nothing else",
                "The Rust project and the authors of the libraries used. Each app names its own.",
                self.icon.as_ref(),
                [Action::Author, Action::Project, Action::Launcher],
            )?,
        }
        self.spots = p.spots;
        if let Some(words) = &self.notice {
            c.notice(words)?;
        }
        Ok(())
    }
}

impl App for Launcher {
    type Message = Message;

    fn draw(&mut self, canvas: &Canvas) -> Result<()> {
        self.paint(canvas)
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        match event {
            Event::Key(key) => self.key(cx, key),
            Event::Move(x, y) => {
                let hot = page::hit(&self.spots, x, y);
                if hot != self.hot {
                    self.hot = hot;
                    cx.redraw();
                }
            }
            Event::Leave => {
                self.hot = None;
                cx.redraw();
            }
            Event::Down { button: Button::Left, x, y, .. } => {
                if let Some(action) = page::hit(&self.spots, x, y) {
                    self.press(cx, action);
                }
            }
            Event::Wheel { by, .. } if self.tab == Tab::Settings => self.scroll(cx, by),
            Event::Timer(NOTICE) => {
                cx.stop_timer(NOTICE);
                self.notice = None;
                cx.redraw();
            }
            Event::Timer(SERVICE) => {
                if !self.service_busy && matches!(self.tab, Tab::Apps | Tab::Search) {
                    cx.poster.run(|| Message::Service(service::state()));
                }
            }
            Event::Active(true) => {
                self.look();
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
    let tab = match std::env::args().nth(1).as_deref() {
        Some("--tray") => return drop(tray::run()),
        Some("--quit-tray") => return tray::quit(),
        Some("--remove") => return remove::from_command_line(&std::env::args().nth(2).unwrap_or_default()),
        Some("--updates") => Tab::Updates,
        Some("--search") => Tab::Search,
        _ => Tab::Apps,
    };
    let options = Options { name: "Fast Apps", key: KEY, size: (900, 900), smallest: (760, 640), video: false };
    window::run(options, |cx, canvas| Launcher::new(cx, canvas, tab))
}
