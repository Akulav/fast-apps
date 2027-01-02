//! Fast Apps: starts the other apps, updates them all together and looks after the search service.
#![windows_subsystem = "windows"]

mod remove;
mod running;
mod tray;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use fast_common::canvas::{Align, Canvas, Image, PANEL, rect};
use fast_common::page::{self, Page, Spot, TabItem};
use fast_common::theme::Choice;
use fast_common::update::{self, State};
use fast_common::window::{self, App, Button, Cx, Event, Item, Key, Options, TITLE};
use fast_common::{VERSION, apps, defaults, explorer, menu, service, settings, shell, text};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

const KEY: &str = "Software\\Akulav\\Fast Apps";
const SERVICE: usize = 1;
const NOTICE: usize = 2;

/// The apps with a window, and their component's name in the setup.
const APPS: [(apps::App, &str, &[u8]); 14] = [
    (apps::PHOTOS, "photos", include_bytes!("../../../assets/icons/fast-photo-viewer.ico")),
    (apps::VIDEOS, "videos", include_bytes!("../../../assets/icons/fast-video-viewer.ico")),
    (apps::FILES, "files", include_bytes!("../../../assets/icons/fast-files.ico")),
    (apps::NOTEPAD, "notepad", include_bytes!("../../../assets/icons/fast-notepad.ico")),
    (apps::DOCUMENTS, "documents", include_bytes!("../../../assets/icons/fast-documents.ico")),
    (apps::DISK_SPACE, "diskspace", include_bytes!("../../../assets/icons/fast-disk-space.ico")),
    (apps::RECOVERY, "recovery", include_bytes!("../../../assets/icons/fast-file-recovery.ico")),
    (apps::ERASER, "eraser", include_bytes!("../../../assets/icons/fast-disk-eraser.ico")),
    (apps::TASKS, "tasks", include_bytes!("../../../assets/icons/fast-task-manager.ico")),
    (apps::SETTINGS, "systeminfo", include_bytes!("../../../assets/icons/fast-settings.ico")),
    (apps::START, "start", include_bytes!("../../../assets/icons/fast-start.ico")),
    (apps::TASKBAR, "taskbar", include_bytes!("../../../assets/icons/fast-taskbar.ico")),
    (apps::DEBLOAT, "leftovers", include_bytes!("../../../assets/icons/fast-debloat.ico")),
    (apps::REGISTRY, "registry", include_bytes!("../../../assets/icons/fast-registry.ico")),
];
/// Where Fast Files stands in that list.
const FILES: usize = 2;
const RUNNING: usize = 9;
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
    /// Searches files, or shows how to set that up.
    OpenSearch,
    /// The page with an app's settings.
    AppSettings(usize),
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
    TrayIcon,
    Theme(Choice),
    /// Shows the settings of an app, or those for all of them.
    Settings(Option<usize>),
    /// One of an app's settings, and its new value.
    Glass(u32),
    Set(usize, usize, u32),
    Service(service::Job),
    Author,
    Project,
    Launcher,
}

/// An app on the first page.
struct Tile<'a> {
    app: &'static apps::App,
    component: &'static str,
    here: bool,
    icon: Option<&'a Image>,
    action: Action,
}

fn look_who_runs() -> Message {
    let all: Vec<&'static str> = APPS.iter().map(|a| a.0.exe).chain([apps::SEARCH.exe, apps::LAUNCHER.exe]).collect();
    Message::Running(running::look(&all))
}

/// The app that begins with what was typed, or one that has it in its name.
fn find(names: &[&str], typed: &str) -> Option<usize> {
    let fits = |how: fn(&str, &str) -> bool| names.iter().position(|n| how(&n.to_lowercase(), typed));
    fits(|name, typed| name.starts_with(typed))
        .or_else(|| fits(|name, typed| name.split(' ').any(|word| word.starts_with(typed))))
        .or_else(|| fits(|name, typed| name.contains(typed)))
}

/// They are all fast: only what tells them apart.
fn short(app: &apps::App) -> &'static str {
    app.name.strip_prefix("Fast ").unwrap_or(app.name)
}

enum Message {
    Running(HashMap<&'static str, u64>),
    /// From a menu.
    Chose(Action),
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
    /// The icon next to the clock is wanted.
    tray: bool,
    update: State,
    /// The part to install with the download that is running.
    adding: Option<&'static str>,
    notice: Option<String>,
    /// How many icons stand next to each other.
    columns: usize,
    /// The programs that run now, and their memory.
    running: HashMap<&'static str, u64>,
    /// The letters typed to find an app, and when the last one came.
    typed: (String, Instant),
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
        std::thread::spawn(service::keep_up);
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
            tray: tray::wanted(),
            update: State::Checking,
            adding: None,
            notice: None,
            columns: 1,
            running: HashMap::new(),
            typed: (String::new(), Instant::now()),
        };
        app.look();
        cx.poster.run(look_who_runs);
        cx.timer(RUNNING, 3000);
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
            Action::Tab(tab) => (self.tab, self.hot) = (tab, None),
            Action::Settings(app) => (self.settings, self.hot) = (app, None),
            Action::Glass(value) => settings::GLASS.set(value),
            Action::Set(app, which, value) => {
                let (app, _, all) = &settings::ALL[app];
                all[which].set(value);
                if all[which].title == settings::DIALOGS.title {
                    app.start(["--dialogs-changed"]); // it stays in the background, too
                }
                if [apps::START.exe, apps::TASKBAR.exe, apps::SETTINGS.exe].contains(&app.exe) {
                    app.start(["--follow"]); // what stays in the background has no window that listens
                }
            }
            Action::Start(app) => {
                if !APPS[app].0.start(None::<&str>) {
                    self.look();
                    self.notify(cx, format!("{} did not start.", APPS[app].0.name));
                }
            }
            Action::OpenSearch => {
                let on = matches!(self.service, service::State::Running(_));
                if !(on && self.installed[FILES] && apps::FILES.start(["--search"])) {
                    (self.tab, self.hot) = (Tab::Search, None);
                }
            }
            Action::AppSettings(app) => (self.tab, self.settings, self.hot) = (Tab::Settings, Some(app), None),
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
            Action::Check if matches!(self.update, State::Downloading(..) | State::Installing) => {}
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
            VK_TAB => self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift),
            VK_RETURN | VK_SPACE => {
                if let Some(action) = self.hot {
                    self.press(cx, action);
                }
            }
            VK_RIGHT | VK_LEFT | VK_UP | VK_DOWN
                if self.tab == Tab::Apps
                    && (self.neighbour(key.code).is_some() || matches!(key.code, VK_LEFT | VK_RIGHT)) =>
            {
                self.hot = self.neighbour(key.code).or(self.hot);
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

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Chose(action) => self.press(cx, action),
            Message::Running(running) if running == self.running => return,
            Message::Running(running) => self.running = running,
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

    /// All apps in the order they are shown, with what a click on them does.
    fn tiles(&self) -> Vec<Tile<'_>> {
        let app = |(i, (app, component, _)): (usize, &'static (apps::App, &'static str, &[u8]))| {
            let here = self.installed[i];
            let action = if here { Action::Start(i) } else { Action::Get(component) };
            Tile { app, component, here, icon: self.icons[i].as_ref(), action }
        };
        let action = if self.has_search { Action::OpenSearch } else { Action::Get(SEARCH_COMPONENT) };
        let (here, icon) = (self.has_search, self.search_icon.as_ref());
        let search = Tile { app: &apps::SEARCH, component: SEARCH_COMPONENT, here, icon, action };
        APPS.iter().enumerate().map(app).chain([search]).collect()
    }

    /// The apps as icons with their names, like on a phone. What the one under the mouse does stands below them.
    fn paint_apps(&mut self, p: &mut Page<Action>) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        if let Some((component, going)) = self.removing {
            let tiles = self.tiles();
            let name = tiles.iter().find(|i| i.component == component).map_or("", |i| i.app.name);
            let buttons = [("Remove", true, Action::Remove(component)), ("Keep", false, Action::Keep)];
            let (title, buttons) = if going {
                (format!("Removing {name}…"), &[][..])
            } else {
                (format!("Remove {name}?"), &buttons[..])
            };
            p.card_buttons(&title, "With its settings and shortcuts. Your own files stay.", buttons)?;
        }
        let tiles = self.tiles();
        let words = match tiles.iter().find(|i| p.is_hot(&i.action)) {
            Some(tile) if tile.here => match self.running.get(tile.app.exe) {
                Some(0) => format!("{} It runs now.", tile.app.what),
                Some(memory) => format!("{} It runs now, with {}.", tile.app.what, text::size(*memory)),
                None => tile.app.what.to_string(),
            },
            Some(tile) => format!("Not on this PC. Click to get it: {}", tile.app.what),
            None => "Click an app to open it, or type its name. Right-click it for more.".into(),
        };
        let line = rect(p.left + 4.0 * d, p.y, p.right, p.y + 22.0 * d);
        // what they all take together, this window too
        let (count, memory) = (self.running.len(), self.running.values().sum::<u64>());
        let sum = if count > 0 { format!("{count} running, {}", text::size(memory)) } else { String::new() };
        let right = line.right - c.measure(&sum, 13.0, false)? - 24.0 * d;
        c.line_in(&words, rect(line.left, line.top, right, line.bottom), 13.0, false, Align::Left, t.dim)?;
        c.line_in(&sum, line, 13.0, false, Align::Right, t.dim)?;
        p.y = line.bottom + 8.0 * d;
        let wide = p.right - p.left;
        let columns = ((wide / (120.0 * d)) as usize).clamp(3, 7);
        let (width, height) = ((wide / columns as f32).floor(), 128.0 * d);
        let top = p.y;
        for (i, tile) in tiles.iter().enumerate() {
            let (x, y) = (p.left + (i % columns) as f32 * width, top + (i / columns) as f32 * height);
            let area = rect(x + 4.0 * d, y + 2.0 * d, x + width - 4.0 * d, y + height - 6.0 * d);
            c.card_shown(area, PANEL, 1.4 * c.fade(("tile", i), area, p.is_hot(&tile.action)));
            p.ring(area, PANEL, &tile.action);
            let (middle, half) = (((area.left + area.right) / 2.0).round(), (32.0 * d).round());
            let icon = area.top + 12.0 * d;
            let place = rect(middle - half, icon.round(), middle + half, icon.round() + 2.0 * half);
            if let Some(image) = tile.icon {
                c.draw_image(image, place, if tile.here { 1.0 } else { 0.3 });
            }
            if !tile.here {
                c.symbol("\u{E896}", place, 22.0, t.text)?;
            }
            let name = rect(area.left + 2.0 * d, place.bottom + 8.0 * d, area.right - 2.0 * d, place.bottom + 30.0 * d);
            let ink = if tile.here { t.text } else { t.dim };
            c.line_in(short(tile.app), name, 13.5, tile.here, Align::Centre, ink)?;
            // a dot below it, as in a dock
            let runs = c.fade(("runs", i), place, self.running.contains_key(tile.app.exe));
            if runs > 0.0 {
                let (y, half) = (name.bottom + 1.0 * d, 2.5 * d);
                c.round_box(rect(middle - half, y - half, middle + half, y + half), 2.5, t.accent, runs);
            }
            p.spots.push((area, tile.action));
        }
        p.y = top + tiles.len().div_ceil(columns) as f32 * height;
        self.columns = columns;
        Ok(())
    }

    /// Finds an app by the letters typed one after the other.
    fn typed(&mut self, c: char) {
        if self.typed.1.elapsed() > Duration::from_millis(1200) {
            self.typed.0.clear();
        }
        self.typed.0.extend(c.to_lowercase());
        self.typed.1 = Instant::now();
        let names: Vec<&str> = self.tiles().iter().map(|t| short(t.app)).collect();
        if let Some(at) = find(&names, &self.typed.0) {
            self.hot = Some(self.tiles()[at].action);
        }
    }

    /// The next icon in this direction. None at the edge.
    fn neighbour(&self, key: VIRTUAL_KEY) -> Option<Action> {
        let tiles = self.tiles();
        let Some(at) = tiles.iter().position(|t| Some(t.action) == self.hot) else {
            return matches!(key, VK_LEFT | VK_RIGHT).then(|| tiles[0].action);
        };
        let to = match key {
            VK_LEFT => at.checked_sub(1),
            VK_RIGHT => Some(at + 1),
            VK_UP => at.checked_sub(self.columns),
            _ => Some(at + self.columns),
        };
        Some(tiles.get(to?)?.action)
    }

    fn app_menu(&self, cx: Context, action: Action) {
        let tiles = self.tiles();
        let Some(tile) = tiles.iter().find(|t| t.action == action) else { return };
        let mut items = Vec::new();
        if tile.here {
            items.push(Item::new("Open", tile.action).symbol("\u{E8A7}"));
            if let Some(at) = settings::ALL.iter().position(|a| a.0.exe == tile.app.exe) {
                items.push(Item::new("Settings", Action::AppSettings(at)).symbol("\u{E713}"));
            }
            if self.removable {
                let remove = Item::new("Remove…", Action::AskRemove(tile.component)).symbol("\u{E74D}");
                items.extend([Item::line(), remove]);
            }
        } else {
            items.push(Item::new("Get", tile.action).symbol("\u{E896}"));
        }
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(action) = menu::menu(hwnd, items) {
                poster.post(Message::Chose(action));
            }
        });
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
            p.setting(&settings::GLASS, settings::GLASS.value(), Action::Glass)?;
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
        let mut p = Page::new(c, "Fast Apps", &tabs, self.hot, TITLE * c.dpi, None, Action::Author)?;
        match self.tab {
            Tab::Apps => {
                p.title("Apps")?;
                if matches!(
                    self.update,
                    State::Available(_) | State::Downloading(..) | State::Installing | State::Failed(_)
                ) {
                    self.update_card(&mut p)?;
                }
                p.scrolled("apps", |p| self.paint_apps(p))?;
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
                p.scrolled(("app", self.settings), |p| self.app_settings(p))?;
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
            Event::Up { button: Button::Right, x, y } if self.tab == Tab::Apps => {
                if let Some(action) = page::hit(&self.spots, x, y) {
                    self.app_menu(cx, action);
                }
            }
            Event::Timer(NOTICE) => {
                cx.stop_timer(NOTICE);
                self.notice = None;
                cx.redraw();
            }
            Event::Char(c) if self.tab == Tab::Apps && !c.is_control() && c != ' ' => {
                self.typed(c);
                cx.redraw();
            }
            Event::Timer(RUNNING) => {
                if self.tab == Tab::Apps {
                    cx.poster.run(look_who_runs);
                }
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
        Some("--tray") => {
            // the setup starts this after every update, whether the icon is wanted or not
            let service = std::thread::spawn(service::keep_up);
            let _ = tray::run();
            let _ = service.join();
            return;
        }
        Some("--quit-tray") => return tray::quit(),
        Some("--remove") => return remove::from_command_line(&std::env::args().nth(2).unwrap_or_default()),
        // called by the setup: files open with what opened them before, for one app or for all
        Some("--give-defaults") => {
            let which = std::env::args().nth(2);
            let of = |app: &&apps::App| which.as_ref().is_none_or(|w| *w == app.name);
            return [apps::PHOTOS, apps::VIDEOS, apps::NOTEPAD].iter().filter(of).for_each(defaults::give);
        }
        Some("--updates") => Tab::Updates,
        Some("--search") => Tab::Search,
        _ => Tab::Apps,
    };
    let options = Options { name: "Fast Apps", key: KEY, size: (900, 760), smallest: (760, 560), video: false };
    window::run(options, |cx, canvas| Launcher::new(cx, canvas, tab))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found_by_typing() {
        let names: Vec<&str> = APPS.iter().map(|a| short(&a.0)).collect();
        for (typed, wanted) in
            [("t", "Task"), ("taskb", "Taskbar"), ("note", "Notepad"), ("space", "Disk Space"), ("gis", "Registry")]
        {
            assert!(names[find(&names, typed).unwrap()].starts_with(wanted), "{typed}");
        }
        assert_eq!(find(&names, "xyz"), None);
    }
}
